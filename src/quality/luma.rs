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
    let area = (k * k) as f32;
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
            let residues = blocking::add_rows(&rows, first, wu, hu, c0, c1);
            let mut work = Vec::new();
            let mut sums = vec![0u32; ww];
            for wy in c0 / k..(c1.div_ceil(k)).min(wh) {
                sums.fill(0);
                for dy in 0..k {
                    let y = (wy * k + dy).min(hu - 1);
                    let line = &rows[(y - first) * wu..(y - first + 1) * wu];
                    if wu >= ww * k {
                        for (sum, block) in sums.iter_mut().zip(line.chunks_exact(k)) {
                            *sum += block.iter().map(|&v| u32::from(v)).sum::<u32>();
                        }
                    } else {
                        // 幅が倍率に満たない（極端に細長い）ときだけ、末尾の列を繰り返す
                        for (wx, sum) in sums.iter_mut().enumerate() {
                            for dx in 0..k {
                                *sum += u32::from(line[(wx * k + dx).min(wu - 1)]);
                            }
                        }
                    }
                }
                work.extend(sums.iter().map(|&s| s as f32 / area));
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
        assert_eq!(residues, blocking::residues(&img));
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
