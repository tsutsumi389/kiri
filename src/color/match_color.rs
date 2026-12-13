//! セットの中で、商品の色と露出を基準の 1 枚へ揃える（`batch` の `set.match_color`）。
//!
//! 同じ商品を数枚撮ると、カメラの自動露出とオートホワイトバランスが 1 枚ごとに
//! 少しずつ違う答えを出す。並べたときに最も目立つ不整合で、`set.align` が揃えるのは
//! 大きさと余白だけである。この段は**商品の領域だけ**を測り、基準との差を 1 回の
//! 対角ゲイン（線形 RGB のチャンネルごとの倍率）で戻す。
//!
//! # `color::normalize` との役割分担
//!
//! `--white-balance` / `--exposure` は**背景をグレーカードとして**、1 枚ごとに絶対的な
//! 白点と明るさへ寄せる。背景が中性で明るいことを前提にしており、切り抜きの前に掛かる
//! （マスクの判定そのものを正す段である）。こちらは**商品そのものを物差しに**、
//! セットの中の相対的なずれを戻す。背景が白くなくても動き、切り抜いた後に掛かる
//! （最終マスクの前景が要る）。両方を渡せば、正規化した後の画素を測って揃える。
//!
//! # 背景を統計に入れない理由と、それでも背景を見る理由
//!
//! ゲインは商品の画素だけから出す。背景は純白へ飛ばす側の仕組みが別にあり、背景の
//! 面積と色に引きずられて商品の色が動くのを避ける。
//!
//! ただし**当ててよいかの判断には背景を使う**（[`background_gain`]）。撮影条件の違い
//! （露出・白点）は背景と商品を同じ倍率で動かすが、色違いの別商品は商品だけが違う。
//! 商品から出したゲインが背景の動きと食い違えば、それは撮影条件の違いではない。
//! 一様な色の商品では、淡い色違いと色かぶりを商品の画素だけからは区別できないので
//! （どちらも対角ゲイン 1 つで説明できてしまう）、この照合だけがそれを止める。
//!
//! # 誤って揃えるより揃えない
//!
//! 門はどれも「説明できないものは当てない」側に倒してある。当てなかった項目は
//! `MATCH_COLOR_SKIPPED` が理由つきで言い、基準から離れたままなら
//! `SET_COLOR_MISMATCH` が ΔE つきで言う。

use image::RgbaImage;

use crate::color::lab::{delta_e76_f32, linear_to_lab, linear_to_srgb_u8, srgb_linear_lut};

/// 標本にする画素のアルファの下限。**縁の半透明画素は背景の色が混ざる**ので外す。
pub const SOLID_ALPHA: u8 = 250;

/// 標本にする画素の、最も大きいチャンネルの値の範囲（sRGB 8bit、両端を含む）。
///
/// 上は白飛び、下は黒潰れを外す。飛んだ画素は元の明るさを失っており、比を取る
/// 材料にならない。**最も大きいチャンネルで見る**——どれか 1 つでも飛べば、その
/// 画素の色はもう元の色ではない。下も同じチャンネルで見るのは、鮮やかな色の商品では
/// 小さいチャンネルが 0 に近いのが普通で、それを潰れと数えると商品ごと標本から
/// 消えるためである。
pub const CODE_MIN: u8 = 6;
pub const CODE_MAX: u8 = 249;

/// 帯の平均（線形）がこれより小さいチャンネルは、その帯の比を取らない。
/// 0 に近い値どうしの比は量子化の粗さしか語らない（sRGB の 6 にあたる）。
const MIN_LINEAR: f64 = 0.0018;

/// 署名の帯の数。商品の画素を明るさの順位で等分する。
pub const BANDS: usize = 8;

/// 測るのに要る標本の最小数。これより少なければ測れない（`None`）。
const MIN_SAMPLES: u64 = 200;

/// 揃えてよい露出の差の上限（段）。**較正して決めた**（docs/phases/20-phase-39.md）。
pub const MAX_EXPOSURE_STOPS: f64 = 1.25;

/// 揃えてよい色かぶりの上限（チャンネルのゲインの最大 / 最小）。**較正して決めた。**
pub const MAX_CAST: f64 = 1.75;

/// 商品のゲインと背景のゲインの食い違いの上限（log2）。**較正して決めた。**
pub const MAX_BACKGROUND_DISAGREEMENT: f64 = 0.07;

/// 当てることで新たに白へ飽和させてよい商品の画素の割合（基準が既に飛んでいる分は別）。
///
/// 明るくして基準へ寄せると、基準の側で飛んでいる面は項目の側でも飛ぶのが正しい
/// （実測では正しい補正で 8% まで飛ぶが、基準の同じ面が飛んでいる）。門が止めるのは
/// **基準が飛んでいないのに飛ぶ**分だけである。
pub const CLIP_BUDGET: f64 = 0.02;

/// これより小さい色差（ΔE76）は直さない。見分けがつかない差を動かさない。
pub const NO_CHANGE_DELTA_E: f64 = 1.0;

/// 基準から離れていると言う色差（ΔE76）。`SET_COLOR_MISMATCH` のしきい値。
pub const MISMATCH_DELTA_E: f64 = 2.0;

/// 背景の色を照合に使ってよい値の範囲（sRGB 8bit）。飛んだ背景は倍率を語らない。
const BACKGROUND_MIN: u8 = 16;
const BACKGROUND_MAX: u8 = 252;

/// 階調の写像を突き合わせるのに要る、商品の明るさの幅（帯の線形値の自然対数の幅）。
/// 1 段（ln 2）に満たない商品では傾きが決まらない。
pub const TONE_MIN_SPAN: f64 = std::f64::consts::LN_2;

/// 階調の写像の指数として受ける範囲。**較正して決めた**（docs/phases/22-phase-41.md）。
pub const TONE_GAMMA_RANGE: (f64, f64) = (0.8, 1.25);

/// 階調の写像を採るのに要る、指数の 1 からの離れ。これより近ければ対角ゲインと同じもの
/// として扱う（対角ゲインが断った差を、指数の揺れで言い抜けない）。
pub const TONE_MIN_DEPARTURE: f64 = 0.03;

/// 階調の写像を採るのに要る、帯の残差の下がり方（対角ゲインの残差に対する比）。
pub const TONE_RESIDUAL_RATIO: f64 = 0.5;

/// 線形値の固定小数（16bit）。**和を整数で持つ**——足す順序に依らず同じ値になる。
static LINEAR_16: std::sync::LazyLock<[u64; 256]> = std::sync::LazyLock::new(|| {
    let lut = srgb_linear_lut();
    std::array::from_fn(|i| (f64::from(lut[i]) * 65_535.0).round() as u64)
});

/// 明るさの符号（最も大きいチャンネル、0〜255）。帯へ分けるための順位の鍵。
///
/// **輝度ではなく最大のチャンネルで並べる。** 飛びで外れる画素は「最大のチャンネルが
/// 上限を超えた画素」なので、この鍵で並べれば外れた画素がちょうど最上位の順位に
/// 来る。輝度で並べると、青い商品の青だけが飛んだ画素は順位の中ほどに居て、2 枚で
/// 外れた割合が違うときに共通の区間を順位で切れない。
fn level_of(p: [u8; 3]) -> u8 {
    p[0].max(p[1]).max(p[2])
}

/// 画像の中の「中まで不透明」な画素を走査する。
///
/// 自分と、上下左右へ `r` 画素離れた 4 点がすべて [`SOLID_ALPHA`] 以上の画素だけを
/// 通す。縁の近くは despill と境界の解き直しが色を動かしているので、収縮した内側
/// だけを見る。画像の外は不透明と数える（端で見切れた商品を内側として扱う）。
fn for_each_solid(image: &RgbaImage, mut f: impl FnMut(u32, u32, [u8; 3])) {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return;
    }
    let r = (w.max(h) / 500).max(2);
    let raw = image.as_raw();
    let row = w as usize * 4;
    let alpha = |x: u32, y: u32| raw[y as usize * row + x as usize * 4 + 3];
    for y in 0..h {
        let (up, down) = (y.saturating_sub(r), (y + r).min(h - 1));
        for x in 0..w {
            let i = y as usize * row + x as usize * 4;
            if raw[i + 3] < SOLID_ALPHA {
                continue;
            }
            let (left, right) = (x.saturating_sub(r), (x + r).min(w - 1));
            if alpha(left, y) < SOLID_ALPHA
                || alpha(right, y) < SOLID_ALPHA
                || alpha(x, up) < SOLID_ALPHA
                || alpha(x, down) < SOLID_ALPHA
            {
                continue;
            }
            f(x, y, [raw[i], raw[i + 1], raw[i + 2]]);
        }
    }
}

fn in_range(p: [u8; 3]) -> bool {
    (CODE_MIN..=CODE_MAX).contains(&level_of(p))
}

/// 統計に入る標本（中まで不透明で、飛びも潰れもしていない画素）を走査する。
pub fn for_each_sample(image: &RgbaImage, mut f: impl FnMut([u8; 3])) {
    for_each_solid(image, |_, _, p| {
        if in_range(p) {
            f(p);
        }
    });
}

/// 明るさの符号ごとの集計。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Level {
    count: u64,
    /// 線形値（16bit 固定小数）の和
    sum: [u64; 3],
}

/// 商品の色の署名。**画像から持ち出すのはこれだけ**（8KB）。
///
/// 画素を明るさの符号（0〜255）ごとに集計したもの。帯（[`BANDS`]）はここから
/// 基準と突き合わせるときに切る——飛び・潰れで外れた割合が 2 枚で違うと、同じ順位の
/// 帯が別の画素を指すので、共通の順位の区間を決めてから切る必要がある（[`fit`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    levels: Box<[Level; 256]>,
    /// 標本の数（飛び・潰れを外した後）
    samples: u64,
    /// 飛んで外れた画素の数（最大のチャンネルが [`CODE_MAX`] を超える）
    clipped_high: u64,
    /// 潰れて外れた画素の数（最大のチャンネルが [`CODE_MIN`] に届かない）
    clipped_low: u64,
}

impl Signature {
    /// 中まで不透明な画素の数（飛び・潰れを含む）。
    pub fn solid(&self) -> u64 {
        self.samples + self.clipped_high + self.clipped_low
    }

    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// 中まで不透明な画素のうち、白へ飛んでいる割合。
    pub fn blown_ratio(&self) -> f64 {
        self.clipped_high as f64 / self.solid().max(1) as f64
    }

    /// 中まで不透明な画素のうち、標本になった割合。
    pub fn sampled_ratio(&self) -> f64 {
        self.samples as f64 / self.solid().max(1) as f64
    }

    /// 明るさの順位の区間 `[from, to)`（中まで不透明な画素に対する割合）を
    /// [`BANDS`] 等分した帯ごとの線形 RGB の平均。
    ///
    /// 順位は飛んだ画素を最も明るい側、潰れた画素を最も暗い側に置いて数える。
    /// 区間に標本が無い帯は `None`。
    fn bands(&self, from: f64, to: f64) -> [Option<[f64; 3]>; BANDS] {
        let solid = self.solid() as f64;
        // 標本だけを並べたときの位置へ直す（潰れた画素の数だけ手前にずれる）
        let low = self.clipped_low as f64;
        let start = (from * solid - low).max(0.0);
        let end = (to * solid - low).min(self.samples as f64);
        let mut out = [None; BANDS];
        if end <= start {
            return out;
        }
        let width = (end - start) / BANDS as f64;
        let mut sums = [[0f64; 3]; BANDS];
        let mut counts = [0f64; BANDS];
        let mut seen = 0f64;
        for level in self.levels.iter() {
            if level.count == 0 {
                continue;
            }
            let (a, b) = (seen, seen + level.count as f64);
            seen = b;
            if b <= start || a >= end {
                continue;
            }
            // 符号 1 つの画素は同じ明るさなので、帯の境をまたぐ分は数で按分する
            for (k, (sum, count)) in sums.iter_mut().zip(counts.iter_mut()).enumerate() {
                let (lo, hi) = (start + width * k as f64, start + width * (k + 1) as f64);
                let overlap = b.min(hi) - a.max(lo);
                if overlap > 0.0 {
                    let share = overlap / level.count as f64;
                    for (s, &v) in sum.iter_mut().zip(&level.sum) {
                        *s += v as f64 * share;
                    }
                    *count += overlap;
                }
            }
        }
        for k in 0..BANDS {
            if counts[k] > 0.0 {
                out[k] = Some(sums[k].map(|s| s / counts[k] / 65_535.0));
            }
        }
        out
    }

    /// 標本の線形 RGB の平均。
    pub fn mean(&self) -> [f64; 3] {
        let mut sum = [0u64; 3];
        for level in self.levels.iter() {
            for (s, &v) in sum.iter_mut().zip(&level.sum) {
                *s += v;
            }
        }
        sum.map(|s| s as f64 / self.samples.max(1) as f64 / 65_535.0)
    }
}

/// 商品の色の署名を測る。標本が足りなければ `None`。
///
/// `image` は切り抜いた結果（アルファが商品の領域を言う RGBA）。
pub fn measure(image: &RgbaImage) -> Option<Signature> {
    measure_mapped(image, |p| p)
}

/// `gain` を当てた後の署名を、**画素を動かさずに**測る。
///
/// 当てる前に「当てたら基準へ近づくか」を、丸めと飽和を通った後の値で確かめるのに使う
/// （当ててから悪化に気づいても、飽和した画素は戻せない）。
pub fn measure_gained(image: &RgbaImage, curve: impl Into<Curve>) -> Option<Signature> {
    let table = GainTable::build(curve.into());
    measure_mapped(image, |p| table.map(p))
}

/// 署名を記録（`kiri batch --state`）へ書く形。
///
/// **標本のある明るさの符号だけを並べる。** 256 段のうち商品が埋めるのは一部で、
/// 空の段まで書くと記録が項目ごとに太る。和は `u64` のまま書く（JSON の数として
/// 欠けずに往復する。`f64` へ落とすと 2^53 を超える和が丸まり、読み戻した署名が
/// 測り直した署名と 1 ビット違いうる）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SignatureRecord {
    /// `[符号, 画素数, R の和, G の和, B の和]`
    levels: Vec<[u64; 5]>,
    samples: u64,
    clipped_high: u64,
    clipped_low: u64,
}

impl Signature {
    pub fn to_record(&self) -> SignatureRecord {
        SignatureRecord {
            levels: self
                .levels
                .iter()
                .enumerate()
                .filter(|(_, l)| l.count > 0)
                .map(|(i, l)| [i as u64, l.count, l.sum[0], l.sum[1], l.sum[2]])
                .collect(),
            samples: self.samples,
            clipped_high: self.clipped_high,
            clipped_low: self.clipped_low,
        }
    }

    /// 記録から署名を戻す。**符号が 256 段の外なら `None`**（壊れた記録は
    /// 使わずに測り直す）。
    pub fn from_record(record: &SignatureRecord) -> Option<Signature> {
        let mut levels = Box::new([Level::default(); 256]);
        for &[key, count, r, g, b] in &record.levels {
            let slot = levels.get_mut(usize::try_from(key).ok()?)?;
            *slot = Level {
                count,
                sum: [r, g, b],
            };
        }
        Some(Signature {
            levels,
            samples: record.samples,
            clipped_high: record.clipped_high,
            clipped_low: record.clipped_low,
        })
    }
}

fn measure_mapped(image: &RgbaImage, map: impl Fn([u8; 3]) -> [u8; 3]) -> Option<Signature> {
    let lin = &*LINEAR_16;
    let mut levels = Box::new([Level::default(); 256]);
    let (mut samples, mut high, mut low) = (0u64, 0u64, 0u64);
    for_each_solid(image, |_, _, p| {
        let p = map(p);
        let key = level_of(p);
        if key > CODE_MAX {
            high += 1;
        } else if key < CODE_MIN {
            low += 1;
        } else {
            let level = &mut levels[key as usize];
            level.count += 1;
            for c in 0..3 {
                level.sum[c] += lin[p[c] as usize];
            }
            samples += 1;
        }
    });
    (samples >= MIN_SAMPLES).then_some(Signature {
        levels,
        samples,
        clipped_high: high,
        clipped_low: low,
    })
}

/// 2 枚に共通する明るさの順位の区間で切った帯の組（どちらにも標本がある帯だけ）。
fn paired_bands(item: &Signature, reference: &Signature) -> Vec<([f64; 3], [f64; 3])> {
    let share = |s: &Signature, n: u64| n as f64 / s.solid().max(1) as f64;
    let from = share(item, item.clipped_low).max(share(reference, reference.clipped_low));
    let to = 1.0 - share(item, item.clipped_high).max(share(reference, reference.clipped_high));
    let (a, b) = (item.bands(from, to), reference.bands(from, to));
    a.into_iter()
        .zip(b)
        .filter_map(|(a, b)| Some((a?, b?)))
        .collect()
}

/// 帯ごとの最小二乗で出したゲイン（`基準 ≈ ゲイン × 項目`）。
pub fn gain_least_squares(item: &Signature, reference: &Signature) -> [f64; 3] {
    least_squares(&paired_bands(item, reference))
}

fn least_squares(pairs: &[([f64; 3], [f64; 3])]) -> [f64; 3] {
    let mut g = [None; 3];
    for (c, g) in g.iter_mut().enumerate() {
        let (mut num, mut den) = (0f64, 0f64);
        for (a, b) in pairs {
            num += a[c] * b[c];
            den += a[c] * a[c];
        }
        if den > MIN_LINEAR * MIN_LINEAR && num > 0.0 {
            *g = Some(num / den);
        }
    }
    fill_missing(g)
}

/// 比を取れなかったチャンネルを、取れたチャンネルのゲインの中央で埋める。
///
/// 鮮やかな赤の商品の緑と青のように、どの帯でも 0 に近いチャンネルは比を語らない。
/// そこへ 1.0 を置くと露出の差がそのチャンネルにだけ掛からず、色が転ぶ。
fn fill_missing(g: [Option<f64>; 3]) -> [f64; 3] {
    let mut known: Vec<f64> = g.iter().flatten().copied().collect();
    known.sort_by(f64::total_cmp);
    let fallback = match known.len() {
        0 => 1.0,
        1 => known[0],
        2 => (known[0] * known[1]).sqrt(),
        _ => known[1],
    };
    g.map(|v| v.unwrap_or(fallback))
}

/// 帯ごとの比の対数の中央値で出したゲイン。少数の外れた帯に引かれない。
pub fn gain_log_median(item: &Signature, reference: &Signature) -> [f64; 3] {
    log_median(&paired_bands(item, reference))
}

fn log_median(pairs: &[([f64; 3], [f64; 3])]) -> [f64; 3] {
    let mut g = [None; 3];
    for (c, g) in g.iter_mut().enumerate() {
        let mut logs: Vec<f64> = pairs
            .iter()
            .filter(|(a, b)| a[c] >= MIN_LINEAR && b[c] >= MIN_LINEAR)
            .map(|(a, b)| (b[c] / a[c]).ln())
            .collect();
        // 半分より少ない帯でしか比を取れないチャンネルは、他のチャンネルに従う
        if logs.len() < pairs.len().div_ceil(2) || logs.is_empty() {
            continue;
        }
        logs.sort_by(f64::total_cmp);
        let n = logs.len();
        let median = if n % 2 == 1 {
            logs[n / 2]
        } else {
            (logs[n / 2 - 1] + logs[n / 2]) / 2.0
        };
        *g = Some(median.exp());
    }
    fill_missing(g)
}

fn lab(v: [f64; 3]) -> [f32; 3] {
    linear_to_lab([v[0] as f32, v[1] as f32, v[2] as f32])
}

fn luminance(v: [f64; 3]) -> f64 {
    0.212_672_9 * v[0] + 0.715_152_2 * v[1] + 0.072_175 * v[2]
}

/// 帯ごとの色差（ΔE76）の平均。`gain` を項目の側へ掛けてから比べる。
fn band_delta_e(pairs: &[([f64; 3], [f64; 3])], curve: Curve) -> f64 {
    if pairs.is_empty() {
        return 0.0;
    }
    let sum: f64 = pairs
        .iter()
        .map(|(a, b)| {
            let moved = curve.map3(*a).map(|v| v.min(1.0));
            f64::from(delta_e76_f32(lab(moved), lab(*b)))
        })
        .sum();
    sum / pairs.len() as f64
}

/// 帯の組の平均（1 組にまとめたもの）。組が無ければ空。
fn mean_pair(pairs: &[([f64; 3], [f64; 3])]) -> Vec<([f64; 3], [f64; 3])> {
    if pairs.is_empty() {
        return Vec::new();
    }
    let n = pairs.len() as f64;
    let (mut a, mut b) = ([0f64; 3], [0f64; 3]);
    for (x, y) in pairs {
        for c in 0..3 {
            a[c] += x[c] / n;
            b[c] += y[c] / n;
        }
    }
    vec![(a, b)]
}

/// 2 枚の背景の色から、撮影条件の違いが背景へ掛けたゲイン（`基準 / 項目`）を出す。
///
/// **どちらかの背景が飛んでいる（または暗すぎる）なら `None`。** 純白へ飛んだ背景は
/// 255 に張り付いたままで、露出が変わっても値が動かない。
pub fn background_gain(item: [u8; 3], reference: [u8; 3]) -> Option<[f64; 3]> {
    let usable = |p: [u8; 3]| {
        p.iter()
            .all(|&v| (BACKGROUND_MIN..=BACKGROUND_MAX).contains(&v))
    };
    if !usable(item) || !usable(reference) {
        return None;
    }
    let lut = srgb_linear_lut();
    let mut g = [1.0; 3];
    for c in 0..3 {
        g[c] = f64::from(lut[reference[c] as usize]) / f64::from(lut[item[c] as usize]);
    }
    Some(g)
}

/// 項目の画素を基準へ寄せる写像（線形光、チャンネルごと）。
///
/// `v' = gain[c] × v^gamma`。`gamma` が 1 なら対角ゲインそのもので、Phase 39 の
/// 写像と 1 ビットも違わない（[`Curve::is_diagonal`]）。`gamma` は 3 チャンネルに
/// 共通で、色かぶりは `gain` だけが持つ。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curve {
    pub gain: [f64; 3],
    pub gamma: f64,
}

impl Curve {
    /// 対角ゲインだけの写像。
    pub fn gain(gain: [f64; 3]) -> Self {
        Self { gain, gamma: 1.0 }
    }

    pub fn is_diagonal(&self) -> bool {
        self.gamma == 1.0
    }

    /// チャンネル `c` の線形値 `v` を写す（上限で切らない）。
    pub fn map(&self, c: usize, v: f64) -> f64 {
        if self.is_diagonal() {
            v * self.gain[c]
        } else {
            self.gain[c] * v.max(0.0).powf(self.gamma)
        }
    }

    fn map3(&self, v: [f64; 3]) -> [f64; 3] {
        [self.map(0, v[0]), self.map(1, v[1]), self.map(2, v[2])]
    }
}

impl From<[f64; 3]> for Curve {
    fn from(gain: [f64; 3]) -> Self {
        Self::gain(gain)
    }
}

/// 階調の写像を、背景の照合に使える形で持つ 2 枚の背景の色（線形）。
///
/// 対角ゲインなら背景の比（[`background_gain`]）だけで照合できるが、階調の写像は
/// 明るさによって倍率が変わるので、背景の**値**が要る。使えなければ `None`。
pub fn backgrounds(item: [u8; 3], reference: [u8; 3]) -> Option<([f64; 3], [f64; 3])> {
    background_gain(item, reference)?;
    let lut = srgb_linear_lut();
    let lin = |p: [u8; 3]| p.map(|v| f64::from(lut[v as usize]));
    Some((lin(item), lin(reference)))
}

/// 基準との突き合わせ。**数は丸めていない**（報告の側で丸める）。
#[derive(Debug, Clone, PartialEq)]
pub struct Fit {
    /// 基準へ寄せるゲイン（線形、RGB の順）。当てるかどうかは [`decide`] が決める
    pub gain: [f64; 3],
    /// ゲインが商品の輝度を動かす量（段。正なら明るくする）
    pub exposure_stops: f64,
    /// 色かぶりの強さ（チャンネルのゲインの最大 / 最小。1.0 なら露出だけ）
    pub cast: f64,
    /// 基準との色差（商品の平均色どうしの ΔE76）。当てる前
    pub delta_e_before: f64,
    /// 同じ色差の、ゲインを当てた後の見込み
    pub delta_e_after: f64,
    /// 帯ごとの色差（ΔE76）の平均。当てる前
    pub residual_before: f64,
    /// 同じ数の、ゲインを当てた後。**対角ゲインで説明できなかった分**
    pub residual: f64,
    /// 商品のゲインと背景のゲインの食い違い（チャンネルごとの log2 の差の最大）。
    /// 背景が照合に使えなければ `None`
    pub background_disagreement: Option<f64>,
    /// 突き合わせに使えた帯の数
    pub bands: usize,
    /// 階調の写像の指数。対角ゲインの突き合わせ（[`fit`]）では 1.0
    pub gamma: f64,
}

impl Fit {
    /// 当てる写像。
    pub fn curve(&self) -> Curve {
        Curve {
            gain: self.gain,
            gamma: self.gamma,
        }
    }
}

/// 項目の署名を基準の署名へ突き合わせる。
///
/// `background` は [`background_gain`] の結果（使えなければ `None`）。
pub fn fit(item: &Signature, reference: &Signature, background: Option<[f64; 3]>) -> Fit {
    let pairs = paired_bands(item, reference);
    let gain = log_median(&pairs);
    summarize(
        item,
        &pairs,
        Curve::gain(gain),
        background.map(|bg| {
            (0..3)
                .map(|c| (gain[c] / bg[c]).log2().abs())
                .fold(0f64, f64::max)
        }),
    )
}

/// 写像 `curve` で寄せたときの数を並べる。
fn summarize(
    item: &Signature,
    pairs: &[([f64; 3], [f64; 3])],
    curve: Curve,
    background_disagreement: Option<f64>,
) -> Fit {
    let gain = curve.gain;
    let mean = item.mean();
    let moved = curve.map3(mean);
    let exposure_stops = if luminance(mean) > 0.0 && luminance(moved) > 0.0 {
        (luminance(moved) / luminance(mean)).log2()
    } else {
        0.0
    };
    let (lo, hi) = gain
        .iter()
        .fold((f64::INFINITY, 0f64), |(lo, hi), &g| (lo.min(g), hi.max(g)));
    // 平均色は共通の順位の区間で取る（帯は等分なので、帯の平均の平均がそれになる）。
    // 署名ごとの全体の平均を使うと、片方だけ飛んだ分がそのまま色差に見える
    let means = mean_pair(pairs);
    let identity = Curve::gain([1.0; 3]);
    Fit {
        gain,
        exposure_stops,
        cast: hi / lo,
        delta_e_before: band_delta_e(&means, identity),
        delta_e_after: band_delta_e(&means, curve),
        residual_before: band_delta_e(pairs, identity),
        residual: band_delta_e(pairs, curve),
        background_disagreement,
        bands: pairs.len(),
        gamma: curve.gamma,
    }
}

/// 階調の違い（明るさで倍率が変わる差）まで含めて突き合わせる。
///
/// 写像は [`Curve`]（`基準 ≈ gain[c] × 項目^gamma`）。`gamma` は帯ごとの対の対数を
/// チャンネルごとに中心へ寄せてからまとめた最小二乗の傾き、`gain` は残りの対数の
/// 中央値で決める。**背景の照合は、写像で背景の値を写した先と基準の背景との
/// 食い違いで見る**（`backgrounds` は [`backgrounds`] の結果）。
///
/// 明るさの幅が狭い商品（帯の対数の幅が [`TONE_MIN_SPAN`] に届かない）では、
/// 傾きが量子化の揺れしか語らないので `None`。
pub fn fit_tone(
    item: &Signature,
    reference: &Signature,
    backgrounds: Option<([f64; 3], [f64; 3])>,
) -> Option<Fit> {
    let pairs = paired_bands(item, reference);
    let usable = |c: usize| -> Vec<(f64, f64)> {
        pairs
            .iter()
            .filter(|(a, b)| a[c] >= MIN_LINEAR && b[c] >= MIN_LINEAR)
            .map(|(a, b)| (a[c].ln(), b[c].ln()))
            .collect()
    };
    let channels: [Vec<(f64, f64)>; 3] = std::array::from_fn(usable);
    let (mut sxy, mut sxx) = (0f64, 0f64);
    let mut span = 0f64;
    for points in &channels {
        if points.len() < pairs.len().div_ceil(2) || points.len() < 2 {
            continue;
        }
        let n = points.len() as f64;
        let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
        let my = points.iter().map(|p| p.1).sum::<f64>() / n;
        for &(x, y) in points {
            sxy += (x - mx) * (y - my);
            sxx += (x - mx) * (x - mx);
        }
        let (lo, hi) = points
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p.0), hi.max(p.0))
            });
        span = span.max(hi - lo);
    }
    if span < TONE_MIN_SPAN || sxx <= 0.0 {
        return None;
    }
    let gamma = sxy / sxx;
    if !gamma.is_finite() || gamma <= 0.0 {
        return None;
    }
    let mut g = [None; 3];
    for (c, g) in g.iter_mut().enumerate() {
        let points = &channels[c];
        if points.len() < pairs.len().div_ceil(2) || points.is_empty() {
            continue;
        }
        let mut logs: Vec<f64> = points.iter().map(|&(x, y)| y - gamma * x).collect();
        logs.sort_by(f64::total_cmp);
        let n = logs.len();
        let median = if n % 2 == 1 {
            logs[n / 2]
        } else {
            (logs[n / 2 - 1] + logs[n / 2]) / 2.0
        };
        *g = Some(median.exp());
    }
    let curve = Curve {
        gain: fill_missing(g),
        gamma,
    };
    let disagreement = backgrounds.map(|(item_bg, reference_bg)| {
        (0..3)
            .map(|c| (curve.map(c, item_bg[c]) / reference_bg[c]).log2().abs())
            .fold(0f64, f64::max)
    });
    Some(summarize(item, &pairs, curve, disagreement))
}

/// 当てるかどうかの判断。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// 当てる
    Apply,
    /// 差が小さく、直すものが無い
    NoChange,
    /// 突き合わせる帯が足りない
    NoMaterial,
    /// 露出か色かぶりの差が大きすぎる（別の照明か、別の色の商品）
    GainOutOfRange,
    /// 背景が飛んでいて（または暗すぎて）、撮影条件の違いだと裏づけられない
    BackgroundUnusable,
    /// 背景の動きと食い違う（撮影条件の違いではなく、商品そのものが違う）
    BackgroundDisagrees,
    /// 対角ゲインでは説明できない差が残る（色違い、または見えている面が違う）
    PoorFit,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Apply => "apply",
            Decision::NoChange => "no_change",
            Decision::NoMaterial => "no_material",
            Decision::GainOutOfRange => "gain_out_of_range",
            Decision::BackgroundUnusable => "background_unusable",
            Decision::BackgroundDisagrees => "background_disagrees",
            Decision::PoorFit => "poor_fit",
        }
    }
}

/// 突き合わせの結果から、当ててよいかを決める。**白飛びの門は当てる側が見る**
/// （[`clip_ratio`]。画素を数えないと分からない）。
pub fn decide(fit: &Fit) -> Decision {
    if fit.bands < BANDS / 2 {
        return Decision::NoMaterial;
    }
    if fit.delta_e_before < NO_CHANGE_DELTA_E {
        return Decision::NoChange;
    }
    if fit.exposure_stops.abs() > MAX_EXPOSURE_STOPS || fit.cast > MAX_CAST {
        return Decision::GainOutOfRange;
    }
    match fit.background_disagreement {
        None => return Decision::BackgroundUnusable,
        Some(d) if d > MAX_BACKGROUND_DISAGREEMENT => return Decision::BackgroundDisagrees,
        Some(_) => {}
    }
    if fit.residual >= fit.residual_before {
        return Decision::PoorFit;
    }
    Decision::Apply
}

/// 対角ゲインの突き合わせと階調の突き合わせから、当てる写像と判断を選ぶ。
///
/// **対角ゲインが先。** 当てる必要が無い、測れない、差が大きすぎる、背景が使えない
/// のどれかなら、階調の突き合わせは見ない——そこは Phase 39 の判断のままである。
/// 階調を試すのは、対角ゲインが当てられるとき、背景と食い違うとき、残差を減らせない
/// ときの 3 つで、そのときも次をすべて満たす場合に限る（満たさなければ対角ゲインの
/// 判断をそのまま返す）。
///
/// - `gamma` が [`TONE_GAMMA_RANGE`] の中で、1 から [`TONE_MIN_DEPARTURE`] 以上離れている
/// - 帯の残差が対角ゲインの [`TONE_RESIDUAL_RATIO`] 倍以下に下がる
/// - [`decide`] が同じ門（露出・色かぶり・背景との食い違い・残差）で `Apply` を返す
pub fn choose(fit: &Fit, tone: Option<&Fit>) -> (Fit, Decision) {
    let decision = decide(fit);
    if !matches!(
        decision,
        Decision::Apply | Decision::BackgroundDisagrees | Decision::PoorFit
    ) {
        return (fit.clone(), decision);
    }
    let Some(tone) = tone else {
        return (fit.clone(), decision);
    };
    let (lo, hi) = TONE_GAMMA_RANGE;
    let accepted = (lo..=hi).contains(&tone.gamma)
        && (tone.gamma - 1.0).abs() >= TONE_MIN_DEPARTURE
        && tone.residual <= fit.residual * TONE_RESIDUAL_RATIO
        && decide(tone) == Decision::Apply;
    if accepted {
        (tone.clone(), Decision::Apply)
    } else {
        (fit.clone(), decision)
    }
}

/// 基準の候補 1 つ: 商品の署名と、推定した背景の色（測れなければ `None`）。
pub type Probe<'a> = (&'a Signature, Option<[u8; 3]>);

/// 自動で選んだ色の基準（[`pick_reference`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pick {
    /// 基準にする項目の番号
    pub index: usize,
    /// この項目を基準にしたとき、寄せられる（または寄せる必要が無い）と見込んだ
    /// ほかの項目の数
    pub compatible: usize,
    /// 見込みを測れた項目の数（選んだ項目を含む）
    pub measured: usize,
    /// どの候補にも寄せられる項目が 1 つも無く、真ん中を決められなかったので、
    /// 測れた中で先頭の項目に落とした
    pub fallback: bool,
}

/// 項目ごとの署名と背景の色から、色の基準にする項目を選ぶ。
///
/// 候補ごとに、ほかの全項目をその候補へ突き合わせ（[`fit`] と [`fit_tone`] を
/// [`choose`] で選ぶ、実際に当てるときと同じ門）、次の順で比べる。
///
/// 1. 寄せられる（`Apply`）か寄せる必要が無い（`NoChange`）項目が多い
/// 2. ほかの項目との色差（ΔE76）の和が小さい——セットの真ん中にいる
/// 3. 先に並んでいる
///
/// **色違いの 1 枚や外れた露出の 1 枚は、1 で落ちるか 2 で負ける。** 和を取るのは
/// 測れた項目すべてで、寄せられない項目も含める（外れ値の候補はそこで大きくなる）。
/// 候補ごとの計算は独立で、並べ替えずに番号順に比べるので、スレッド数に依らない。
///
/// **どの候補を基準にしても寄せられる項目が 1 つも無いなら、測れた中で先頭の項目を
/// 返す**（`fallback`）。全点が互いに色違いのセットに「真ん中」は無く、色差の和で
/// 選ぶと並べ方と無関係な 1 枚が基準になる——先頭のほうが利用者に読める。
///
/// 測れた項目が 1 つも無ければ `None`。
pub fn pick_reference(probes: &[Option<Probe<'_>>]) -> Option<Pick> {
    use rayon::prelude::*;
    let measured = probes.iter().filter(|p| p.is_some()).count();
    let scores: Vec<Option<(usize, f64)>> = (0..probes.len())
        .into_par_iter()
        .map(|r| {
            let (reference, reference_bg) = probes[r]?;
            let (mut compatible, mut distance) = (0usize, 0f64);
            for (i, probe) in probes.iter().enumerate() {
                let Some((item, item_bg)) = *probe else {
                    continue;
                };
                if i == r {
                    continue;
                }
                let pair = item_bg.zip(reference_bg);
                let diagonal = fit(
                    item,
                    reference,
                    pair.and_then(|(a, b)| background_gain(a, b)),
                );
                let tone = fit_tone(item, reference, pair.and_then(|(a, b)| backgrounds(a, b)));
                let (chosen, decision) = choose(&diagonal, tone.as_ref());
                if matches!(decision, Decision::Apply | Decision::NoChange) {
                    compatible += 1;
                }
                if chosen.bands > 0 {
                    distance += chosen.delta_e_before;
                }
            }
            Some((compatible, distance))
        })
        .collect();
    let mut best: Option<(usize, usize, f64)> = None;
    for (index, score) in scores.into_iter().enumerate() {
        let Some((compatible, distance)) = score else {
            continue;
        };
        let better = match best {
            None => true,
            Some((_, c, d)) => compatible > c || (compatible == c && distance < d),
        };
        if better {
            best = Some((index, compatible, distance));
        }
    }
    let (index, compatible, _) = best?;
    if compatible == 0 {
        let first = probes.iter().position(Option::is_some)?;
        return Some(Pick {
            index: first,
            compatible: 0,
            measured,
            fallback: true,
        });
    }
    Some(Pick {
        index,
        compatible,
        measured,
        fallback: false,
    })
}

/// ゲインの 256 通りの行き先（`color::normalize` の `GainTable` と同じ作り）。
struct GainTable {
    value: [[u8; 256]; 3],
    /// **新たに**線形の上限を超えるか（元から 255 のチャンネルは数えない）
    clips: [[bool; 256]; 3],
}

impl GainTable {
    fn build(curve: Curve) -> Self {
        let lut = srgb_linear_lut();
        let mut table = Self {
            value: [[0; 256]; 3],
            clips: [[false; 256]; 3],
        };
        for c in 0..3 {
            let g = curve.gain[c] as f32;
            for (v, &base) in lut.iter().enumerate() {
                // 対角ゲインは Phase 39 と同じ f32 の積で作る（出力のバイト列を変えない）
                let linear = if curve.is_diagonal() {
                    base * g
                } else {
                    curve.map(c, f64::from(base)) as f32
                };
                table.value[c][v] = linear_to_srgb_u8(linear);
                table.clips[c][v] = v < 255 && linear > 1.0;
            }
        }
        table
    }

    fn is_identity(&self) -> bool {
        (0..3).all(|c| (0..256).all(|v| self.value[c][v] == v as u8))
    }

    fn map(&self, p: [u8; 3]) -> [u8; 3] {
        [
            self.value[0][p[0] as usize],
            self.value[1][p[1] as usize],
            self.value[2][p[2] as usize],
        ]
    }
}

/// `gain` が 8bit の上で画素を 1 つも動かさないか。
pub fn is_identity(curve: impl Into<Curve>) -> bool {
    GainTable::build(curve.into()).is_identity()
}

/// `gain` を当てたときの白飛び。どちらも署名と同じ画素（商品の中まで不透明な画素）
/// に対する割合なので、[`Signature::blown_ratio`] とそのまま比べられる。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clip {
    /// 当てたことで**新たに**白へ飽和する画素の割合（元から飛んでいた画素は数えない）
    pub new: f64,
    /// 当てた後に飛んでいる画素の割合（元から飛んでいた分も含む）
    pub blown_after: f64,
}

/// `gain` を当てたら、白飛びがどれだけ増えるか。画素は動かさない。
pub fn clip_ratio(image: &RgbaImage, curve: impl Into<Curve>) -> Clip {
    let table = GainTable::build(curve.into());
    let (mut new, mut blown, mut total) = (0u64, 0u64, 0u64);
    for_each_solid(image, |_, _, p| {
        total += 1;
        if level_of(table.map(p)) > CODE_MAX {
            blown += 1;
        }
        if level_of(p) <= CODE_MAX && (0..3).any(|c| table.clips[c][p[c] as usize]) {
            new += 1;
        }
    });
    let share = |n: u64| {
        if total == 0 {
            0.0
        } else {
            n as f64 / total as f64
        }
    };
    Clip {
        new: share(new),
        blown_after: share(blown),
    }
}

/// 当てると、基準が飛んでいない面まで白へ飛ばすか。
///
/// **当てた後の飛びの総量を、基準の飛びと比べる**（`reference_blown` は基準の
/// [`Signature::blown_ratio`]）。新たに飛ぶ量だけを見ると、元から基準と同じだけ
/// 飛んでいる項目が、別の面をさらに同じだけ飛ばしても通ってしまう。
pub fn would_clip(clip: Clip, reference_blown: f64) -> bool {
    clip.blown_after > reference_blown + CLIP_BUDGET
}

/// ゲインを当てる。**アルファは触らない。** 完全に透明な画素は動かさない。
pub fn apply(image: &mut RgbaImage, curve: impl Into<Curve>) {
    let table = GainTable::build(curve.into());
    for p in image.pixels_mut() {
        if p[3] == 0 {
            continue;
        }
        let [r, g, b] = table.map([p[0], p[1], p[2]]);
        (p[0], p[1], p[2]) = (r, g, b);
    }
}

/// 商品の画素が、元の画像から出力までにどれだけ動いたか（ΔE76）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shift {
    pub mean: f64,
    /// 95% 点（0.1 刻み）
    pub p95: f64,
    pub max: f64,
    /// 比べた画素の数
    pub pixels: u64,
}

/// `before` と `after` の同じ位置の画素を、`after` の中まで不透明な画素について比べる。
///
/// **縁の半透明画素は比べない。** そこは背景の色を抜いた後の色で、動いているのが
/// 正しい。寸法が違えば `None`。
pub fn shift(before: &RgbaImage, after: &RgbaImage) -> Option<Shift> {
    if before.dimensions() != after.dimensions() {
        return None;
    }
    let lut = srgb_linear_lut();
    let lab_of =
        |p: [u8; 3]| linear_to_lab([lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize]]);
    let w = before.width() as usize;
    let src = before.as_raw();
    // 0.1 刻みのヒストグラム（ΔE 0〜200）。分位点を配列なしで出す
    let mut histogram = vec![0u64; 2001];
    let (mut sum, mut max, mut pixels) = (0f64, 0f64, 0u64);
    for_each_solid(after, |x, y, q| {
        let i = (y as usize * w + x as usize) * 4;
        let p = [src[i], src[i + 1], src[i + 2]];
        pixels += 1;
        if p == q {
            histogram[0] += 1;
            return;
        }
        let d = f64::from(delta_e76_f32(lab_of(p), lab_of(q)));
        sum += d;
        max = max.max(d);
        histogram[((d * 10.0).round() as usize).min(2000)] += 1;
    });
    if pixels == 0 {
        return None;
    }
    let target = (pixels as f64 * 0.95).ceil() as u64;
    let mut seen = 0u64;
    let mut p95 = 0.0;
    for (bin, &count) in histogram.iter().enumerate() {
        seen += count;
        if seen >= target {
            p95 = bin as f64 / 10.0;
            break;
        }
    }
    Some(Shift {
        mean: sum / pixels as f64,
        p95,
        max,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// 記録へ書いた署名は、読み戻すと 1 ビットも違わない（JSON を通しても）。
    #[test]
    fn a_signature_survives_the_state_record() {
        let signature = measure(&product([0.6, 0.3, 0.2], [1.0, 1.0, 1.0])).unwrap();
        let record = signature.to_record();
        // 空の段は書かない
        assert!(record.levels.len() < 256);
        let text = serde_json::to_string(&record).unwrap();
        let back: SignatureRecord = serde_json::from_str(&text).unwrap();
        assert_eq!(Signature::from_record(&back), Some(signature));
        // 256 段の外の符号は壊れた記録として断る
        let mut broken = back.clone();
        broken.levels.push([256, 1, 1, 1, 1]);
        assert_eq!(Signature::from_record(&broken), None);
    }

    /// 模様のある商品（明るさの違う縞と、無彩色の印字）を透明な地に置く。
    fn product(colour: [f32; 3], gain: [f32; 3]) -> RgbaImage {
        let mut img = RgbaImage::new(200, 160);
        for (x, y, p) in img.enumerate_pixels_mut() {
            if !(20..180).contains(&x) || !(20..140).contains(&y) {
                continue;
            }
            // 陰影: 左から右へ 0.35〜1.0 倍。8px ごとに無彩色の印字が入る
            let shade = 0.35 + 0.65 * (x - 20) as f32 / 160.0;
            let base = if (x / 8 + y / 8) % 5 == 0 {
                [0.6, 0.6, 0.6]
            } else {
                colour
            };
            let v = [
                base[0] * shade * gain[0],
                base[1] * shade * gain[1],
                base[2] * shade * gain[2],
            ];
            *p = Rgba([
                linear_to_srgb_u8(v[0]),
                linear_to_srgb_u8(v[1]),
                linear_to_srgb_u8(v[2]),
                255,
            ]);
        }
        img
    }

    const TEAL: [f32; 3] = [0.10, 0.35, 0.30];

    fn fit_of(item: &RgbaImage, reference: &RgbaImage, bg: Option<[f64; 3]>) -> Fit {
        fit(&measure(item).unwrap(), &measure(reference).unwrap(), bg)
    }

    /// 掛けたゲインの逆数が出る（露出・色かぶり・その両方）。
    #[test]
    fn the_gain_that_was_applied_is_recovered() {
        let reference = product(TEAL, [1.0; 3]);
        for g in [
            [0.7f32, 0.7, 0.7],
            [1.4, 1.4, 1.4],
            [1.10, 1.0, 0.88],
            [0.9 * 1.3, 1.3, 1.12 * 1.3],
        ] {
            let item = product(TEAL, g);
            let bg = [
                1.0 / f64::from(g[0]),
                1.0 / f64::from(g[1]),
                1.0 / f64::from(g[2]),
            ];
            let f = fit_of(&item, &reference, Some(bg));
            for c in 0..3 {
                let want = 1.0 / f64::from(g[c]);
                // 色かぶりは最大のチャンネルの順位を少し入れ替えるので、帯の組が
                // わずかにずれる（実写の掃引でも log2 で 0.03 まで）
                assert!(
                    (f.gain[c] / want - 1.0).abs() < 0.04,
                    "{g:?} の成分 {c}: {} != {want}",
                    f.gain[c]
                );
            }
            assert_eq!(decide(&f), Decision::Apply, "{g:?}: {f:?}");
            assert!(f.delta_e_after < 0.5, "{g:?}: {f:?}");
            assert!(f.delta_e_before > NO_CHANGE_DELTA_E);
        }
    }

    /// 当てた後に測り直すと、基準との色差が消えている。
    #[test]
    fn applying_the_gain_closes_the_measured_difference() {
        let reference = product(TEAL, [1.0; 3]);
        let mut item = product(TEAL, [1.3, 1.25, 1.1]);
        let f = fit_of(&item, &reference, None);
        assert!(f.delta_e_before > 5.0);
        apply(&mut item, f.gain);
        let after = fit_of(&item, &reference, None);
        assert!(after.delta_e_before < 0.5, "{after:?}");
    }

    /// 差が無ければ直さない（両側: 同じ画像と、見分けのつかない差）。
    #[test]
    fn a_difference_too_small_to_see_is_left_alone() {
        let reference = product(TEAL, [1.0; 3]);
        for g in [[1.0f32; 3], [1.01, 1.01, 1.01]] {
            let f = fit_of(&product(TEAL, g), &reference, Some([1.0; 3]));
            assert_eq!(decide(&f), Decision::NoChange, "{g:?}: {f:?}");
        }
    }

    /// 商品だけが違う（背景は動いていない）なら当てない。濃淡違いは商品の画素だけ
    /// からは露出の差と区別できず、背景との照合だけが止める。
    #[test]
    fn a_product_that_differs_while_the_background_does_not_is_refused() {
        let reference = product(TEAL, [1.0; 3]);
        let lighter = product(TEAL, [1.3, 1.3, 1.3]);
        let f = fit_of(&lighter, &reference, Some([1.0; 3]));
        assert_eq!(decide(&f), Decision::BackgroundDisagrees, "{f:?}");
        // 同じ差でも、背景が同じだけ動いていれば撮影条件の違いである
        let bg = [1.0 / 1.3; 3];
        assert_eq!(
            decide(&fit_of(&lighter, &reference, Some(bg))),
            Decision::Apply
        );
        // 背景が使えなければ裏づけが取れないので当てない
        assert_eq!(
            decide(&fit_of(&lighter, &reference, None)),
            Decision::BackgroundUnusable
        );
    }

    /// 色違いの別商品は、背景が何を言っていてもゲインの大きさで断る。
    #[test]
    fn another_colourway_is_out_of_range() {
        let reference = product(TEAL, [1.0; 3]);
        let red = product([0.45, 0.05, 0.06], [1.0; 3]);
        let f = fit_of(&red, &reference, None);
        assert!(f.cast > MAX_CAST, "{f:?}");
        assert_eq!(decide(&f), Decision::GainOutOfRange);
        // 露出の差が大きすぎる側
        let dark = product(TEAL, [0.3, 0.3, 0.3]);
        let f = fit_of(&dark, &reference, Some([1.0 / 0.3; 3]));
        assert!(f.exposure_stops > MAX_EXPOSURE_STOPS, "{f:?}");
        assert_eq!(decide(&f), Decision::GainOutOfRange);
    }

    /// 背景の色は、飛んでいれば照合に使わない。
    #[test]
    fn a_blown_background_says_nothing() {
        assert!(background_gain([255, 255, 255], [240, 240, 240]).is_none());
        assert!(background_gain([240, 240, 240], [253, 253, 253]).is_none());
        assert!(background_gain([5, 5, 5], [240, 240, 240]).is_none());
        let g = background_gain([200, 200, 200], [220, 220, 220]).unwrap();
        assert!(g.iter().all(|&v| v > 1.2 && v < 1.3), "{g:?}");
    }

    /// 縁の半透明画素と、その近くの画素は標本にならない。
    #[test]
    fn translucent_rims_are_not_sampled() {
        let mut img = product(TEAL, [1.0; 3]);
        let clean = measure(&img).unwrap();
        // 外周 2px を半透明の真っ赤にする（背景の色が混ざった縁の代わり）
        for (x, y, p) in img.enumerate_pixels_mut() {
            let rim = (20..22).contains(&x)
                || (178..180).contains(&x)
                || (20..22).contains(&y)
                || (138..140).contains(&y);
            if p[3] > 0 && rim {
                *p = Rgba([255, 0, 0, 128]);
            }
        }
        let rimmed = measure(&img).unwrap();
        // 縁の赤は入らない。縁から 2px ぶん内側が収縮で外れるだけ
        assert!(rimmed.samples() < clean.samples());
        let f = fit(&rimmed, &clean, None);
        assert!(f.delta_e_before < 0.5, "{f:?}");
    }

    /// 飛んだ画素は標本から外れ、外れた割合が違っても同じ順位の区間で比べる。
    #[test]
    fn clipped_pixels_do_not_bias_the_gain() {
        let reference = product([0.5, 0.45, 0.35], [1.0; 3]);
        // 2 倍にすると明るい側が飛ぶ
        let item = product([0.5, 0.45, 0.35], [2.0; 3]);
        let sig = measure(&item).unwrap();
        assert!(sig.blown_ratio() > 0.08, "{}", sig.blown_ratio());
        let f = fit(&sig, &measure(&reference).unwrap(), None);
        for c in 0..3 {
            assert!((f.gain[c] - 0.5).abs() < 0.02, "{:?}", f.gain);
        }
    }

    /// 標本が足りなければ測れない。
    #[test]
    fn an_image_without_a_product_is_not_measured() {
        assert!(measure(&RgbaImage::new(64, 64)).is_none());
        let mut blown = RgbaImage::new(64, 64);
        for p in blown.pixels_mut() {
            *p = Rgba([255, 255, 255, 255]);
        }
        assert!(measure(&blown).is_none(), "飛んだ画素だけの商品");
    }

    /// 白飛びの門は、基準が飛んでいない面を飛ばすときだけ閉じる。
    #[test]
    fn clipping_is_judged_against_the_reference() {
        let img = product([0.5, 0.45, 0.35], [1.0; 3]);
        let clip = clip_ratio(&img, [2.0; 3]);
        assert!(clip.new > 0.04, "{clip:?}");
        assert!(clip.blown_after >= clip.new, "{clip:?}");
        assert!(would_clip(clip, 0.0));
        assert!(
            !would_clip(clip, clip.blown_after),
            "基準の同じ面が飛んでいる"
        );
        let darker = clip_ratio(&img, [0.5; 3]);
        assert_eq!((darker.new, darker.blown_after), (0.0, 0.0));
        // **元から飛んでいる分も、当てた後の飛びに数える。** 新たに飛ぶ量だけを見ると、
        // 基準と同じだけ飛んでいる項目が別の面をさらに飛ばしても通ってしまう
        let unchanged = clip_ratio(&product([0.5, 0.45, 0.35], [2.0; 3]), [1.0; 3]);
        assert_eq!(unchanged.new, 0.0);
        assert!(unchanged.blown_after > 0.04, "{unchanged:?}");
    }

    /// 画素を動かさずに測った「当てた後」は、当ててから測った値と同じになる。
    #[test]
    fn the_gained_signature_is_what_apply_produces() {
        let mut img = product(TEAL, [0.6; 3]);
        let gain = [1.4, 1.3, 1.2];
        let predicted = measure_gained(&img, gain).unwrap();
        apply(&mut img, gain);
        let actual = measure(&img).unwrap();
        assert_eq!(predicted.samples(), actual.samples());
        assert_eq!(predicted.mean(), actual.mean());
        assert_eq!(predicted.blown_ratio(), actual.blown_ratio());
    }

    /// 透明な画素は動かさず、アルファも触らない。
    #[test]
    fn apply_leaves_alpha_and_transparent_pixels_alone() {
        let mut img = product(TEAL, [1.0; 3]);
        img.put_pixel(0, 0, Rgba([10, 20, 30, 0]));
        let before = img.clone();
        apply(&mut img, [1.2, 1.0, 0.9]);
        assert_eq!(*img.get_pixel(0, 0), Rgba([10, 20, 30, 0]));
        for (p, q) in img.pixels().zip(before.pixels()) {
            assert_eq!(p[3], q[3]);
        }
        assert_ne!(img, before);
        assert!(is_identity([1.0, 1.001, 0.999]));
        assert!(!is_identity([1.05, 1.0, 1.0]));
    }

    /// 動いた量は、動かしていなければ 0、ゲインを当てればその分だけ出る。
    #[test]
    fn the_shift_reports_how_far_the_product_moved() {
        let before = product(TEAL, [1.0; 3]);
        let same = shift(&before, &before).unwrap();
        assert_eq!((same.mean, same.p95, same.max), (0.0, 0.0, 0.0));
        let mut after = before.clone();
        apply(&mut after, [1.3; 3]);
        let moved = shift(&before, &after).unwrap();
        assert!(moved.mean > 3.0 && moved.p95 >= moved.mean && moved.max >= moved.p95);
        assert!(shift(&before, &RgbaImage::new(3, 3)).is_none());
    }

    /// 同じ画像からは同じ署名が出る（和は整数で持つ）。
    #[test]
    fn the_signature_is_deterministic() {
        let img = product(TEAL, [1.1, 1.0, 0.9]);
        assert_eq!(measure(&img), measure(&img));
    }

    /// 線形光へ指数を掛けた商品（階調の違い）。`product` と同じ模様。
    fn toned(colour: [f32; 3], gamma: f32) -> RgbaImage {
        let mut img = product(colour, [1.0; 3]);
        let lut = srgb_linear_lut();
        for p in img.pixels_mut() {
            if p[3] == 0 {
                continue;
            }
            for c in 0..3 {
                p[c] = linear_to_srgb_u8(lut[p[c] as usize].powf(gamma));
            }
        }
        img
    }

    /// 階調の違いは、指数ごと突き合わせると背景とも合い、残差が下がる。
    #[test]
    fn a_tone_curve_is_recovered_and_chosen() {
        let reference = product(TEAL, [1.0; 3]);
        let paper = 0.5f64;
        for gamma in [0.9f64, 1.1] {
            let item = toned(TEAL, gamma as f32);
            let (a, b) = (measure(&item).unwrap(), measure(&reference).unwrap());
            // 背景にも同じ指数が掛かっている（撮影の側の違い）
            let item_bg = paper.powf(gamma);
            let diagonal = fit(&a, &b, Some([paper / item_bg; 3]));
            let tone = fit_tone(&a, &b, Some(([item_bg; 3], [paper; 3]))).unwrap();
            assert!((tone.gamma - 1.0 / gamma).abs() < 0.02, "{gamma}: {tone:?}");
            assert!(
                tone.residual < diagonal.residual / 2.0,
                "{tone:?} {diagonal:?}"
            );
            assert!(
                tone.background_disagreement.unwrap() < MAX_BACKGROUND_DISAGREEMENT / 2.0,
                "{tone:?}"
            );
            let (chosen, decision) = choose(&diagonal, Some(&tone));
            assert_eq!(decision, Decision::Apply, "{gamma}: {tone:?} {diagonal:?}");
            assert_eq!(chosen.gamma, tone.gamma);
        }
    }

    /// 露出だけの違いでは、階調の写像を採らない（指数が 1 から離れない）。
    #[test]
    fn an_exposure_difference_stays_diagonal() {
        let reference = product(TEAL, [1.0; 3]);
        let item = product(TEAL, [0.7; 3]);
        let (a, b) = (measure(&item).unwrap(), measure(&reference).unwrap());
        let bg = 1.0 / 0.7;
        let diagonal = fit(&a, &b, Some([bg; 3]));
        let tone = fit_tone(&a, &b, Some(([0.35; 3], [0.5; 3])));
        let (chosen, decision) = choose(&diagonal, tone.as_ref());
        assert_eq!(decision, Decision::Apply);
        assert_eq!(chosen, diagonal);
        assert_eq!(chosen.curve(), Curve::gain(diagonal.gain));
    }

    /// 背景の動かない色違いは、階調の写像でも背景と食い違う。
    #[test]
    fn a_tone_curve_does_not_excuse_a_different_product() {
        let reference = product(TEAL, [1.0; 3]);
        // 商品だけ濃い（背景は同じ）
        let item = product(TEAL, [0.7; 3]);
        let (a, b) = (measure(&item).unwrap(), measure(&reference).unwrap());
        let diagonal = fit(&a, &b, Some([1.0; 3]));
        let tone = fit_tone(&a, &b, Some(([0.5; 3], [0.5; 3])));
        let (_, decision) = choose(&diagonal, tone.as_ref());
        assert_eq!(decision, Decision::BackgroundDisagrees);
    }

    /// 真ん中の項目を選ぶ。色違いの 1 点と外れた露出の 1 点は選ばない。
    #[test]
    fn the_reference_is_the_middle_of_the_set() {
        let paper = |k: f32| linear_to_srgb_u8(0.5 * k);
        let items = [
            (product([0.30, 0.10, 0.35], [1.0; 3]), 1.0f32),
            (product(TEAL, [2.0; 3]), 2.0),
            (product(TEAL, [1.0; 3]), 1.0),
            (product(TEAL, [0.85; 3]), 0.85),
            (product(TEAL, [1.15; 3]), 1.15),
        ];
        let signatures: Vec<Signature> = items.iter().map(|(i, _)| measure(i).unwrap()).collect();
        let probes: Vec<Option<Probe<'_>>> = signatures
            .iter()
            .zip(&items)
            .map(|(s, (_, k))| Some((s, Some([paper(*k); 3]))))
            .collect();
        let pick = pick_reference(&probes).unwrap();
        assert_eq!(pick.index, 2, "{pick:?}");
        assert!(!pick.fallback);
        assert_eq!(pick.measured, 5);
        // 測れない項目は候補から外れ、全点が無理なら先頭へ落ちる
        let mut none: Vec<Option<Probe<'_>>> = vec![None; 2];
        none.push(probes[0]);
        let pick = pick_reference(&none).unwrap();
        assert_eq!((pick.index, pick.fallback), (2, true));
        assert_eq!(pick_reference(&[None, None]), None);
    }
}
