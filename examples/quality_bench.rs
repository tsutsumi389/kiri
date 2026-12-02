//! 画質ゲート（`kiri::quality`）の掃引表を作る。
//!
//! 正解つき実写ベンチ（`out/bench` の `<name>.png` と `<name>.alpha.png`）から、
//! 鮮明な版と劣化版を**決定的に**作り、各指標が両者を分けるかを並べる。
//! 素材は大きいのでリポジトリには入れない。docs/phases/19-phase-38.md の表は
//! これの出力である。
//!
//! ```text
//! cargo run --release --example quality_bench -- /path/to/out/bench
//! cargo run --release --example quality_bench -- /path/to/out/bench --write /tmp/variants
//! ```
//!
//! `--write <dir>` を付けると、表の代わりに劣化版をファイルへ書く（CLI で
//! `info` / `cutout` / `lint` に通して警告を確かめるため）。JPEG の版は JPEG で、
//! それ以外は PNG で書く。
//!
//! 劣化版はどれも、原寸を長辺 2000px へ Lanczos3 で縮めた版から作る
//! （ぼかしの σ は長辺 1000px 換算で書き、2000px の上では 2 倍を掛ける）。
//! 商品の面は正解のアルファ（`Area::Mask`、`cutout` が最終マスクで測るのと同じ形）。

use std::path::Path;
use std::time::Instant;

use image::imageops::{self, FilterType};
use image::{GrayImage, RgbaImage};
use kiri::cutout::Mask;
use kiri::quality::{Area, Quality, measure};

fn resize_long(img: &RgbaImage, long: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let s = f64::from(long) / f64::from(w.max(h));
    let nw = (f64::from(w) * s).round() as u32;
    let nh = (f64::from(h) * s).round() as u32;
    imageops::resize(img, nw, nh, FilterType::Lanczos3)
}

fn jpeg(img: &RgbaImage, q: u8) -> RgbaImage {
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    let mut buf = Vec::new();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, q);
    rgb.write_with_encoder(enc).unwrap();
    image::load_from_memory(&buf).unwrap().to_rgba8()
}

fn mask_for(alpha: &GrayImage, w: u32, h: u32) -> Mask {
    let a = if alpha.dimensions() == (w, h) {
        alpha.clone()
    } else {
        imageops::resize(alpha, w, h, FilterType::Triangle)
    };
    let values: Vec<bool> = a.pixels().map(|p| p[0] >= 128).collect();
    Mask::from_bools(w, h, &values)
}

fn fmt(v: Option<f64>, digits: usize) -> String {
    v.map_or("-".to_string(), |v| format!("{v:.digits$}"))
}

fn row(name: &str, img: &RgbaImage, alpha: &GrayImage) -> Quality {
    let (w, h) = img.dimensions();
    let mask = mask_for(alpha, w, h);
    let started = Instant::now();
    let q = measure(img, Area::Mask(&mask));
    let ms = started.elapsed().as_secs_f64() * 1e3;
    let mut warn = Vec::new();
    if q.is_blurry() {
        warn.push("BLURRY");
    }
    if q.is_low_resolution() {
        warn.push("LOW_RES");
    }
    if q.is_blocky() {
        warn.push("BLOCKING");
    }
    let regions = if q.is_blurry() {
        q.blur_regions()
            .iter()
            .map(|r| {
                let (x1, _, x2, _) = r.region.bbox;
                format!(
                    "x{:.2}-{:.2}:{:.1}",
                    f64::from(x1) / f64::from(w),
                    f64::from(x2 + 1) / f64::from(w),
                    r.edge_spread
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        String::new()
    };
    println!(
        "| {name} | {w}x{h} | {} | {} | {} | {} | {} | {} / {} | {} | {} | {} | {ms:.0} | {regions}",
        q.edge_count,
        fmt(q.edge_spread, 2),
        fmt(q.edge_spread_px, 1),
        fmt(q.blurred_share, 2),
        q.effective_long_side.map_or("-".into(), |v| v.to_string()),
        fmt(q.effective_ratio, 2),
        fmt(q.high_band_db, 1),
        fmt(q.jpeg_blocking, 2),
        fmt(q.jpeg_blocking_step, 2),
        if warn.is_empty() {
            "-".to_string()
        } else {
            warn.join(" ")
        },
    );
    if std::env::var_os("SPEC").is_some() {
        if let Some(db) = &q.spectrum_db {
            let v: Vec<String> = db
                .iter()
                .skip(8)
                .step_by(2)
                .map(|v| format!("{v:.0}"))
                .collect();
            println!("    spec {}", v.join(" "));
        }
    }
    q
}

fn write_variants(dir: &str, out: &str) {
    std::fs::create_dir_all(out).unwrap();
    for name in ["keyboard", "remote"] {
        let img = image::open(Path::new(dir).join(format!("{name}.png")))
            .unwrap()
            .to_rgba8();
        let d2000 = resize_long(&img, 2000);
        let (dw, dh) = d2000.dimensions();
        let png = |v: &RgbaImage, tag: &str| {
            let rgb = image::DynamicImage::ImageRgba8(v.clone()).to_rgb8();
            rgb.save(Path::new(out).join(format!("{name}_{tag}.png")))
                .unwrap();
        };
        png(&d2000, "d2000");
        // 商品は鮮明なまま、背景だけをぼかした原寸（レビュー M1）
        let alpha = image::open(Path::new(dir).join(format!("{name}.alpha.png")))
            .unwrap()
            .to_luma8();
        let scale = img.width().max(img.height()) as f32 / 1000.0;
        png(&background_blurred(&img, &alpha, 4.0 * scale), "bgblur4");
        // 原寸の中央の切り出し（拡大縮小なし、レビュー H1）
        for n in [2400u32, 1800, 1200] {
            png(&crop_center(&img, n), &format!("crop{n}"));
        }
        png(&resize_long(&img, 1000), "d1000");
        png(&imageops::blur(&d2000, 2.0), "blur1");
        png(&imageops::blur(&d2000, 4.0), "blur2");
        let blurred = imageops::blur(&d2000, 8.0);
        let mut half = d2000.clone();
        for y in 0..dh {
            for x in 0..dw / 2 {
                half.put_pixel(x, y, *blurred.get_pixel(x, y));
            }
        }
        png(&half, "halfblur4");
        for k in [2u32, 3] {
            let small = imageops::resize(&d2000, dw / k, dh / k, FilterType::Lanczos3);
            png(
                &imageops::resize(&small, dw, dh, FilterType::Lanczos3),
                &format!("up{k}x"),
            );
        }
        for q in [30u8, 50, 75] {
            let rgb = image::DynamicImage::ImageRgba8(d2000.clone()).to_rgb8();
            let file =
                std::fs::File::create(Path::new(out).join(format!("{name}_q{q}.jpg"))).unwrap();
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(file, q);
            rgb.write_with_encoder(enc).unwrap();
        }
    }
}

/// 中央を `n` 四方で切り出す（拡大縮小なし）。
fn crop_center<P: image::Pixel + 'static>(
    img: &image::ImageBuffer<P, Vec<P::Subpixel>>,
    n: u32,
) -> image::ImageBuffer<P, Vec<P::Subpixel>> {
    let (w, h) = img.dimensions();
    let n = n.min(w).min(h);
    imageops::crop_imm(img, (w - n) / 2, (h - n) / 2, n, n).to_image()
}

/// 商品（正解アルファ）はそのまま、背景だけを `sigma` px でぼかして合成する。
fn background_blurred(img: &RgbaImage, alpha: &GrayImage, sigma: f32) -> RgbaImage {
    let soft = imageops::blur(img, sigma);
    let mut out = soft.clone();
    for (x, y, p) in out.enumerate_pixels_mut() {
        let a = u32::from(alpha.get_pixel(x, y)[0]);
        let s = img.get_pixel(x, y);
        for c in 0..3 {
            p[c] = ((u32::from(s[c]) * a + u32::from(p[c]) * (255 - a) + 127) / 255) as u8;
        }
    }
    out
}

/// 切り出し・背景だけのボケ・切り出しの劣化版の表（レビュー H1 / M1）。
fn extra(dir: &str) {
    println!(
        "| 版 | 寸法 | エッジ | edge_spread | edge_spread_px | blurred_share | effective_long_side | effective_ratio / high_band_db | jpeg_blocking | step | 警告 | ms | 区間（x 範囲:幅@1000） |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for name in ["keyboard", "remote"] {
        let img = image::open(Path::new(dir).join(format!("{name}.png")))
            .unwrap()
            .to_rgba8();
        let alpha = image::open(Path::new(dir).join(format!("{name}.alpha.png")))
            .unwrap()
            .to_luma8();
        for n in [2400u32, 1800, 1200] {
            let c = crop_center(&img, n);
            let a = crop_center(&alpha, n);
            row(&format!("{name} 切り出し {n}"), &c, &a);
            let sigma = n as f32 / 1000.0;
            row(
                &format!("{name} 切り出し {n} σ1"),
                &imageops::blur(&c, sigma),
                &a,
            );
            let small = imageops::resize(&c, n / 2, n / 2, FilterType::Lanczos3);
            let up = imageops::resize(&small, n, n, FilterType::Lanczos3);
            row(&format!("{name} 切り出し {n} 2x 拡大"), &up, &a);
        }
        let scale = img.width().max(img.height()) as f32 / 1000.0;
        for s in [2.0f32, 4.0] {
            row(
                &format!("{name} 背景だけ σ{s}"),
                &background_blurred(&img, &alpha, s * scale),
                &alpha,
            );
        }
    }
}

fn main() {
    let dir = std::env::args().nth(1).expect("ベンチのディレクトリを渡す");
    if std::env::args().nth(2).as_deref() == Some("--extra") {
        extra(&dir);
        return;
    }
    if dir == "--time" {
        // 同じ画像を 5 回測る（KIRI_STAGE_MS=1 で段ごとの時間が出る）
        let path = std::env::args().nth(2).expect("画像を渡す");
        let img = kiri::image_io::load::load(Path::new(&path)).unwrap().image;
        for _ in 0..5 {
            let t = Instant::now();
            let _ = measure(&img, Area::Image);
            eprintln!("measure {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        }
        return;
    }
    if std::env::args().nth(2).as_deref() == Some("--write") {
        let out = std::env::args().nth(3).expect("書き出し先を渡す");
        write_variants(&dir, &out);
        return;
    }
    println!(
        "| 版 | 寸法 | エッジ | edge_spread | edge_spread_px | blurred_share | effective_long_side | effective_ratio / high_band_db | jpeg_blocking | step | 警告 | ms | 区間（x 範囲:幅@1000） |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for name in ["keyboard", "remote"] {
        let img = image::open(Path::new(&dir).join(format!("{name}.png")))
            .unwrap()
            .to_rgba8();
        let alpha = image::open(Path::new(&dir).join(format!("{name}.alpha.png")))
            .unwrap()
            .to_luma8();
        let (w, h) = img.dimensions();
        let scale = f64::from(w.max(h)) / 1000.0;
        row(&format!("{name} 原寸"), &img, &alpha);
        row(
            &format!("{name} 原寸 σ2"),
            &imageops::blur(&img, (2.0 * scale) as f32),
            &alpha,
        );
        for q in [75u8, 50] {
            row(&format!("{name} 原寸 JPEG{q}"), &jpeg(&img, q), &alpha);
        }
        let d2000 = resize_long(&img, 2000);
        let (dw, dh) = d2000.dimensions();
        row(&format!("{name} 縮小 2000"), &d2000, &alpha);
        row(
            &format!("{name} 縮小 1000"),
            &resize_long(&img, 1000),
            &alpha,
        );
        row(&format!("{name} 縮小 700"), &resize_long(&img, 700), &alpha);
        for s in [0.5f32, 1.0, 2.0, 4.0] {
            row(
                &format!("{name} σ{s}"),
                &imageops::blur(&d2000, s * 2.0),
                &alpha,
            );
        }
        let blurred = imageops::blur(&d2000, 8.0);
        let mut half = d2000.clone();
        for y in 0..dh {
            for x in 0..dw / 2 {
                half.put_pixel(x, y, *blurred.get_pixel(x, y));
            }
        }
        row(&format!("{name} 左半分 σ4"), &half, &alpha);
        for k in [2u32, 3] {
            let small = imageops::resize(&d2000, dw / k, dh / k, FilterType::Lanczos3);
            let up = imageops::resize(&small, dw, dh, FilterType::Lanczos3);
            row(&format!("{name} {k}x 拡大"), &up, &alpha);
            row(&format!("{name} {k}x 拡大 JPEG90"), &jpeg(&up, 90), &alpha);
        }
        for q in [30u8, 50, 75, 90] {
            row(&format!("{name} JPEG{q}"), &jpeg(&d2000, q), &alpha);
        }
    }
}
