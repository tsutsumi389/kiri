//! 原寸のタイルで測る 1 次元のパワースペクトル。
//!
//! 64x64 のタイルの行と列それぞれに Hann 窓を掛けて FFT し、パワーを足す。
//! **原寸で測る**——縮めた面では、拡大された中身の打ち切りが縮小のぶんだけ
//! ナイキストへ押し上げられて見えなくなる。

use image::RgbaImage;
use rayon::prelude::*;

use super::luma::luma_of;

/// タイルの一辺(px)。2 のべき。
pub const TILE: usize = 64;
/// 周波数の刻みの数（0〜ナイキスト）。
pub const BINS: usize = TILE / 2 + 1;

/// 基数 2 の FFT（その場で）。
fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f64::consts::PI / len as f64;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (ang * k as f64).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * c - im[b] * s;
                let ti = re[b] * s + im[b] * c;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

fn hann() -> [f64; TILE] {
    let mut w = [0.0; TILE];
    for (i, v) in w.iter_mut().enumerate() {
        *v = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / TILE as f64).cos();
    }
    w
}

/// 左上 `(x0, y0)` のタイルの、行方向と列方向のパワーの和。
fn tile_power(image: &RgbaImage, x0: u32, y0: u32) -> [f64; BINS] {
    let raw = image.as_raw();
    let stride = image.width() as usize * 4;
    let mut tile = [[0f64; TILE]; TILE];
    for (dy, row) in tile.iter_mut().enumerate() {
        let base = (y0 as usize + dy) * stride + x0 as usize * 4;
        for (dx, v) in row.iter_mut().enumerate() {
            *v = f64::from(luma_of(&raw[base + dx * 4..base + dx * 4 + 3]));
        }
    }
    let win = hann();
    let mut power = [0f64; BINS];
    let mut re = [0f64; TILE];
    let mut im = [0f64; TILE];
    // 行方向は各行を、列方向は各列を 1 本の信号として変換する
    let mut lines: Vec<[f64; TILE]> = tile.to_vec();
    lines.extend((0..TILE).map(|a| std::array::from_fn(|b| tile[b][a])));
    for line in &lines {
        let mean = line.iter().sum::<f64>() / TILE as f64;
        for ((r, i), (&v, &w)) in re.iter_mut().zip(im.iter_mut()).zip(line.iter().zip(&win)) {
            *r = (v - mean) * w;
            *i = 0.0;
        }
        {
            fft(&mut re, &mut im);
            for (k, p) in power.iter_mut().enumerate() {
                *p += re[k] * re[k] + im[k] * im[k];
            }
        }
    }
    power
}

/// タイルの左上の座標の並びから、平均のパワースペクトルを求める。
pub fn mean_power(image: &RgbaImage, tiles: &[(u32, u32)]) -> Option<[f64; BINS]> {
    if tiles.is_empty() {
        return None;
    }
    let parts: Vec<[f64; BINS]> = tiles
        .par_iter()
        .map(|&(x, y)| tile_power(image, x, y))
        .collect();
    let mut sum = [0f64; BINS];
    for p in &parts {
        for (s, v) in sum.iter_mut().zip(p) {
            *s += v;
        }
    }
    let n = parts.len() as f64;
    for s in &mut sum {
        *s /= n;
    }
    Some(sum)
}

/// 基準にする低域の刻み（両端を含む）。0 は平均を引いた残りなので使わない。
pub const REFERENCE_BINS: (usize, usize) = (2, 4);

/// 低域から `db` だけ落ちた周波数を、ナイキストに対する比で返す（0〜1）。
///
/// 基準より上の刻みを低い方から見て、初めて基準の `-db` を割ったところを、
/// 前の刻みとのあいだを dB で線形に補って求める。最後まで割らなければ 1.0。
/// 低域が 0（平らなタイルだけ）なら None。
pub fn cutoff_ratio(power: &[f64; BINS], db: f64) -> Option<f64> {
    let (a, b) = REFERENCE_BINS;
    let reference = power[a..=b].iter().sum::<f64>() / (b - a + 1) as f64;
    if reference <= 0.0 {
        return None;
    }
    let level = |k: usize| 10.0 * (power[k].max(f64::MIN_POSITIVE) / reference).log10();
    for k in b + 1..BINS {
        let here = level(k);
        if here < -db {
            let before = level(k - 1);
            let frac = if before > here {
                ((before + db) / (before - here)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return Some(((k - 1) as f64 + frac) / (BINS - 1) as f64);
        }
    }
    Some(1.0)
}

/// 低域の基準で割った各刻みのパワー（dB）。基準が 0 なら空。
pub fn levels_db(power: &[f64; BINS]) -> Vec<f64> {
    let (a, b) = REFERENCE_BINS;
    let reference = power[a..=b].iter().sum::<f64>() / (b - a + 1) as f64;
    if reference <= 0.0 {
        return Vec::new();
    }
    power
        .iter()
        .map(|p| 10.0 * (p.max(f64::MIN_POSITIVE) / reference).log10())
        .collect()
}

/// 高域として平均を取る最初の刻み（ナイキストの 3/4）。
pub const HIGH_BAND_FROM: usize = 3 * (BINS - 1) / 4;

/// `levels_db` の高域（`HIGH_BAND_FROM` からナイキストまで）の平均（dB）。
pub fn high_band_db(levels: &[f64]) -> Option<f64> {
    let band = levels.get(HIGH_BAND_FROM..)?;
    (!band.is_empty()).then(|| band.iter().sum::<f64>() / band.len() as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn the_fft_matches_a_known_tone() {
        let mut re: Vec<f64> = (0..TILE)
            .map(|i| (2.0 * std::f64::consts::PI * 5.0 * i as f64 / TILE as f64).cos())
            .collect();
        let mut im = vec![0.0; TILE];
        fft(&mut re, &mut im);
        let peak = (0..BINS)
            .max_by(|&a, &b| (re[a].hypot(im[a])).total_cmp(&re[b].hypot(im[b])))
            .unwrap();
        assert_eq!(peak, 5);
    }

    #[test]
    fn a_flat_power_never_cuts_off() {
        let p = [1.0; BINS];
        assert_eq!(cutoff_ratio(&p, 25.0), Some(1.0));
    }

    #[test]
    fn a_brick_wall_cuts_off_where_it_falls() {
        let mut p = [1.0; BINS];
        for v in p.iter_mut().skip(16) {
            *v = 1e-6;
        }
        let r = cutoff_ratio(&p, 25.0).unwrap();
        assert!((15.0 / 32.0..=16.0 / 32.0).contains(&r), "{r}");
    }

    #[test]
    fn an_empty_reference_is_not_measurable() {
        assert_eq!(cutoff_ratio(&[0.0; BINS], 25.0), None);
    }

    #[test]
    fn a_tile_of_noise_has_power_up_to_nyquist() {
        // 決定的な擬似乱数（線形合同法）
        let mut state = 12345u32;
        let img = RgbaImage::from_fn(TILE as u32, TILE as u32, |_, _| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let v = (state >> 16) as u8;
            Rgba([v, v, v, 255])
        });
        let p = mean_power(&img, &[(0, 0)]).unwrap();
        assert_eq!(cutoff_ratio(&p, 25.0), Some(1.0));
    }
}
