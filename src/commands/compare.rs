//! `kiri compare` — 切り抜きの結果を正解アルファと突き合わせる。
//!
//! **欠け**（正解では商品なのに出力に無い）と**漏れ**（正解では背景なのに出力に
//! ある）を、アルファを重みに全画素で数える。`--region` を渡すと、範囲ごとの
//! 誤差の太さ（入力画像の px）も返す。`-o` を渡すと、市松模様の上に出力を薄く
//! 敷き、欠けを赤・漏れを青で重ねた PNG を書く。
//!
//! 正解は入力画像と同じ寸法のアルファ（255 = 商品）で、`outputs[].source_rect`
//! の範囲を `content_rect` へ拡縮して出力の上に置く。その外は背景とみなす。
//! 出力の写像は cutout の結果がそのまま持っているので、呼ぶ側は 2 つの矩形を
//! 書き写すだけでよい。
//!
//! **太さは升の平均の最大である。** 誤差の画像を出力画像で升（入力画像で
//! およそ `CELL` px 角）ごとに平均し、範囲に掛かる升のうち最大の
//! 「平均 × 升の一辺」を入力画像の px で返す。輪郭がまっすぐ升を横切って
//! いれば、それがずれの幅になる。面積の割合と違って範囲の広さで薄まらず、
//! 升の一辺で頭打ちになる。

use std::time::Instant;

use image::RgbaImage;
use rayon::prelude::*;

use crate::cli::CompareArgs;
use crate::commands::crop::{CHECKER_DARK, CHECKER_LIGHT, CHECKER_SIZE};
use crate::commands::output;
use crate::error::{Error, ErrorCode, Result};
use crate::image_io::load;
use crate::image_io::{IccPolicy, OutputFormat, SaveOptions, save};
use crate::report::{CompareReport, RegionError, SCHEMA_VERSION};

/// 誤差の太さを測る升の一辺（入力画像の px のめやす。出力画像の画素で 2 の冪に丸める）
pub const CELL: f64 = 32.0;
/// 合成画像で出力を敷く濃さ
const FADE: f64 = 0.45;
/// 欠けと漏れを重ねる濃さ（誤差 1 の画素で）
const TINT: f64 = 0.75;
const MISSING_RGB: [u8; 3] = [0xef, 0x44, 0x44];
const LEAK_RGB: [u8; 3] = [0x3b, 0x82, 0xf6];

pub fn run(args: &CompareArgs) -> Result<CompareReport> {
    let started = Instant::now();
    if let Some(path) = args.output.as_deref() {
        output::ensure_path_writable(path, args.force)?;
    }
    let out = load::load(&args.input)?;
    let truth = load::load(&args.truth)?;
    let s = inside(
        args.source_rect,
        (truth.width(), truth.height()),
        "--source-rect",
        "正解アルファ",
    )?;
    let c = inside(
        args.content_rect,
        (out.width(), out.height()),
        "--content-rect",
        "画像",
    )?;
    let regions: Vec<[u32; 4]> = args.region.clone();

    let m = measure(
        &out.image,
        &truth.image,
        s,
        c,
        &regions,
        args.output.is_some(),
    );

    if let (Some(path), Some(composite)) = (args.output.as_deref(), m.composite.as_ref()) {
        save(
            path,
            composite,
            &SaveOptions {
                format: OutputFormat::Png,
                icc: IccPolicy::Embed,
                ..Default::default()
            },
        )?;
    }

    Ok(CompareReport {
        schema_version: SCHEMA_VERSION,
        input: args.input.display().to_string(),
        truth: args.truth.display().to_string(),
        source_rect: s,
        content_rect: c,
        missing: m.missing,
        leak: m.leak,
        truth_area: m.truth_area,
        cell_px: m.cell_px,
        regions: m.regions,
        output: args.output.as_ref().map(|p| p.display().to_string()),
        elapsed_ms: started.elapsed().as_millis(),
        warnings: Vec::new(),
    })
}

fn inside(r: [u32; 4], (w, h): (u32, u32), flag: &str, what: &str) -> Result<[u32; 4]> {
    if r[2] >= w || r[3] >= h {
        return Err(Error::new(
            ErrorCode::InvalidBbox,
            format!(
                "{flag} {},{},{},{} が{what}（{w}x{h}）からはみ出しています",
                r[0], r[1], r[2], r[3]
            ),
        )
        .with_hint(
            "cutout の結果の outputs[].source_rect / content_rect をそのまま渡してください",
        ));
    }
    Ok(r)
}

pub struct Measured {
    pub missing: f64,
    pub leak: f64,
    pub truth_area: f64,
    pub cell_px: f64,
    pub regions: Vec<Option<RegionError>>,
    pub composite: Option<RgbaImage>,
}

/// 小数第 5 位で丸める
fn r5(v: f64) -> f64 {
    (v * 1e5).round() / 1e5
}

/// 測る。`draw` なら合成画像も作る
pub fn measure(
    out: &RgbaImage,
    truth: &RgbaImage,
    s: [u32; 4],
    c: [u32; 4],
    regions: &[[u32; 4]],
    draw: bool,
) -> Measured {
    let (w, h) = (out.width(), out.height());
    // 入力画像の 1px が出力画像の何 px か
    let a = f64::from(c[2] - c[0] + 1) / f64::from(s[2] - s[0] + 1);
    let d = f64::from(c[3] - c[1] + 1) / f64::from(s[3] - s[1] + 1);
    let steps = (CELL * a).log2().round().clamp(1.0, 6.0) as u32;
    let cell = 1u32 << steps;
    let cw = w.div_ceil(cell) as usize;
    let ch = h.div_ceil(cell) as usize;
    let mut cells = vec![[0f64; 3]; cw * ch];

    let mut composite = draw.then(|| RgbaImage::new(w, h));
    let sample = |x: u32, y: u32| -> f64 {
        if x < c[0] || x > c[2] || y < c[1] || y > c[3] {
            return 0.0;
        }
        // 出力の画素の中心を正解の座標へ戻し、双線形で読む（端は範囲の内側へ寄せる）
        let fx = (f64::from(s[0]) + (f64::from(x) + 0.5 - f64::from(c[0])) / a - 0.5)
            .clamp(f64::from(s[0]), f64::from(s[2]));
        let fy = (f64::from(s[1]) + (f64::from(y) + 0.5 - f64::from(c[1])) / d - 0.5)
            .clamp(f64::from(s[1]), f64::from(s[3]));
        let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
        let (x1, y1) = ((x0 + 1).min(s[2]), (y0 + 1).min(s[3]));
        let (tx, ty) = (fx - f64::from(x0), fy - f64::from(y0));
        let v = |x: u32, y: u32| f64::from(truth.get_pixel(x, y).0[0]) / 255.0;
        let top = v(x0, y0) * (1.0 - tx) + v(x1, y0) * tx;
        let bottom = v(x0, y1) * (1.0 - tx) + v(x1, y1) * tx;
        top * (1.0 - ty) + bottom * ty
    };

    // 升の一段（cell 行）ずつ並列に数える。升と合成画像の行は段ごとに別の領域なので、
    // 書き込みは重ならない
    let band_bytes = cell as usize * w as usize * 4;
    let mut rows: Vec<Option<&mut [u8]>> = match composite.as_mut() {
        Some(img) => img.as_mut().chunks_mut(band_bytes).map(Some).collect(),
        None => (0..ch).map(|_| None).collect(),
    };
    let sums: Vec<[f64; 3]> = cells
        .par_chunks_mut(cw)
        .zip(rows.par_iter_mut())
        .enumerate()
        .map(|(band, (cells, pixels))| {
            let mut sum = [0f64; 3];
            let y_start = band as u32 * cell;
            let y_end = (y_start + cell).min(h);
            for y in y_start..y_end {
                for x in 0..w {
                    let p = out.get_pixel(x, y).0;
                    let tv = sample(x, y);
                    let av = f64::from(p[3]) / 255.0;
                    let mi = tv * (1.0 - av);
                    let le = (1.0 - tv) * av;
                    sum[0] += mi;
                    sum[1] += le;
                    sum[2] += tv;
                    let k = (x / cell) as usize;
                    cells[k][0] += mi;
                    cells[k][1] += le;
                    cells[k][2] += 1.0;
                    if let Some(px) = pixels.as_deref_mut() {
                        let dark = ((x / CHECKER_SIZE) + (y / CHECKER_SIZE)) % 2 == 1;
                        let bg = if dark { CHECKER_DARK } else { CHECKER_LIGHT };
                        let mut rgb = [0f64; 3];
                        let fa = av * FADE;
                        for i in 0..3 {
                            rgb[i] = f64::from(p[i]) * fa + f64::from(bg[i]) * (1.0 - fa);
                        }
                        for (tint, weight) in [(MISSING_RGB, mi * TINT), (LEAK_RGB, le * TINT)] {
                            for i in 0..3 {
                                rgb[i] = f64::from(tint[i]) * weight + rgb[i] * (1.0 - weight);
                            }
                        }
                        let o = ((y - y_start) as usize * w as usize + x as usize) * 4;
                        px[o..o + 4].copy_from_slice(&[
                            rgb[0].round() as u8,
                            rgb[1].round() as u8,
                            rgb[2].round() as u8,
                            255,
                        ]);
                    }
                }
            }
            sum
        })
        .collect();
    drop(rows);
    let (m, l, t) = sums.iter().fold((0f64, 0f64, 0f64), |(m, l, t), s| {
        (m + s[0], l + s[1], t + s[2])
    });
    let n = f64::from(w) * f64::from(h);
    let (m, l, t) = (m / n, l / n, t / n);

    let found = regions
        .iter()
        .map(|r| {
            let x0 = (r[0] / cell) as usize;
            let y0 = (r[1] / cell) as usize;
            let x1 = (r[2].min(w.saturating_sub(1)) / cell) as usize + 1;
            let y1 = (r[3].min(h.saturating_sub(1)) / cell) as usize + 1;
            if r[0] >= w || r[1] >= h || x1 <= x0 || y1 <= y0 {
                return None;
            }
            let (mut pm, mut pl) = (0f64, 0f64);
            for cy in y0..y1.min(ch) {
                for cx in x0..x1.min(cw) {
                    let [sm, sl, cnt] = cells[cy * cw + cx];
                    if cnt > 0.0 {
                        pm = pm.max(sm / cnt);
                        pl = pl.max(sl / cnt);
                    }
                }
            }
            let px = |v: f64| (v * f64::from(cell) / a * 10.0).round() / 10.0;
            Some(RegionError {
                missing_px: px(pm),
                leak_px: px(pl),
            })
        })
        .collect();

    Measured {
        missing: if t > 0.0 { r5(m / t) } else { 0.0 },
        leak: if t > 0.0 { r5(l / t) } else { 0.0 },
        truth_area: r5(t),
        cell_px: r5(f64::from(cell) / a),
        regions: found,
        composite,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| image::Rgba(f(x, y)))
    }

    /// 出力と正解が同じなら誤差は 0
    #[test]
    fn a_perfect_cutout_has_no_error() {
        let out = solid(64, 64, |x, _| [9, 9, 9, if x < 32 { 255 } else { 0 }]);
        let truth = solid(64, 64, |x, _| {
            let v = if x < 32 { 255 } else { 0 };
            [v, v, v, 255]
        });
        let m = measure(
            &out,
            &truth,
            [0, 0, 63, 63],
            [0, 0, 63, 63],
            &[[0, 0, 63, 63]],
            false,
        );
        assert_eq!(m.missing, 0.0);
        assert_eq!(m.leak, 0.0);
        assert_eq!(m.truth_area, 0.5);
        let r = m.regions[0].as_ref().unwrap();
        assert_eq!((r.missing_px, r.leak_px), (0.0, 0.0));
    }

    /// 輪郭が 8px 外へずれた漏れは、範囲の太さとして約 8px に出る
    #[test]
    fn a_shifted_edge_reads_as_its_width() {
        let out = solid(128, 128, |x, _| [9, 9, 9, if x < 72 { 255 } else { 0 }]);
        let truth = solid(128, 128, |x, _| {
            let v = if x < 64 { 255 } else { 0 };
            [v, v, v, 255]
        });
        let m = measure(
            &out,
            &truth,
            [0, 0, 127, 127],
            [0, 0, 127, 127],
            &[[60, 0, 80, 127]],
            true,
        );
        let r = m.regions[0].as_ref().unwrap();
        assert_eq!(r.missing_px, 0.0);
        assert!((r.leak_px - 8.0).abs() < 0.6, "{}", r.leak_px);
        assert!((m.leak - 0.125).abs() < 1e-3, "{}", m.leak);
        assert_eq!(m.cell_px, 32.0);
        let img = m.composite.unwrap();
        // 漏れた画素は青みを帯びる
        let p = img.get_pixel(68, 4).0;
        assert!(p[2] > p[0], "{p:?}");
    }

    /// 画像の外の範囲は測らない
    #[test]
    fn a_region_outside_the_image_is_null() {
        let out = solid(16, 16, |_, _| [0, 0, 0, 255]);
        let truth = solid(16, 16, |_, _| [255, 255, 255, 255]);
        let m = measure(
            &out,
            &truth,
            [0, 0, 15, 15],
            [0, 0, 15, 15],
            &[[20, 20, 30, 30]],
            false,
        );
        assert!(m.regions[0].is_none());
    }
}
