//! セット間の色・露出の揃え（`kiri::color::match_color`）の掃引表を作る。
//!
//! 正解つき実写ベンチ（`out/bench` の `<name>.png` と `<name>.alpha.png`）から、
//! 「同じ商品を別の条件で撮った版」と「色違いの別商品に見立てた版」を**決定的に**
//! 作り、補正の手法ごとの残差（ΔE）と、門が両者を分けるかを並べる。素材は大きいので
//! リポジトリには入れない。docs/phases/20-phase-39.md と 22-phase-41.md の表はこれの出力である。
//!
//! ```text
//! cargo run --release --example match_color_bench -- /path/to/out/bench            # 手法の比較
//! cargo run --release --example match_color_bench -- /path/to/out/bench --gates    # 門の掃引
//! cargo run --release --example match_color_bench -- /path/to/out/bench --gates --tone  # 階調の写像（Phase 41）
//! cargo run --release --example match_color_bench -- /path/to/out/bench --write /tmp/set
//! ```
//!
//! `--write <dir>` は CLI（`kiri batch`）へ通すためのセットをファイルへ書く。
//!
//! 同じ商品の複数アングルの実写は手元に無い。**写真の変わり方を真似た変種**
//! （露出・色温度・色かぶり・階調・JPEG・回転・切り出し）で代える。色のある商品も
//! 実写に無いので、実写の陰影（輝度）へ色を載せて作る（`tint`）。

use std::path::Path;

use image::imageops::{self, FilterType};
use image::{GrayImage, Rgba, RgbaImage};
use kiri::color::lab::{delta_e76_f32, linear_to_lab, linear_to_srgb_u8, srgb_linear_lut};
use kiri::color::match_color::{self as mc, Signature};

/// 1 枚の写真と、その商品の正解アルファ（0 / 255）。
#[derive(Clone)]
struct Shot {
    img: RgbaImage,
    alpha: GrayImage,
}

impl Shot {
    fn load(dir: &str, name: &str, long: u32) -> Shot {
        let img = image::open(Path::new(dir).join(format!("{name}.png")))
            .unwrap()
            .to_rgba8();
        let alpha = image::open(Path::new(dir).join(format!("{name}.alpha.png")))
            .unwrap()
            .to_luma8();
        let (w, h) = img.dimensions();
        let s = f64::from(long) / f64::from(w.max(h));
        let (nw, nh) = (
            (f64::from(w) * s).round() as u32,
            (f64::from(h) * s).round() as u32,
        );
        let img = imageops::resize(&img, nw, nh, FilterType::Lanczos3);
        let mut alpha = imageops::resize(&alpha, nw, nh, FilterType::Triangle);
        for p in alpha.pixels_mut() {
            p[0] = if p[0] >= 128 { 255 } else { 0 };
        }
        Shot { img, alpha }
    }

    /// 切り抜いた姿（`cutout` の `result.image` にあたる）。
    fn cut(&self) -> RgbaImage {
        let mut out = self.img.clone();
        for (p, a) in out.pixels_mut().zip(self.alpha.pixels()) {
            p[3] = a[0];
        }
        out
    }

    /// 画素ごとの写像（線形 RGB → 線形 RGB）。`product_only` なら商品だけへ掛ける。
    fn map(&self, product_only: bool, f: impl Fn([f32; 3]) -> [f32; 3]) -> Shot {
        let lut = srgb_linear_lut();
        let mut out = self.clone();
        for (p, a) in out.img.pixels_mut().zip(self.alpha.pixels()) {
            if product_only && a[0] == 0 {
                continue;
            }
            let v = f([lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize]]);
            *p = Rgba([
                linear_to_srgb_u8(v[0]),
                linear_to_srgb_u8(v[1]),
                linear_to_srgb_u8(v[2]),
                255,
            ]);
        }
        out
    }

    fn gain(&self, g: [f32; 3]) -> Shot {
        self.map(false, |v| [v[0] * g[0], v[1] * g[1], v[2] * g[2]])
    }

    fn ev(&self, stops: f32) -> Shot {
        let k = 2f32.powf(stops);
        self.gain([k, k, k])
    }

    /// 階調（コントラスト）の違い。対角ゲインでは表せない変わり方。
    fn gamma(&self, g: f32) -> Shot {
        self.map(false, |v| [v[0].powf(g), v[1].powf(g), v[2].powf(g)])
    }

    fn jpeg(&self, q: u8) -> Shot {
        let rgb = image::DynamicImage::ImageRgba8(self.img.clone()).to_rgb8();
        let mut buf = Vec::new();
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, q);
        rgb.write_with_encoder(enc).unwrap();
        Shot {
            img: image::load_from_memory(&buf).unwrap().to_rgba8(),
            alpha: self.alpha.clone(),
        }
    }

    fn rot90(&self) -> Shot {
        Shot {
            img: imageops::rotate90(&self.img),
            alpha: imageops::rotate90(&self.alpha),
        }
    }

    /// 商品の外接矩形のうち、横方向の `from..to`（0〜1）だけが写る構図へ切り出す。
    /// 背景の余白は残す（外周が背景であることは保つ）。
    fn crop_product(&self, from: f64, to: f64) -> Shot {
        let (w, h) = self.img.dimensions();
        let (mut x1, mut x2) = (w, 0u32);
        for (x, _, a) in self.alpha.enumerate_pixels() {
            if a[0] > 0 {
                x1 = x1.min(x);
                x2 = x2.max(x);
            }
        }
        let span = f64::from(x2 - x1);
        let cx1 = x1 + (span * from) as u32;
        let cx2 = x1 + (span * to) as u32;
        let mut out = self.clone();
        // 写らない側の商品は背景の色（外周の中央値）で塗りつぶす
        let bg = border_median(self);
        for y in 0..h {
            for x in 0..w {
                if (x < cx1 || x > cx2) && self.alpha.get_pixel(x, y)[0] > 0 {
                    out.img.put_pixel(x, y, Rgba([bg[0], bg[1], bg[2], 255]));
                    out.alpha.put_pixel(x, y, image::Luma([0]));
                }
            }
        }
        out
    }

    /// 商品の輝度（線形）の分位点。
    fn product_luma_quantile(&self, q: f64) -> f32 {
        let lut = srgb_linear_lut();
        let mut ys: Vec<f32> = self
            .img
            .pixels()
            .zip(self.alpha.pixels())
            .filter(|(_, a)| a[0] > 0)
            .map(|(p, _)| luma([lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize]]))
            .collect();
        ys.sort_by(f32::total_cmp);
        ys[((ys.len() - 1) as f64 * q) as usize]
    }

    /// 実写の陰影へ色を載せる。**色のある商品の代わり。**
    ///
    /// 商品の輝度の 75% 点が `albedo` になるように、輝度の比で塗る。`anchor` なら
    /// 輝度の上位 8%（印字・ハイライト）は無彩色のまま残す——実際の商品が持つ
    /// 「色の付いていない部分」の代わりである。
    fn tint(&self, albedo: [f32; 3], anchor: bool) -> Shot {
        let y75 = self.product_luma_quantile(0.75).max(1e-4);
        let y92 = self.product_luma_quantile(0.92);
        let grey = luma(albedo);
        self.map(true, |v| {
            let y = luma(v);
            let s = y / y75;
            if anchor && y >= y92 {
                [s * grey, s * grey, s * grey]
            } else {
                [s * albedo[0], s * albedo[1], s * albedo[2]]
            }
        })
    }

    /// 左右で色の違う商品（表と裏で色の比率が違う商品の代わり）。
    fn two_tone(&self, left: [f32; 3], right: [f32; 3]) -> Shot {
        let (w, _) = self.img.dimensions();
        let a = self.tint(left, false);
        let b = self.tint(right, false);
        let mut out = a.clone();
        let mid = self.product_mid_x();
        for y in 0..self.img.height() {
            for x in mid..w {
                out.img.put_pixel(x, y, *b.img.get_pixel(x, y));
            }
        }
        out
    }

    fn product_mid_x(&self) -> u32 {
        let (mut x1, mut x2) = (self.img.width(), 0u32);
        for (x, _, a) in self.alpha.enumerate_pixels() {
            if a[0] > 0 {
                x1 = x1.min(x);
                x2 = x2.max(x);
            }
        }
        (x1 + x2) / 2
    }

    /// 商品だけの色相を回す（色違いの別商品の代わり）。
    fn hue(&self, degrees: f32) -> Shot {
        let (s, c) = degrees.to_radians().sin_cos();
        self.map(true, |v| {
            let lab = linear_to_lab(v);
            lab_to_linear([lab[0], lab[1] * c - lab[2] * s, lab[1] * s + lab[2] * c])
        })
    }

    /// 商品だけを明るく／暗くする（濃淡違いの別商品の代わり）。
    fn shade(&self, k: f32) -> Shot {
        self.map(true, |v| [v[0] * k, v[1] * k, v[2] * k])
    }
}

fn luma(v: [f32; 3]) -> f32 {
    0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]
}

fn lab_to_linear(lab: [f32; 3]) -> [f32; 3] {
    let fy = (lab[0] + 16.0) / 116.0;
    let fx = fy + lab[1] / 500.0;
    let fz = fy - lab[2] / 200.0;
    let inv = |t: f32| {
        if t > 0.206_893 {
            t * t * t
        } else {
            (t - 16.0 / 116.0) / 7.787
        }
    };
    let (x, y, z) = (inv(fx) * 0.950_47, inv(fy), inv(fz) * 1.088_83);
    [
        3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z,
        -0.969_266 * x + 1.876_010_8 * y + 0.041_556 * z,
        0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z,
    ]
}

/// 外周の背景（アルファ 0）の中央値。`cutout` の `background.rgb` の代わり。
fn border_median(shot: &Shot) -> [u8; 3] {
    let (w, h) = shot.img.dimensions();
    let band = (w.max(h) / 50).max(2);
    let mut ch: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for (x, y, p) in shot.img.enumerate_pixels() {
        let edge = x < band || y < band || x >= w - band || y >= h - band;
        if edge && shot.alpha.get_pixel(x, y)[0] == 0 {
            for c in 0..3 {
                ch[c].push(p[c]);
            }
        }
    }
    let mut out = [0u8; 3];
    for c in 0..3 {
        ch[c].sort_unstable();
        out[c] = ch[c][ch[c].len() / 2];
    }
    out
}

/// 商品の画素ごとの ΔE の平均（`a` と `b` は同じ構図）。
fn pixel_delta_e(a: &RgbaImage, b: &RgbaImage, alpha: &GrayImage) -> f64 {
    let lut = srgb_linear_lut();
    let lab =
        |p: &Rgba<u8>| linear_to_lab([lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize]]);
    let (mut sum, mut n) = (0f64, 0u64);
    for ((p, q), m) in a.pixels().zip(b.pixels()).zip(alpha.pixels()) {
        if m[0] == 255 {
            sum += f64::from(delta_e76_f32(lab(p), lab(q)));
            n += 1;
        }
    }
    sum / n.max(1) as f64
}

// ---- 比べる手法 -------------------------------------------------------------

/// 有効な標本（`mc::measure` と同じ条件）の線形 RGB。
fn samples(cut: &RgbaImage) -> Vec<[f32; 3]> {
    let lut = srgb_linear_lut();
    let mut out = Vec::new();
    mc::for_each_sample(cut, |p| {
        out.push([lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize]]);
    });
    out
}

fn mean3(v: &[[f32; 3]]) -> [f64; 3] {
    let mut s = [0f64; 3];
    for p in v {
        for c in 0..3 {
            s[c] += f64::from(p[c]);
        }
    }
    s.map(|x| x / v.len().max(1) as f64)
}

fn median3(v: &[[f32; 3]]) -> [f64; 3] {
    let mut out = [0f64; 3];
    for c in 0..3 {
        let mut ch: Vec<f32> = v.iter().map(|p| p[c]).collect();
        ch.sort_by(f32::total_cmp);
        out[c] = f64::from(ch[ch.len() / 2]);
    }
    out
}

fn apply_gain(cut: &RgbaImage, g: impl Into<mc::Curve>) -> RgbaImage {
    let mut out = cut.clone();
    mc::apply(&mut out, g);
    out
}

/// Lab の平均と標準偏差を合わせる（Reinhard の色転写）。
fn reinhard(cut: &RgbaImage, item: &[[f32; 3]], reference: &[[f32; 3]]) -> RgbaImage {
    let stat = |v: &[[f32; 3]]| {
        let labs: Vec<[f32; 3]> = v.iter().map(|p| linear_to_lab(*p)).collect();
        let m = mean3(&labs);
        let mut sd = [0f64; 3];
        for p in &labs {
            for c in 0..3 {
                sd[c] += (f64::from(p[c]) - m[c]).powi(2);
            }
        }
        (m, sd.map(|x| (x / labs.len() as f64).sqrt().max(1e-3)))
    };
    let (mi, si) = stat(item);
    let (mr, sr) = stat(reference);
    let lut = srgb_linear_lut();
    let mut out = cut.clone();
    for p in out.pixels_mut() {
        if p[3] == 0 {
            continue;
        }
        let lab = linear_to_lab([lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize]]);
        let mut t = [0f32; 3];
        for c in 0..3 {
            t[c] = ((f64::from(lab[c]) - mi[c]) * sr[c] / si[c] + mr[c]) as f32;
        }
        let v = lab_to_linear(t);
        p[0] = linear_to_srgb_u8(v[0]);
        p[1] = linear_to_srgb_u8(v[1]);
        p[2] = linear_to_srgb_u8(v[2]);
    }
    out
}

const METHODS: [&str; 6] = [
    "平均ゲイン",
    "中央値ゲイン",
    "輝度だけ",
    "Lab 平均・分散",
    "帯の最小二乗",
    "帯の対数中央値",
];

/// 手法ごとに補正した姿を返す。
fn correct(method: usize, cut: &RgbaImage, reference: &RgbaImage) -> RgbaImage {
    let (si, sr) = (samples(cut), samples(reference));
    let ratio = |a: [f64; 3], b: [f64; 3]| [b[0] / a[0], b[1] / a[1], b[2] / a[2]];
    match method {
        0 => apply_gain(cut, ratio(mean3(&si), mean3(&sr))),
        1 => apply_gain(cut, ratio(median3(&si), median3(&sr))),
        2 => {
            let (a, b) = (mean3(&si), mean3(&sr));
            let y = |m: [f64; 3]| 0.2126 * m[0] + 0.7152 * m[1] + 0.0722 * m[2];
            let k = y(b) / y(a);
            apply_gain(cut, [k, k, k])
        }
        3 => reinhard(cut, &si, &sr),
        4 | 5 => {
            let (a, b) = (mc::measure(cut).unwrap(), mc::measure(reference).unwrap());
            let g = if method == 4 {
                mc::gain_least_squares(&a, &b)
            } else {
                mc::gain_log_median(&a, &b)
            };
            apply_gain(cut, g)
        }
        _ => unreachable!(),
    }
}

// ---- 素材 -------------------------------------------------------------------

const RED: [f32; 3] = [0.45, 0.04, 0.05];
const BLUE: [f32; 3] = [0.05, 0.12, 0.42];
const BEIGE: [f32; 3] = [0.55, 0.45, 0.32];
const TEAL: [f32; 3] = [0.06, 0.30, 0.28];

fn bases(dir: &str) -> Vec<(String, Shot)> {
    let remote = Shot::load(dir, "remote", 1600);
    let keyboard = Shot::load(dir, "keyboard", 1600);
    vec![
        ("remote（黒）".into(), remote.clone()),
        ("keyboard（黒＋白い印字）".into(), keyboard.clone()),
        ("remote 赤（一様）".into(), remote.tint(RED, false)),
        ("remote 赤＋無彩色".into(), remote.tint(RED, true)),
        ("keyboard 青＋無彩色".into(), keyboard.tint(BLUE, true)),
        ("remote ベージュ（一様）".into(), remote.tint(BEIGE, false)),
        ("keyboard 青緑（一様）".into(), keyboard.tint(TEAL, false)),
    ]
}

/// 同じ商品を別の条件で撮った版。`(名前, 撮った姿, 正解＝構図だけ同じにした元)`
fn same_product(base: &Shot) -> Vec<(String, Shot, Shot)> {
    let mut v: Vec<(String, Shot, Shot)> = Vec::new();
    let mut push = |name: &str, shot: Shot, truth: Shot| v.push((name.to_string(), shot, truth));
    for s in [-1.0f32, -0.5, -0.3, 0.3, 0.5, 1.0] {
        push(&format!("露出 {s:+}EV"), base.ev(s), base.clone());
    }
    push(
        "暖色 1.10/1/0.88",
        base.gain([1.10, 1.0, 0.88]),
        base.clone(),
    );
    push(
        "寒色 0.90/1/1.12",
        base.gain([0.90, 1.0, 1.12]),
        base.clone(),
    );
    push(
        "強い暖色 1.25/1/0.78",
        base.gain([1.25, 1.0, 0.78]),
        base.clone(),
    );
    push(
        "緑かぶり 1/1.08/1",
        base.gain([1.0, 1.08, 1.0]),
        base.clone(),
    );
    push(
        "マゼンタ 1.06/0.94/1.06",
        base.gain([1.06, 0.94, 1.06]),
        base.clone(),
    );
    push(
        "+0.5EV と暖色",
        base.ev(0.5).gain([1.10, 1.0, 0.88]),
        base.clone(),
    );
    push("階調 γ0.9", base.gamma(0.9), base.clone());
    push("階調 γ1.1", base.gamma(1.1), base.clone());
    push("JPEG80 だけ", base.jpeg(80), base.clone());
    push("90 度回転 +0.5EV", base.rot90().ev(0.5), base.rot90());
    let c70 = base.crop_product(0.0, 0.7);
    push("切り出し 70% と暖色", c70.gain([1.10, 1.0, 0.88]), c70);
    let c50 = base.crop_product(0.5, 1.0);
    push("切り出し 50% -0.5EV", c50.ev(-0.5), c50);
    v
}

/// 色違いの別商品に見立てた版（揃えてはいけない）。
fn other_product(base: &Shot) -> Vec<(String, Shot)> {
    let mut v = Vec::new();
    for d in [15.0f32, 30.0, 60.0, 120.0, 180.0] {
        v.push((format!("色相 {d}°"), base.hue(d)));
    }
    for k in [0.7f32, 0.85, 1.2, 1.5] {
        v.push((format!("濃淡 x{k}"), base.shade(k)));
    }
    v
}

fn fmt(v: f64) -> String {
    format!("{v:.2}")
}

/// 手法の比較。同じ商品の版を基準（元）へ合わせ、正解との画素ごとの ΔE を並べる。
fn methods(dir: &str) {
    println!("| 素材 | 版 | 補正前 | {} |", METHODS.join(" | "));
    println!("|---|---|---|{}", "---|".repeat(METHODS.len()));
    let mut total = vec![(0f64, 0f64, 0usize); METHODS.len()];
    let mut before_total = 0f64;
    for (name, base) in bases(dir) {
        let reference = base.cut();
        for (variant, shot, truth) in same_product(&base) {
            let cut = shot.cut();
            let truth_cut = truth.cut();
            let before = pixel_delta_e(&cut, &truth_cut, &truth.alpha);
            before_total += before;
            let mut cells = Vec::new();
            for (m, sum) in total.iter_mut().enumerate() {
                let fixed = correct(m, &cut, &reference);
                let r = pixel_delta_e(&fixed, &truth_cut, &truth.alpha);
                sum.0 += r;
                sum.1 = sum.1.max(r);
                sum.2 += 1;
                cells.push(fmt(r));
            }
            println!(
                "| {name} | {variant} | {} | {} |",
                fmt(before),
                cells.join(" | ")
            );
        }
    }
    let n = total[0].2 as f64;
    println!(
        "| **平均** | | {} | {} |",
        fmt(before_total / n),
        total
            .iter()
            .map(|t| fmt(t.0 / n))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    println!(
        "| **最大** | | | {} |",
        total
            .iter()
            .map(|t| fmt(t.1))
            .collect::<Vec<_>>()
            .join(" | ")
    );
}

fn gate_row(kind: &str, name: &str, variant: &str, shot: &Shot, base: &Shot, truth: Option<&Shot>) {
    let (cut, reference) = (shot.cut(), base.cut());
    let (Some(a), Some(b)): (Option<Signature>, Option<Signature>) =
        (mc::measure(&cut), mc::measure(&reference))
    else {
        println!("| {kind} | {name} | {variant} | 測れない |");
        return;
    };
    let bg = if std::env::args().any(|a| a == "--no-background") {
        None
    } else {
        mc::background_gain(border_median(shot), border_median(base))
    };
    let fit = mc::fit(&a, &b, bg);
    let decision = mc::decide(&fit);
    if std::env::args().any(|a| a == "--tone") {
        let backgrounds = if std::env::args().any(|a| a == "--no-background") {
            None
        } else {
            mc::backgrounds(border_median(shot), border_median(base))
        };
        let tone = mc::fit_tone(&a, &b, backgrounds);
        let chosen = mc::choose(&fit, tone.as_ref());
        let harm = truth.map(|t| {
            let fixed = apply_gain(&cut, chosen.0.curve());
            (
                pixel_delta_e(&cut, &t.cut(), &t.alpha),
                pixel_delta_e(&fixed, &t.cut(), &t.alpha),
            )
        });
        println!(
            "| {kind} | {name} | {variant} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            decision.as_str(),
            tone.as_ref()
                .map_or("-".into(), |t| format!("{:.3}", t.gamma)),
            tone.as_ref()
                .map_or("-".into(), |t| format!("{:+.2}", t.exposure_stops)),
            tone.as_ref().map_or("-".into(), |t| format!(
                "{} → {}",
                fmt(t.residual_before),
                fmt(t.residual)
            )),
            fmt(fit.residual),
            tone.as_ref()
                .and_then(|t| t.background_disagreement)
                .map_or("-".into(), |v| format!("{v:.3}")),
            harm.map_or("-".into(), |h| fmt(h.0)),
            harm.map_or("-".into(), |h| fmt(h.1)),
            if chosen.0.gamma == 1.0 {
                "gain"
            } else {
                "tone"
            },
            chosen.1.as_str(),
        );
        return;
    }
    // 当てたときの、正解との画素ごとの ΔE（色違いの版には正解が無い）
    let harm = truth.map(|t| {
        let fixed = apply_gain(&cut, fit.gain);
        (
            pixel_delta_e(&cut, &t.cut(), &t.alpha),
            pixel_delta_e(&fixed, &t.cut(), &t.alpha),
        )
    });
    println!(
        "| {kind} | {name} | {variant} | {} | {} | {:+.2} | {:.3} | {} → {} | {:.3} / {:.3} | {} | {} | {} | {} |",
        fmt(fit.delta_e_before),
        fmt(fit.delta_e_after),
        fit.exposure_stops,
        fit.cast,
        fmt(fit.residual_before),
        fmt(fit.residual),
        a.blown_ratio(),
        mc::clip_ratio(&cut, fit.gain).new,
        fit.background_disagreement
            .map_or("-".into(), |v| format!("{v:.3}")),
        harm.map_or("-".into(), |h| fmt(h.0)),
        harm.map_or("-".into(), |h| fmt(h.1)),
        decision.as_str(),
    );
}

/// 門の掃引。当ててよい版（同じ商品）と当ててはいけない版（色違い・構図違い）で、
/// 門が見る量を並べる。
fn gates(dir: &str) {
    if std::env::args().any(|a| a == "--tone") {
        println!(
            "| 種別 | 素材 | 版 | ゲインの判定 | γ | EV | 階調の帯の残差 前 → 後 | ゲインの帯の残差 | 階調の背景との食い違い | 正解との ΔE 前 | 当てた後 | 写像 | 判定 |"
        );
        println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    } else {
        println!(
            "| 種別 | 素材 | 版 | 色差 前 | 色差 後 | EV | 色かぶり | 帯の残差 前 → 後 | 飛び / 新たに飛ぶ | 背景との食い違い | 正解との ΔE 前 | 当てた後 | 判定 |"
        );
        println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    }
    for (name, base) in bases(dir) {
        for (variant, shot, truth) in same_product(&base) {
            gate_row("同じ商品", &name, &variant, &shot, &base, Some(&truth));
        }
        for (variant, shot) in other_product(&base) {
            gate_row("色違い", &name, &variant, &shot, &base, None);
        }
    }
    // 構図で見える面が変わる商品。正解は「何もしない」
    for (name, src, l, r) in [
        ("remote 赤/ベージュ", "remote", RED, BEIGE),
        ("keyboard 青/青緑", "keyboard", BLUE, TEAL),
        ("remote 赤/青", "remote", RED, BLUE),
    ] {
        let base = Shot::load(dir, src, 1600).two_tone(l, r);
        for (variant, from, to) in [
            ("左 65% だけ", 0.0, 0.65),
            ("右 65% だけ", 0.35, 1.0),
            ("左 80% だけ", 0.0, 0.8),
            ("左 40% だけ", 0.0, 0.4),
        ] {
            let view = base.crop_product(from, to);
            gate_row("構図違い", name, variant, &view, &base, Some(&view));
            let lit = view.ev(0.3);
            gate_row(
                "構図違い",
                name,
                &format!("{variant} +0.3EV"),
                &lit,
                &base,
                Some(&view),
            );
        }
    }
}

fn write(dir: &str, out: &str) {
    std::fs::create_dir_all(out).unwrap();
    let save = |shot: &Shot, name: &str| {
        image::DynamicImage::ImageRgba8(shot.img.clone())
            .to_rgb8()
            .save(Path::new(out).join(format!("{name}.png")))
            .unwrap();
    };
    for (src, albedo, tag) in [
        ("remote", RED, "remote_red"),
        ("keyboard", BLUE, "keyboard_blue"),
    ] {
        let base = Shot::load(dir, src, 2000).tint(albedo, true);
        save(&base, &format!("{tag}_a"));
        save(&base.ev(0.5), &format!("{tag}_ev"));
        save(&base.gain([1.10, 1.0, 0.88]), &format!("{tag}_warm"));
        save(
            &base.rot90().ev(-0.5).gain([0.90, 1.0, 1.12]),
            &format!("{tag}_rot"),
        );
        save(&base.crop_product(0.0, 0.7).ev(0.3), &format!("{tag}_crop"));
        save(&base.hue(60.0), &format!("{tag}_hue60"));
        save(&base.shade(1.5), &format!("{tag}_shade"));
        save(&base.gamma(1.1), &format!("{tag}_gamma"));
    }
}

fn main() {
    let dir = std::env::args().nth(1).expect("ベンチのディレクトリを渡す");
    match std::env::args().nth(2).as_deref() {
        Some("--gates") => gates(&dir),
        Some("--write") => write(&dir, &std::env::args().nth(3).expect("書き出し先を渡す")),
        _ => methods(&dir),
    }
}
