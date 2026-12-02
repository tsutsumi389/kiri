//! エッジの立ち上がり幅（10–90%）。

use rayon::prelude::*;

use super::luma::WorkLuma;

/// 測るエッジの 1 本。座標は測った面（`WorkLuma`）の画素。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeSample {
    pub x: u32,
    pub y: u32,
    /// 10–90% の立ち上がり幅（測った面の px、走査の向きに対する傾きで補正済み）
    pub width: f32,
    /// 段差（輝度 0〜255）
    pub contrast: f32,
}

/// 走査する行・列の間隔（測った面の px）。
pub const SCAN_STEP: u32 = 2;
/// 微分の極大として拾う下限（輝度、2px あたり）。
pub const MIN_SLOPE: f32 = 3.0;
/// エッジと認める段差の下限（輝度）。
pub const MIN_CONTRAST: f32 = 40.0;
/// 片側に追う距離の上限（測った面の px）。届けば勾配であってエッジではない。
pub const MAX_REACH: usize = 40;
/// 走査の向きとエッジの法線のなす角の正接の上限。
pub const MAX_TAN: f32 = 0.5;

/// 1 本の走査線の上でエッジを拾う。`across` は直交する向きの微分（無ければ 0）。
fn scan_line(
    line: &[f32],
    across: &dyn Fn(usize) -> f32,
    inside: &dyn Fn(usize) -> bool,
    out: &mut Vec<(usize, f32, f32)>,
) {
    let n = line.len();
    if n < 5 {
        return;
    }
    let d = |i: usize| line[i + 1] - line[i - 1];
    let mut x = 2;
    while x + 2 < n {
        let dx = d(x);
        let a = dx.abs();
        if a < MIN_SLOPE || a < d(x - 1).abs() || a <= d(x + 1).abs() || !inside(x) {
            x += 1;
            continue;
        }
        let gy = across(x);
        if gy.abs() > MAX_TAN * a {
            x += 1;
            continue;
        }
        let s = dx.signum();
        // 下側へ単調に追う
        let mut i = x;
        while i > 0 && x - i < MAX_REACH && s * (line[i] - line[i - 1]) > 0.0 {
            i -= 1;
        }
        let mut j = x;
        while j + 1 < n && j - x < MAX_REACH && s * (line[j + 1] - line[j]) > 0.0 {
            j += 1;
        }
        let reached = (x - i >= MAX_REACH && i > 0) || (j - x >= MAX_REACH && j + 1 < n);
        let lo = line[i];
        let hi = line[j];
        let c = s * (hi - lo);
        if reached || c < MIN_CONTRAST || i == 0 || j + 1 == n {
            x = j.max(x + 1);
            continue;
        }
        let t10 = 0.1 * c;
        let t90 = 0.9 * c;
        let crossing = |t: f32| -> f32 {
            let mut k = i;
            while k < j && s * (line[k + 1] - lo) < t {
                k += 1;
            }
            // k+1 で初めて t を越えた
            let a0 = s * (line[k] - lo);
            let a1 = s * (line[(k + 1).min(j)] - lo);
            if a1 <= a0 {
                return k as f32;
            }
            k as f32 + ((t - a0) / (a1 - a0)).clamp(0.0, 1.0)
        };
        let w = crossing(t90) - crossing(t10);
        let cos = a / (a * a + gy * gy).sqrt();
        out.push((x, (w * cos).max(0.0), c));
        x = j.max(x + 1);
    }
}

/// 面全体からエッジを拾う。`inside(x, y)` が偽の画素は数えない。
pub fn edge_samples(
    luma: &WorkLuma,
    inside: &(dyn Fn(u32, u32) -> bool + Sync),
) -> Vec<EdgeSample> {
    let (w, h) = (luma.width, luma.height);
    if w < 5 || h < 5 {
        return Vec::new();
    }
    let rows: Vec<u32> = (SCAN_STEP / 2..h - 1).step_by(SCAN_STEP as usize).collect();
    let cols: Vec<u32> = (SCAN_STEP / 2..w - 1).step_by(SCAN_STEP as usize).collect();
    let mut by_rows: Vec<Vec<EdgeSample>> = rows
        .par_iter()
        .map(|&y| {
            let line = luma.row(y);
            let across = |x: usize| {
                if y == 0 || y + 1 >= h {
                    0.0
                } else {
                    luma.at(x as u32, y + 1) - luma.at(x as u32, y - 1)
                }
            };
            let inside_at = |x: usize| inside(x as u32, y);
            let mut found = Vec::new();
            scan_line(line, &across, &inside_at, &mut found);
            found
                .into_iter()
                .map(|(x, width, contrast)| EdgeSample {
                    x: x as u32,
                    y,
                    width,
                    contrast,
                })
                .collect()
        })
        .collect();
    let by_cols: Vec<Vec<EdgeSample>> = cols
        .par_iter()
        .map(|&x| {
            let line: Vec<f32> = (0..h).map(|y| luma.at(x, y)).collect();
            let across = |y: usize| {
                if x == 0 || x + 1 >= w {
                    0.0
                } else {
                    luma.at(x + 1, y as u32) - luma.at(x - 1, y as u32)
                }
            };
            let inside_at = |y: usize| inside(x, y as u32);
            let mut found = Vec::new();
            scan_line(&line, &across, &inside_at, &mut found);
            found
                .into_iter()
                .map(|(y, width, contrast)| EdgeSample {
                    x,
                    y: y as u32,
                    width,
                    contrast,
                })
                .collect()
        })
        .collect();
    by_rows.extend(by_cols);
    by_rows.into_iter().flatten().collect()
}
