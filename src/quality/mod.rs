//! 素材そのものの出来を測る（画質ゲート、Phase 38）。
//!
//! 切り抜きの診断（`cutout::diagnostics`）は「切り方」を採点するが、**素材が
//! 最初からぼけている・拡大されている・JPEG で潰れている**ことは見ていない。
//! 輪郭がどれほどきれいに切れても、ピンボケの素材から出た成果物はピンボケである。
//! ここでは 3 つを測り、機械可読な警告と次の一手を返す。
//!
//! - **立ち上がり幅**（`edge_spread`）——商品の輪郭と内部の強いエッジの 10–90% の幅。
//!   ピンボケは「エッジがあればその鋭さ」で測る。分散や勾配エネルギーは
//!   模様の無い商品（白いマグ）で鮮明でも小さいので使わない
//! - **実効解像度**（`effective_long_side`）——原寸のタイルのパワースペクトルが
//!   低域から 25dB 落ちる周波数。拡大済みの素材は画素数があっても高域が無い
//! - **JPEG のブロック**（`jpeg_blocking`）——8x8 格子の境の段差と中の段差の比
//!
//! **kiri は直さない。** 撮り直しも元ファイルの取り寄せも kiri の外の手である。
//! ここがやるのは測って、どこが・どれだけ悪いかを返すことだけである。
//!
//! # 決定性
//!
//! 並列は rayon で、浮動小数を足す箇所は並列の外（行・列ごとの結果を順に
//! 連結してから整列する）か、整数の和である。同じ画素からは同じ値が出る。
//!
//! 測定の根拠と掃引表は docs/phases/19-phase-38.md にある。

pub mod blocking;
pub mod luma;
mod report;
pub mod spectrum;
pub mod spread;

use image::RgbaImage;
use rayon::prelude::*;

use crate::cutout::Mask;
use crate::cutout::regions::{self, Grid, Measure, Region, Tally};
use luma::{WorkLuma, scan};
use spread::{EdgeSample, edge_samples};

/// ぼけたエッジとみなす立ち上がり幅（長辺 1000px 換算の px）。
///
/// 鮮明な実写のエッジは 0.8 前後（中位値）、σ 1px@1000 のガウスぼかしで 2.5 前後に
/// なる。表は docs/phases/19-phase-38.md。
pub const BLUR_WIDTH_AT_1000: f64 = 2.0;

/// ぼけたエッジとみなすのに要る、測った面での幅の下限(px)。
///
/// **縮小しただけの鮮明な素材を守るための下限である。** 測った面の上では、
/// どれほど鮮明なエッジでも 10–90% の幅は 1.5px 前後ある（画素の格子そのもの）。
/// 長辺 700px の素材ではそれが長辺 1000px 換算で 2.2 になり、換算の幅だけで
/// 判定すると「縮めただけ」をぼけと呼ぶ。素材の画素で見ても広いときだけ数える。
pub const BLUR_WIDTH_MIN_PX: f64 = 2.5;

/// セルを「ぼけている」と言うのに要るエッジの本数。
pub const MIN_CELL_EDGES: u64 = 16;

/// `blurred_share` を出すのに要る、測れたセルの数。
pub const MIN_CELLS: usize = 4;

/// この値を超える `blurred_share` で `SOURCE_BLURRY` を出す。
pub const BLURRED_SHARE_WARN: f64 = 0.25;

/// 実効解像度の打ち切りとみなす、低域からの落ち(dB)。
pub const CUTOFF_DB: f64 = 25.0;

/// この値を下回る `effective_ratio` を拡大済みとみなす。
pub const EFFECTIVE_RATIO_WARN: f64 = 0.75;

/// 拡大済みでも、実効の長辺がこれ以上あれば警告しない(px)。
///
/// `profile::CANVAS_LADDER` の 2 段目。これだけあれば 1500 の段を、中身を
/// 引き伸ばさずに埋められる。
pub const EFFECTIVE_LONG_SIDE_WARN: u32 = 1500;

/// この値を超える `jpeg_blocking` で `SOURCE_JPEG_BLOCKING` を出す。
pub const JPEG_BLOCKING_WARN: f64 = 1.75;

/// `SOURCE_JPEG_BLOCKING` を出すのに要る `jpeg_blocking_step`（輝度）。
///
/// **比だけでは、完全に平らな合成画像で誤る。** 背景が平らな合成画像を JPEG に
/// すると、格子の中の段差がほぼ 0 になり、輝度 0.6 の段差で比が 13 になる
/// （`tests/cli.rs` の合成の素材）。人の目に見えるのは段差そのものなので、
/// 絶対の大きさも併せて見る。実写の JPEG 品質 75 は 1.24〜2.16、品質 90〜95 は
/// 0.67〜1.06 で、品質 90〜95 を分けているのは比のほうである
pub const JPEG_STEP_MIN: f64 = 1.0;

/// この値を超える `output_scale` で `OUTPUT_UPSCALED` を出す。
pub const OUTPUT_SCALE_WARN: f64 = 1.50;

/// スペクトルを測るタイルの最大数。
pub const MAX_TILES: usize = 64;

/// 商品の面をどこから取ったか。結果 JSON の `quality.measured_on`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// 切り抜きの最終マスクの前景（`cutout`）
    Mask,
    /// 色（またはモデル）で見立てた主体の矩形（`info`、信頼度 High のとき）
    Subject,
    /// 画像のアルファ（透過を持つ完成品、`lint`）
    Alpha,
    /// 画像全体（主体を見立てられなかったとき）
    Image,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Mask => "mask",
            Source::Subject => "subject",
            Source::Alpha => "alpha",
            Source::Image => "image",
        }
    }
}

/// どこを商品として測るか。
pub enum Area<'a> {
    Mask(&'a Mask),
    /// 両端を含む `[x1, y1, x2, y2]`
    Rect([u32; 4]),
    Alpha,
    Image,
}

impl Area<'_> {
    fn source(&self) -> Source {
        match self {
            Area::Mask(_) => Source::Mask,
            Area::Rect(_) => Source::Subject,
            Area::Alpha => Source::Alpha,
            Area::Image => Source::Image,
        }
    }
}

/// マスクとアルファの前景を、輪郭のエッジが入るよう外へ広げる幅（測った面の px）。
const AREA_GROW: usize = 3;

/// 測った値。
#[derive(Debug, Clone, PartialEq)]
pub struct Quality {
    pub source: Source,
    /// 原寸の寸法
    pub width: u32,
    pub height: u32,
    /// 拾ったエッジの本数
    pub edge_count: usize,
    /// 立ち上がり幅の中位値（長辺 1000px 換算の px）。エッジが無ければ None
    pub edge_spread: Option<f64>,
    /// 同じ中位値を素材の px で
    pub edge_spread_px: Option<f64>,
    /// 測れたセルのうち、ぼけているセルの割合。セルが足りなければ None
    pub blurred_share: Option<f64>,
    /// 実効の長辺(px)。タイルが取れなければ None
    pub effective_long_side: Option<u32>,
    /// 実効の長辺 / 実際の長辺
    pub effective_ratio: Option<f64>,
    /// 格子の境の段差 / 中の段差。平らな所が無ければ None
    pub jpeg_blocking: Option<f64>,
    /// 格子の境の段差 − 中の段差（輝度）
    pub jpeg_blocking_step: Option<f64>,
    /// 区間を出すための局所の集計
    pub local: BlurLocal,
}

/// ぼけの局所の集計。警告が出たときだけ区間に束ねる。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BlurLocal {
    pub grid: Grid,
    pub cells: Vec<Tally>,
    /// 原寸の座標と幅（長辺 1000px 換算の px、素材の px）
    pub samples: Vec<(u32, u32, f64, f64)>,
}

/// ぼけている区間 1 つ。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlurRegion {
    pub region: Region,
    /// 区間の中のエッジの立ち上がり幅の中位値（長辺 1000px 換算の px）
    pub edge_spread: f64,
    /// 同じ中位値を素材の px で
    pub edge_spread_px: f64,
}

impl Quality {
    pub fn long_side(&self) -> u32 {
        self.width.max(self.height)
    }

    /// `SOURCE_BLURRY` を出すか。
    pub fn is_blurry(&self) -> bool {
        self.blurred_share.is_some_and(|s| s > BLURRED_SHARE_WARN)
    }

    /// `SOURCE_LOW_EFFECTIVE_RESOLUTION` を出すか。
    ///
    /// **ぼけていると言ったときは言わない。** ボケも拡大も高域を消すので、
    /// ぼけた素材の実効解像度は必ず低く出る。同じ原因を 2 つの code で言うと、
    /// エージェントは手が 2 つあると読む（ぼけの手は撮り直しで、元ファイルを
    /// 探しても直らない）。値は `quality.effective_long_side` に常に出る。
    pub fn is_low_resolution(&self) -> bool {
        !self.is_blurry()
            && self
                .effective_ratio
                .is_some_and(|r| r < EFFECTIVE_RATIO_WARN)
            && self
                .effective_long_side
                .is_some_and(|e| e < EFFECTIVE_LONG_SIDE_WARN)
    }

    /// `SOURCE_JPEG_BLOCKING` を出すか。
    pub fn is_blocky(&self) -> bool {
        self.jpeg_blocking.is_some_and(|b| b > JPEG_BLOCKING_WARN)
            && self.jpeg_blocking_step.is_some_and(|s| s >= JPEG_STEP_MIN)
    }

    /// キャンバスへの倍率から、中身が実際に何倍へ引き伸ばされるか。
    ///
    /// 実効解像度が測れなければ、画素の倍率をそのまま返す。
    pub fn output_scale(&self, canvas_scale: f64) -> f64 {
        match self.effective_ratio {
            Some(r) if r > 0.0 => canvas_scale / r,
            _ => canvas_scale,
        }
    }

    /// ぼけている区間。悪い順に最大 5 個。
    pub fn blur_regions(&self) -> Vec<BlurRegion> {
        let local = &self.local;
        let found = regions::regions(
            &local.grid,
            &local.cells,
            Measure::Blur {
                min: MIN_CELL_EDGES,
            },
            0.5,
            0,
        );
        found
            .into_iter()
            .map(|region| {
                let (x1, y1, x2, y2) = region.bbox;
                let mut at_1000 = Vec::new();
                let mut px = Vec::new();
                for &(x, y, a, p) in &local.samples {
                    if x >= x1 && x <= x2 && y >= y1 && y <= y2 {
                        at_1000.push(a);
                        px.push(p);
                    }
                }
                BlurRegion {
                    region,
                    edge_spread: median(&mut at_1000).unwrap_or(0.0),
                    edge_spread_px: median(&mut px).unwrap_or(0.0),
                }
            })
            .collect()
    }
}

/// 中位値（偶数個なら下側）。空なら None。
fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    Some(values[(values.len() - 1) / 2])
}

/// 素材を測る。
pub fn measure(image: &RgbaImage, area: Area<'_>) -> Quality {
    let (w, h) = image.dimensions();
    let source = area.source();
    if w == 0 || h == 0 {
        return Quality {
            source,
            width: w,
            height: h,
            edge_count: 0,
            edge_spread: None,
            edge_spread_px: None,
            blurred_share: None,
            effective_long_side: None,
            effective_ratio: None,
            jpeg_blocking: None,
            jpeg_blocking_step: None,
            local: BlurLocal::default(),
        };
    }
    // ブロックは原寸の全体、残り 2 つは縮めた面から。原寸は 1 度だけ舐める
    let (luma, residues) = scan(image);
    let inside = inside_map(image, &luma, &area);
    let samples = edge_samples(&luma, &|x, y| {
        inside
            .as_ref()
            .is_none_or(|m| m[(y as usize) * (luma.width as usize) + x as usize])
    });
    let blur = blur_of(&luma, &samples, w, h);
    let (effective_long_side, effective_ratio) = effective_of(image, &luma, &samples);
    let (blocking, step) = (residues.ratio(), residues.step());
    Quality {
        source,
        width: w,
        height: h,
        edge_count: samples.len(),
        edge_spread: blur.spread,
        edge_spread_px: blur.spread_px,
        blurred_share: blur.share,
        effective_long_side,
        effective_ratio,
        jpeg_blocking: blocking,
        jpeg_blocking_step: blocking.and(step),
        local: blur.local,
    }
}

/// 測った面の画素ごとの「商品の中か」。全体を測るときは None。
fn inside_map(image: &RgbaImage, luma: &WorkLuma, area: &Area<'_>) -> Option<Vec<bool>> {
    let (ww, wh, f) = (luma.width as usize, luma.height as usize, luma.factor);
    let (w, h) = image.dimensions();
    let centre = |x: usize, y: usize| {
        (
            (x as u32 * f + f / 2).min(w - 1),
            (y as u32 * f + f / 2).min(h - 1),
        )
    };
    let fill = |test: &(dyn Fn(u32, u32) -> bool + Sync)| {
        let mut map = vec![false; ww * wh];
        map.par_chunks_mut(ww).enumerate().for_each(|(y, line)| {
            for (x, v) in line.iter_mut().enumerate() {
                let (cx, cy) = centre(x, y);
                *v = test(cx, cy);
            }
        });
        map
    };
    match area {
        Area::Image => None,
        Area::Rect([x1, y1, x2, y2]) => Some(fill(&|cx, cy| {
            cx >= *x1 && cx <= *x2 && cy >= *y1 && cy <= *y2
        })),
        Area::Mask(mask) => {
            let (mw, mh) = (mask.width(), mask.height());
            let map = fill(&|cx, cy| mask.get(cx.min(mw - 1), cy.min(mh - 1)) >= 128);
            Some(grow(&map, ww, wh, AREA_GROW))
        }
        Area::Alpha => {
            let map = fill(&|cx, cy| image.get_pixel(cx, cy)[3] >= 128);
            Some(grow(&map, ww, wh, AREA_GROW))
        }
    }
}

/// 真の画素を、チェビシェフ距離 `r` まで広げる（行の窓 → 列の窓）。
fn grow(map: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    // 行の窓。窓の中の真の数を持ち回す
    let mut rows = vec![false; map.len()];
    rows.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
        let line = &map[y * w..(y + 1) * w];
        let mut count = line[..r.min(w)].iter().filter(|&&v| v).count();
        for x in 0..w {
            if x + r < w && line[x + r] {
                count += 1;
            }
            if x > r && line[x - r - 1] {
                count -= 1;
            }
            out[x] = count > 0;
        }
    });
    // 列の窓。出力の行ごとに、上下 r 行の論理和を取る
    let mut out = vec![false; map.len()];
    out.par_chunks_mut(w).enumerate().for_each(|(y, line)| {
        let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
        for yy in a..=b {
            for (o, &v) in line.iter_mut().zip(&rows[yy * w..(yy + 1) * w]) {
                *o |= v;
            }
        }
    });
    out
}

struct Blur {
    spread: Option<f64>,
    spread_px: Option<f64>,
    share: Option<f64>,
    local: BlurLocal,
}

/// 立ち上がり幅の中位値と、セルごとのぼけ。
fn blur_of(luma: &WorkLuma, samples: &[EdgeSample], w: u32, h: u32) -> Blur {
    let work_long = f64::from(luma.width.max(luma.height));
    let to_1000 = 1000.0 / work_long;
    let factor = f64::from(luma.factor);
    let grid = Grid::new(w, h, crate::cutout::diagnostics::scale_at_1000(w, h));
    let mut cells = grid.tallies();
    let mut kept = Vec::with_capacity(samples.len());
    for s in samples {
        let width = f64::from(s.width);
        let at_1000 = width * to_1000;
        let blurred = at_1000 > BLUR_WIDTH_AT_1000 && width > BLUR_WIDTH_MIN_PX;
        let f = luma.factor;
        let (x, y) = ((s.x * f + f / 2).min(w - 1), (s.y * f + f / 2).min(h - 1));
        let cell = &mut cells[grid.index(x, y)];
        cell.see(x, y);
        cell.den += 1;
        cell.num += u64::from(blurred);
        kept.push((x, y, at_1000, width * factor));
    }
    let measurable: Vec<&Tally> = cells.iter().filter(|t| t.den >= MIN_CELL_EDGES).collect();
    let share = (measurable.len() >= MIN_CELLS).then(|| {
        let blurred = measurable.iter().filter(|t| t.num * 2 > t.den).count();
        blurred as f64 / measurable.len() as f64
    });
    let mut at_1000: Vec<f64> = kept.iter().map(|k| k.2).collect();
    let mut px: Vec<f64> = kept.iter().map(|k| k.3).collect();
    Blur {
        spread: median(&mut at_1000),
        spread_px: median(&mut px),
        share,
        local: BlurLocal {
            grid,
            cells,
            samples: kept,
        },
    }
}

/// 段差の大きいエッジを中心に原寸のタイルを取り、スペクトルの打ち切りを測る。
fn effective_of(
    image: &RgbaImage,
    luma: &WorkLuma,
    samples: &[EdgeSample],
) -> (Option<u32>, Option<f64>) {
    let (w, h) = image.dimensions();
    let tile = spectrum::TILE as u32;
    if w < tile || h < tile {
        return (None, None);
    }
    let mut order: Vec<&EdgeSample> = samples.iter().collect();
    // 段差の降順。同じ段差は拾った順（行 → 列の決まった順）のまま
    order.sort_by(|a, b| b.contrast.total_cmp(&a.contrast));
    let f = luma.factor;
    let mut tiles: Vec<(u32, u32)> = Vec::new();
    for s in order {
        if tiles.len() >= MAX_TILES {
            break;
        }
        let (cx, cy) = (s.x * f + f / 2, s.y * f + f / 2);
        let x0 = cx.saturating_sub(tile / 2).min(w - tile);
        let y0 = cy.saturating_sub(tile / 2).min(h - tile);
        if tiles
            .iter()
            .any(|&(tx, ty)| tx.abs_diff(x0) < tile && ty.abs_diff(y0) < tile)
        {
            continue;
        }
        tiles.push((x0, y0));
    }
    let Some(power) = spectrum::mean_power(image, &tiles) else {
        return (None, None);
    };
    let Some(ratio) = spectrum::cutoff_ratio(&power, CUTOFF_DB) else {
        return (None, None);
    };
    let long = image.width().max(image.height());
    let effective = (f64::from(long) * ratio).round() as u32;
    (Some(effective), Some(ratio))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use image::imageops::{self, FilterType};

    /// 決定的な擬似乱数（座標から作る。順に引かないので並びに依らない）。
    fn hash(x: u32, y: u32, salt: u32) -> u32 {
        let mut v = x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B) ^ salt;
        v ^= v >> 15;
        v = v.wrapping_mul(0x2C1B_3C6D);
        v ^= v >> 12;
        v
    }

    /// 平らな背景（245）の中央に、`cell` px 四方の濃淡の升を敷き詰めた商品を置く。
    /// `noise` は商品の画素ごとの揺らぎの幅（高域を持たせる）。
    fn scene(w: u32, h: u32, cell: u32, noise: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let inside = x >= w / 4 && x < w * 3 / 4 && y >= h / 5 && y < h * 4 / 5;
            if !inside {
                return Rgba([245, 245, 245, 255]);
            }
            let level = [40u32, 90, 140, 190][(hash(x / cell, y / cell, 1) % 4) as usize];
            let jitter = if noise > 0 {
                hash(x, y, 2) % (2 * noise + 1)
            } else {
                0
            };
            let v = (level + jitter).saturating_sub(noise).min(255) as u8;
            Rgba([v, v, v, 255])
        })
    }

    fn blurred(img: &RgbaImage, sigma_at_1000: f32) -> RgbaImage {
        let long = img.width().max(img.height()) as f32;
        imageops::blur(img, sigma_at_1000 * long / 1000.0)
    }

    #[test]
    fn a_sharp_scene_is_not_blurry() {
        let q = measure(&scene(800, 600, 12, 0), Area::Image);
        assert!(q.edge_count > 1000, "{q:?}");
        assert!(q.edge_spread.unwrap() < 1.5, "{:?}", q.edge_spread);
        assert!(q.blurred_share.unwrap() < 0.1, "{:?}", q.blurred_share);
        assert!(!q.is_blurry());
    }

    /// σ 2px（長辺 1000px 換算）のぼかしは、全体がぼけていると言う。
    #[test]
    fn a_blurred_scene_is_blurry() {
        let q = measure(&blurred(&scene(800, 600, 12, 0), 2.0), Area::Image);
        assert!(q.edge_spread.unwrap() > BLUR_WIDTH_AT_1000, "{q:?}");
        assert!(q.blurred_share.unwrap() > 0.9, "{:?}", q.blurred_share);
        assert!(q.is_blurry());
        // ボケは実効解像度の警告にしない（同じ原因を 2 つの code で言わない）
        assert!(!q.is_low_resolution());
        let codes: Vec<_> = q.warnings().iter().map(|w| w.code).collect();
        assert_eq!(codes, [crate::warning::WarningCode::SourceBlurry]);
    }

    /// **縮めただけの鮮明な素材をぼけと呼ばない。** 縮小で勾配は相対的に
    /// 強まるが、幅は測った面の画素の格子より細くならない（`BLUR_WIDTH_MIN_PX`）。
    #[test]
    fn a_downscaled_sharp_scene_is_not_blurry() {
        let big = scene(3200, 2400, 48, 0);
        for long in [1000u32, 700, 500] {
            let small = imageops::resize(&big, long, long * 3 / 4, FilterType::Lanczos3);
            let q = measure(&small, Area::Image);
            assert!(!q.is_blurry(), "{long}: {q:?}");
            assert!(!q.is_low_resolution(), "{long}: {q:?}");
        }
    }

    /// 左半分だけぼかすと、区間は左半分を指す。悪い順に並ぶ。
    #[test]
    fn a_half_blurred_scene_names_the_blurred_half() {
        let sharp = scene(800, 600, 12, 0);
        let soft = blurred(&sharp, 4.0);
        let mut img = sharp.clone();
        for y in 0..600 {
            for x in 0..400 {
                img.put_pixel(x, y, *soft.get_pixel(x, y));
            }
        }
        let q = measure(&img, Area::Image);
        assert!(q.is_blurry(), "{q:?}");
        let regions = q.blur_regions();
        assert!(!regions.is_empty());
        for r in &regions {
            // 区間の右端は真ん中を大きく越えない（セル 1 つぶんまで）
            assert!(r.region.bbox.2 < 400 + 64, "{regions:?}");
            assert!(r.edge_spread > BLUR_WIDTH_AT_1000, "{regions:?}");
        }
        assert!(
            regions
                .windows(2)
                .all(|p| p[0].region.score >= p[1].region.score),
            "{regions:?}"
        );
    }

    /// 縮小してから拡大した素材は、画素数があっても実効解像度が低い。
    #[test]
    fn an_upscaled_scene_has_a_low_effective_resolution() {
        let native = scene(2000, 1500, 3, 30);
        let q = measure(&native, Area::Image);
        assert!(q.effective_ratio.unwrap() > 0.9, "{q:?}");
        assert!(!q.is_low_resolution());

        let small = imageops::resize(&native, 1000, 750, FilterType::Lanczos3);
        let up = imageops::resize(&small, 2000, 1500, FilterType::Lanczos3);
        let q = measure(&up, Area::Image);
        let ratio = q.effective_ratio.unwrap();
        assert!(ratio < EFFECTIVE_RATIO_WARN, "{q:?}");
        assert!(ratio > 0.4, "2 倍の拡大なら 0.5 前後: {q:?}");
        assert!(!q.is_blurry(), "{q:?}");
        assert!(q.is_low_resolution(), "{q:?}");

        // 中身の倍率は画素の倍率を実効の比で割り戻したもの
        assert!((q.output_scale(0.5) - 0.5 / ratio).abs() < 1e-12);
    }

    /// 3 倍に拡大した素材を画素で 0.9 倍に縮めて置いても、中身は 1.5 倍を超えて
    /// 引き伸ばされる。画素の倍率が 1 を超えるときは `CANVAS_UPSCALED` の仕事。
    #[test]
    fn placing_an_upscaled_scene_stretches_its_content() {
        let native = scene(2000, 1500, 3, 30);
        let small = imageops::resize(&native, 667, 500, FilterType::Lanczos3);
        let up = imageops::resize(&small, 2000, 1500, FilterType::Lanczos3);
        let q = measure(&up, Area::Image);
        assert!(!q.is_blurry(), "{q:?}");
        assert!(q.output_scale(0.9) > OUTPUT_SCALE_WARN, "{q:?}");
        let w = q.output_warning(0.9).expect("OUTPUT_UPSCALED");
        assert_eq!(w.code, crate::warning::WarningCode::OutputUpscaled);
        assert!(q.output_warning(1.2).is_none());
        // 鮮明な素材は同じ倍率で置いても言わない
        let sharp = measure(&native, Area::Image);
        assert!(sharp.output_warning(0.9).is_none(), "{sharp:?}");
    }

    /// 強く圧縮した JPEG は格子の段差を持ち、同じ画素の可逆版は持たない。
    #[test]
    fn a_heavily_compressed_jpeg_shows_blocks() {
        // なだらかな勾配の上に商品。勾配は平らな所を作り、そこに格子が出る。
        // 勾配の 1 段は 8 の倍数に揃わない間隔（4.9px と 9.6px）で来る。格子 1 つで
        // 輝度 2 ほど動くので、潰れた格子の境には輝度 2 前後の段差が出る
        let img = RgbaImage::from_fn(640, 480, |x, y| {
            let base = 60 + x * 130 / 640 + y * 50 / 480;
            let inside = (160..480).contains(&x) && (120..360).contains(&y);
            let v = if inside { base / 2 } else { base } as u8;
            Rgba([v, v, v / 2 + 60, 255])
        });
        let clean = measure(&img, Area::Image);
        assert!(!clean.is_blocky(), "{clean:?}");

        let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
        let mut buf = Vec::new();
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 20);
        rgb.write_with_encoder(enc).unwrap();
        let decoded = image::load_from_memory(&buf).unwrap().to_rgba8();
        let q = measure(&decoded, Area::Image);
        assert!(q.jpeg_blocking.unwrap() > JPEG_BLOCKING_WARN, "{q:?}");
        assert!(q.jpeg_blocking_step.unwrap() >= JPEG_STEP_MIN, "{q:?}");
        assert!(q.is_blocky());
    }

    /// エッジの無い素材は「測れない」で、合格（0）とは言わない。警告も出さない。
    #[test]
    fn a_featureless_image_is_not_measured_and_not_warned() {
        let flat = RgbaImage::from_pixel(300, 200, Rgba([250, 250, 249, 255]));
        let q = measure(&flat, Area::Image);
        assert_eq!(q.edge_count, 0);
        assert_eq!(q.edge_spread, None);
        assert_eq!(q.blurred_share, None);
        assert_eq!(q.effective_long_side, None);
        assert_eq!(q.jpeg_blocking, None);
        assert!(q.warnings().is_empty());
        let r = q.report(None);
        assert_eq!(r.measured_on, "image");
        assert_eq!(r.output_scale, None);
    }

    /// 矩形の外のエッジは数えない。
    #[test]
    fn a_rect_limits_the_edges_to_the_subject() {
        let img = scene(800, 600, 12, 0);
        let whole = measure(&img, Area::Image);
        let part = measure(&img, Area::Rect([0, 0, 399, 599]));
        assert_eq!(part.source, Source::Subject);
        assert!(part.edge_count > 0);
        assert!(part.edge_count < whole.edge_count);
    }

    /// マスクの前景（と、輪郭のエッジが入るぶんの縁）だけを数える。
    #[test]
    fn a_mask_limits_the_edges_to_the_foreground() {
        let img = scene(800, 600, 12, 0);
        let values: Vec<bool> = (0..600u32)
            .flat_map(|y| (0..800u32).map(move |x| x < 400 && y < 600))
            .collect();
        let mask = Mask::from_bools(800, 600, &values);
        let q = measure(&img, Area::Mask(&mask));
        assert_eq!(q.source, Source::Mask);
        let whole = measure(&img, Area::Image);
        assert!(q.edge_count > 0 && q.edge_count < whole.edge_count);
    }

    #[test]
    fn the_measurement_is_deterministic() {
        let img = blurred(&scene(900, 700, 10, 20), 1.0);
        let a = measure(&img, Area::Image);
        for _ in 0..3 {
            assert_eq!(measure(&img, Area::Image), a);
        }
    }

    #[test]
    fn an_empty_image_is_not_measured() {
        let q = measure(&RgbaImage::new(0, 0), Area::Image);
        assert_eq!(q.edge_count, 0);
        assert!(q.warnings().is_empty());
    }
}
