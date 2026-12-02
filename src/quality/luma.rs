//! 測るための輝度面と、原寸を 1 度だけ舐める走査。

use image::RgbaImage;
use rayon::prelude::*;

use super::blocking::{self, Residues};

/// 立ち上がり幅を測る面の長辺の下限(px)。
///
/// 原寸の長辺がこの 2 倍以上あれば、整数倍の箱で平均して縮める（24.5MP の
/// 5712px は 3 倍で 1904px）。立ち上がり幅は長辺 1000px 換算で判定するので、
/// 原寸の画素は要らない——要るのは「1000px 換算で 2px の幅」を見分けられる
/// 細かさで、1500px あれば換算 1px が 1.5 画素ある。縮めるのは費用のためで
/// （24.5MP の走査を 2.7MP に）、箱の平均が足すぼけは σ で 0.3 画素ほどである。
pub const WORK_LONG_SIDE: u32 = 1500;

/// 1 つの塊が受け持つ原寸の行の数（の目安。縮める倍率の倍数へ切り上げる）。
const CHUNK_ROWS: usize = 32;

/// JPEG の格子の段差を数える画素の目安。**大きな画像では塊を間引いて数える。**
///
/// 段差は統計なので全行は要らない。全行で数えると 24.5MP で 7ms かかり、
/// `info` の壁時計の予算（+5%）を 1 つで使い切った。画素数がこの目安の何倍かで
/// 間隔を決め（`blocking_every`、上限 8）、その間隔おきの塊でだけ数える——
/// 24.5MP は 6 つに 1 つ、12MP は 3 つに 1 つで、400 万画素までは全部を数える。
/// 塊は 32 行なので、格子の 8 通りの余りはどの塊にも揃う。**小さい画像を
/// 間引かないのは、間引くと標本が先頭の数十行（背景だけ）に偏るためである**
const BLOCKING_PIXELS: usize = 4_000_000;

/// 段差を数える塊の間隔（1 なら全部）。
fn blocking_every(w: usize, h: usize) -> usize {
    ((w * h) / BLOCKING_PIXELS).clamp(1, 8)
}

/// 画素の輝度（sRGB の符号値のまま、0〜255）。Rec.601 の重み。
///
/// **線形光に戻さない。** ピントの鋭さも JPEG のブロックも、人が見る符号値の
/// 上での段差として現れる。
#[inline]
pub fn luma_of(p: &[u8]) -> u32 {
    (77 * u32::from(p[0]) + 150 * u32::from(p[1]) + 29 * u32::from(p[2]) + 128) >> 8
}

/// 整数倍で縮めた輝度面。
#[derive(Debug, Clone, PartialEq)]
pub struct WorkLuma {
    pub width: u32,
    pub height: u32,
    /// 原寸の何画素を 1 画素へ畳んだか（縦横とも）
    pub factor: u32,
    pub data: Vec<f32>,
}

impl WorkLuma {
    #[inline]
    pub fn at(&self, x: u32, y: u32) -> f32 {
        self.data[(y as usize) * (self.width as usize) + x as usize]
    }

    pub fn row(&self, y: u32) -> &[f32] {
        let w = self.width as usize;
        &self.data[(y as usize) * w..(y as usize + 1) * w]
    }
}

/// 縮める倍率。長辺が `WORK_LONG_SIDE` を下回らない最大の整数。
pub fn work_factor(width: u32, height: u32) -> u32 {
    (width.max(height) / WORK_LONG_SIDE).max(1)
}

/// 原寸を 1 度だけ舐めて、縮めた輝度面と JPEG の格子の段差を同時に求める。
///
/// **2 つを別々に回すと、24.5MP の輝度を 2 度求めることになる**（1 度に
/// 数 ms かかり、`cutout` の壁時計の予算を食う）。行の塊ごとに輝度を u8 で
/// 求めて両方へ渡し、原寸の輝度面そのものは確保しない。
pub fn scan(image: &RgbaImage) -> (WorkLuma, Residues) {
    let (w, h) = image.dimensions();
    let factor = work_factor(w, h);
    let (ww, wh) = ((w / factor).max(1) as usize, (h / factor).max(1) as usize);
    let (wu, hu, k) = (w as usize, h as usize, factor as usize);
    let raw = image.as_raw();
    let stride = wu * 4;
    // 塊の境を倍率の倍数に揃える。縮めた 1 行が 2 つの塊にまたがらない
    let span = k * (CHUNK_ROWS / k).max(1);
    let starts: Vec<usize> = (0..hu).step_by(span).collect();
    let area = (k as f64) * (k as f64);
    let every = blocking_every(wu, hu);
    let parts: Vec<(Residues, Vec<f32>)> = starts
        .into_par_iter()
        .map(|c0| {
            let c1 = (c0 + span).min(hu);
            // 段差は上下 1〜2 行を読み、縮めた行は塊の末尾から倍率ぶん読む
            // （画像の高さが倍率に満たないときだけ、末尾の行を繰り返す）
            let first = c0.saturating_sub(1);
            let last = (c1 + 2).max(c0 + k).min(hu);
            let mut rows = vec![0u8; (last - first) * wu];
            for (i, y) in (first..last).enumerate() {
                let line = &raw[y * stride..(y + 1) * stride];
                for (o, p) in rows[i * wu..(i + 1) * wu]
                    .iter_mut()
                    .zip(line.chunks_exact(4))
                {
                    *o = luma_of(p) as u8;
                }
            }
            // 段差は間引いた塊でだけ数える（`BLOCKING_PIXELS`）
            let residues = if (c0 / span) % every == 0 {
                blocking::add_rows(&rows, first, wu, hu, c0, c1)
            } else {
                Residues::default()
            };
            let mut work = Vec::new();
            // 倍率は上限を持たない（長辺 600 万 px の細長い画像では 4000 を超え、
            // 箱の和 k × k × 255 が u32 を溢れる）ので u64 で足す
            let mut sums = vec![0u64; ww];
            for wy in c0 / k..(c1.div_ceil(k)).min(wh) {
                sums.fill(0);
                for dy in 0..k {
                    let y = (wy * k + dy).min(hu - 1);
                    let line = &rows[(y - first) * wu..(y - first + 1) * wu];
                    if wu >= ww * k {
                        for (sum, block) in sums.iter_mut().zip(line.chunks_exact(k)) {
                            *sum += block.iter().map(|&v| u64::from(v)).sum::<u64>();
                        }
                    } else {
                        // 幅が倍率に満たない（極端に細長い）ときだけ、末尾の列を繰り返す
                        for (wx, sum) in sums.iter_mut().enumerate() {
                            for dx in 0..k {
                                *sum += u64::from(line[(wx * k + dx).min(wu - 1)]);
                            }
                        }
                    }
                }
                work.extend(sums.iter().map(|&s| (s as f64 / area) as f32));
            }
            (residues, work)
        })
        .collect();
    let mut residues = Residues::default();
    let mut data = Vec::with_capacity(ww * wh);
    for (r, work) in parts {
        residues.add(&r);
        data.extend(work);
    }
    (
        WorkLuma {
            width: ww as u32,
            height: wh as u32,
            factor,
            data,
        },
        residues,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn the_factor_keeps_the_long_side_at_or_above_the_floor() {
        assert_eq!(work_factor(5712, 4284), 3);
        assert_eq!(work_factor(4032, 3024), 2);
        assert_eq!(work_factor(2999, 100), 1);
        assert_eq!(work_factor(10, 10), 1);
    }

    /// 塊の分け方によらず、箱の平均と段差がそのまま出る。
    #[test]
    fn the_scan_averages_boxes_and_counts_every_row_once() {
        let img = RgbaImage::from_fn(3000, 100, |x, y| {
            let v = ((x / 2 + y / 2) % 2 * 100) as u8;
            Rgba([v, v, v, 255])
        });
        let (luma, residues) = scan(&img);
        assert_eq!(luma.factor, 2);
        assert_eq!((luma.width, luma.height), (1500, 50));
        // 2x2 の箱は同じ値の画素だけを含む
        assert_eq!(luma.at(0, 0), 0.0);
        assert_eq!(luma.at(1, 0), 100.0);
        assert_eq!(luma.at(0, 1), 100.0);
        // 400 万画素に満たないので、全部の塊を数える
        assert_eq!(residues, blocking::residues(&img));
    }

    #[test]
    fn only_large_images_skip_rows_for_the_blocks() {
        assert_eq!(blocking_every(2000, 1500), 1);
        assert_eq!(blocking_every(4032, 3024), 3);
        assert_eq!(blocking_every(5712, 4284), 6);
        assert_eq!(blocking_every(20000, 20000), 8);
    }

    /// 長辺が 600 万 px を超える細長い画像では倍率が 4000 を超え、箱の和
    /// k × k × 255 が u32 を溢れた（レビュー M2）。溢れずに平均が出る。
    #[test]
    fn an_extremely_thin_image_does_not_overflow_the_box_sums() {
        let img = RgbaImage::from_pixel(1, 6_200_000, Rgba([200, 200, 200, 255]));
        let (luma, _) = scan(&img);
        assert!(luma.factor > 4105, "{}", luma.factor);
        assert_eq!(luma.width, 1);
        assert!(
            luma.data.iter().all(|&v| (v - 200.0).abs() < 1e-3),
            "{:?}",
            &luma.data[..3]
        );
    }

    #[test]
    fn a_tiny_or_thin_image_still_scans() {
        let img = RgbaImage::from_pixel(4000, 2, Rgba([10, 20, 30, 255]));
        let (luma, _) = scan(&img);
        assert_eq!((luma.width, luma.height), (2000, 1));
        let img = RgbaImage::from_pixel(1, 1, Rgba([10, 20, 30, 255]));
        let (luma, residues) = scan(&img);
        assert_eq!((luma.width, luma.height), (1, 1));
        assert_eq!(residues.ratio(), None);
    }
}
