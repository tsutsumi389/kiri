//! エッジの立ち上がり幅（10–90%）。

use rayon::prelude::*;

use super::luma::WorkLuma;

/// 測るエッジの 1 本。座標は測った面（`WorkLuma`）の画素。
///
/// **12 バイトに詰める。** `cutout` は切り抜きの前に画像全体のエッジを拾って
/// 切り抜きの間ずっと抱える（`quality::Survey`）ので、1 本の大きさがそのまま
/// ピーク RSS に乗る。測った面の一辺は 3000px を超えない（`WORK_LONG_SIDE` の
/// 2 倍未満）ので、座標は u16 に収まる。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EdgeSample {
    pub x: u16,
    pub y: u16,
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

/// 並列の 1 つの受け持ちが走査する行（列）の数。
const LINES_PER_TASK: usize = 32;

/// 1 本の走査線の上でエッジを拾う。`across` は直交する向きの微分（無ければ 0）。
///
/// エッジの中心として拾うのは `span`（両端を含む）の中の位置だけである。
/// 段差を追う歩みは線の全体を使う。
fn scan_line(
    line: &[f32],
    span: (usize, usize),
    across: &dyn Fn(usize) -> f32,
    inside: &dyn Fn(usize) -> bool,
    out: &mut dyn FnMut(usize, f32, f32),
) {
    let n = line.len();
    if n < 5 {
        return;
    }
    let d = |i: usize| line[i + 1] - line[i - 1];
    let mut x = span.0.max(2);
    let end = (span.1 + 1).min(n - 2);
    while x < end {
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
        out(x, (w * cos).max(0.0), c);
        x = j.max(x + 1);
    }
}

/// 面全体からエッジを拾う。`inside(x, y)` が偽の画素は数えない。
///
/// 並びは決まっている（行を上から、次に列を左から。線の中は拾った順）。
///
/// **2 度走査して、ちょうどの大きさの 1 本へ書く。** 1 度目は数えるだけ、
/// 2 度目は受け持ちごとに切り分けた範囲へ書く。行ごとに Vec を作って繋ぐと、
/// 伸びる途中の小さな確保が malloc に居座り、`cutout` のピーク RSS が 7MB
/// 上がった。2 度目のぶん、24.5MP の画像全体で 2ms ほど遅くなる。
///
/// `window` は拾う中心の範囲（測った面の `[x0, y0, x1, y1]`、両端を含む）。
/// 外の行・列は走査しない。None なら面の全体。
pub fn edge_samples(
    luma: &WorkLuma,
    window: Option<[u32; 4]>,
    inside: &(dyn Fn(u32, u32) -> bool + Sync),
) -> Vec<EdgeSample> {
    let (w, h) = (luma.width, luma.height);
    if w < 5 || h < 5 {
        return Vec::new();
    }
    let [x0, y0, x1, y1] = window.unwrap_or([0, 0, w - 1, h - 1]);
    let (x1, y1) = (x1.min(w - 1), y1.min(h - 1));
    // 行・列は面の全体と同じ格子（SCAN_STEP おき）から、窓に入るものだけを採る
    let rows: Vec<u32> = (SCAN_STEP / 2..h - 1)
        .step_by(SCAN_STEP as usize)
        .filter(|&y| y >= y0 && y <= y1)
        .collect();
    let cols: Vec<u32> = (SCAN_STEP / 2..w - 1)
        .step_by(SCAN_STEP as usize)
        .filter(|&x| x >= x0 && x <= x1)
        .collect();
    // 受け持ち: (行か, 線の並び)
    let tasks: Vec<(bool, &[u32])> = rows
        .chunks(LINES_PER_TASK)
        .map(|t| (true, t))
        .chain(cols.chunks(LINES_PER_TASK).map(|t| (false, t)))
        .collect();
    // 1 本の受け持ちを走査し、拾うたびに `emit` を呼ぶ
    let run = |(is_row, lines): (bool, &[u32]), emit: &mut dyn FnMut(EdgeSample)| {
        // 列は 1 本ずつ縦に読み出す。器は受け持ちで 1 本を使い回す（列ごとに
        // 確保すると、小さな確保が malloc に居座る）
        let mut column = Vec::new();
        for &at in lines {
            if is_row {
                let y = at;
                let across = |x: usize| luma.at(x as u32, y + 1) - luma.at(x as u32, y - 1);
                let inside_at = |x: usize| inside(x as u32, y);
                let span = (x0 as usize, x1 as usize);
                scan_line(
                    luma.row(y),
                    span,
                    &across,
                    &inside_at,
                    &mut |x, width, contrast| {
                        emit(EdgeSample {
                            x: x as u16,
                            y: y as u16,
                            width,
                            contrast,
                        });
                    },
                );
            } else {
                let x = at;
                column.clear();
                column.extend((0..h).map(|y| luma.at(x, y)));
                let across = |y: usize| luma.at(x + 1, y as u32) - luma.at(x - 1, y as u32);
                let inside_at = |y: usize| inside(x, y as u32);
                let span = (y0 as usize, y1 as usize);
                scan_line(
                    &column,
                    span,
                    &across,
                    &inside_at,
                    &mut |y, width, contrast| {
                        emit(EdgeSample {
                            x: x as u16,
                            y: y as u16,
                            width,
                            contrast,
                        });
                    },
                );
            }
        }
    };
    let counts: Vec<usize> = tasks
        .par_iter()
        .map(|&task| {
            let mut n = 0;
            run(task, &mut |_| n += 1);
            n
        })
        .collect();
    let mut out = vec![EdgeSample::default(); counts.iter().sum()];
    // 受け持ちごとの書き先を切り分ける（重ならない）
    let mut slices: Vec<&mut [EdgeSample]> = Vec::with_capacity(tasks.len());
    let mut rest = out.as_mut_slice();
    for &n in &counts {
        let (head, tail) = rest.split_at_mut(n);
        slices.push(head);
        rest = tail;
    }
    tasks
        .par_iter()
        .zip(slices.into_par_iter())
        .for_each(|(&task, slot)| {
            let mut i = 0;
            run(task, &mut |s| {
                slot[i] = s;
                i += 1;
            });
            debug_assert_eq!(i, slot.len());
        });
    out
}
