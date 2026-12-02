//! 画質ゲート（`quality` と `SOURCE_*` / `OUTPUT_UPSCALED`）の統合テスト。
//!
//! 素材はすべてここで決定的に作る（リポジトリに画像を置かない）。見たいのは
//! **両側**である——鮮明な素材では新しい警告が 1 つも出ず、劣化させた素材では
//! 対応する警告が出て、`kiri schema` の remedy が次の一手を言うこと。
//! 実写での較正は docs/phases/19-phase-38.md（`examples/quality_bench.rs`）。

mod common;

use common::{json_stdout, kiri, write_jpeg, write_png, write_srgb_png};
use image::imageops::{self, FilterType};
use image::{Rgba, RgbaImage};
use serde_json::Value;
use std::path::Path;
use tempfile::TempDir;

const NEW_CODES: [&str; 4] = [
    "SOURCE_BLURRY",
    "SOURCE_LOW_EFFECTIVE_RESOLUTION",
    "SOURCE_JPEG_BLOCKING",
    "OUTPUT_UPSCALED",
];

/// 座標から作る決定的な擬似乱数。
fn hash(x: u32, y: u32, salt: u32) -> u32 {
    let mut v = x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B) ^ salt;
    v ^= v >> 15;
    v = v.wrapping_mul(0x2C1B_3C6D);
    v ^= v >> 12;
    v
}

/// 白地（245）の中央に、濃淡の升を敷き詰めた商品を置く。`noise` は商品の画素
/// ごとの揺らぎ（高域）。商品は背景よりはっきり暗いので、色で切れる。
fn scene(w: u32, h: u32, cell: u32, noise: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let inside = x >= w / 4 && x < w * 3 / 4 && y >= h / 5 && y < h * 4 / 5;
        if !inside {
            return Rgba([245, 245, 245, 255]);
        }
        let level = [40u32, 80, 120, 160][(hash(x / cell, y / cell, 1) % 4) as usize];
        let jitter = if noise > 0 {
            hash(x, y, 2) % (2 * noise + 1)
        } else {
            0
        };
        let v = (level + jitter).saturating_sub(noise).min(200) as u8;
        Rgba([v, v, v, 255])
    })
}

fn blurred(img: &RgbaImage, sigma_at_1000: f32) -> RgbaImage {
    let long = img.width().max(img.height()) as f32;
    imageops::blur(img, sigma_at_1000 * long / 1000.0)
}

/// 左半分だけぼかした版（被写界深度の代わり）。
fn half_blurred(img: &RgbaImage, sigma_at_1000: f32) -> RgbaImage {
    let soft = blurred(img, sigma_at_1000);
    let mut out = img.clone();
    for y in 0..img.height() {
        for x in 0..img.width() / 2 {
            out.put_pixel(x, y, *soft.get_pixel(x, y));
        }
    }
    out
}

/// 2 倍に拡大した素材（半分へ縮めて戻す）。
fn upscaled(native: &RgbaImage, factor: u32) -> RgbaImage {
    let (w, h) = native.dimensions();
    let small = imageops::resize(native, w / factor, h / factor, FilterType::Lanczos3);
    imageops::resize(&small, w, h, FilterType::Lanczos3)
}

fn run(args: &[&str]) -> (i32, Value) {
    let out = kiri().args(args).output().unwrap();
    let code = out.status.code().unwrap();
    assert!(
        code == 0 || code == 5,
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    (code, json_stdout(&out))
}

fn info(input: &Path) -> Value {
    run(&["info", input.to_str().unwrap(), "--json"]).1
}

fn cutout(input: &Path, extra: &[&str]) -> (i32, Value) {
    let out = input.with_extension("out.png");
    let mut args = vec![
        "cutout",
        input.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--dry-run",
        "--json",
    ];
    args.extend_from_slice(extra);
    run(&args)
}

fn codes(v: &Value) -> Vec<String> {
    v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["code"].as_str().unwrap().to_string())
        .collect()
}

fn new_codes(v: &Value) -> Vec<String> {
    codes(v)
        .into_iter()
        .filter(|c| NEW_CODES.contains(&c.as_str()))
        .collect()
}

fn warning<'a>(v: &'a Value, code: &str) -> &'a Value {
    v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == code)
        .unwrap_or_else(|| panic!("{code} が出ていない: {}", v["warnings"]))
}

/// 鮮明な素材は `quality` を全部返し、新しい警告を 1 つも出さない。
#[test]
fn a_sharp_source_reports_quality_without_new_warnings() {
    let dir = TempDir::new().unwrap();
    let input = write_png(dir.path(), "sharp.png", &scene(800, 600, 12, 0));

    let v = info(&input);
    assert!(new_codes(&v).is_empty(), "{}", v["warnings"]);
    let q = &v["quality"];
    for key in [
        "measured_on",
        "edge_count",
        "edge_spread",
        "edge_spread_px",
        "blurred_share",
        "effective_long_side",
        "effective_ratio",
        "jpeg_blocking",
        "jpeg_blocking_step",
    ] {
        assert!(q.get(key).is_some(), "info の quality に {key} が無い: {q}");
    }
    assert!(q["edge_spread"].as_f64().unwrap() < 1.5, "{q}");
    assert!(
        q.get("output_scale").is_none(),
        "info はキャンバスを持たない: {q}"
    );

    let (_, v) = cutout(&input, &[]);
    assert!(new_codes(&v).is_empty(), "{}", v["warnings"]);
    assert_eq!(v["quality"]["measured_on"], "mask");
    assert!(
        v["quality"].get("output_scale").is_none(),
        "{}",
        v["quality"]
    );

    // キャンバスへ置いた実行だけが output_scale を持つ
    let (_, v) = cutout(&input, &["--canvas", "800x800"]);
    assert!(
        v["quality"]["output_scale"].as_f64().is_some(),
        "{}",
        v["quality"]
    );
    assert!(new_codes(&v).is_empty(), "{}", v["warnings"]);
}

/// **縮めただけの鮮明な素材をぼけと呼ばない。**
#[test]
fn a_downscaled_sharp_source_is_not_called_blurry() {
    let dir = TempDir::new().unwrap();
    let big = scene(3200, 2400, 48, 0);
    for long in [1000u32, 600] {
        let small = imageops::resize(&big, long, long * 3 / 4, FilterType::Lanczos3);
        let input = write_png(dir.path(), &format!("small{long}.png"), &small);
        let v = info(&input);
        assert!(new_codes(&v).is_empty(), "{long}: {}", v["warnings"]);
    }
}

/// ぼけた素材には `SOURCE_BLURRY` が出て、場所と幅と次の一手を言う。
#[test]
fn a_blurred_source_is_named_with_regions_and_widths() {
    let dir = TempDir::new().unwrap();
    let input = write_png(
        dir.path(),
        "blurred.png",
        &blurred(&scene(800, 600, 12, 0), 2.0),
    );

    for v in [info(&input), cutout(&input, &[]).1] {
        // ボケは実効解像度の警告にしない（同じ原因を 2 つの code で言わない）
        assert_eq!(new_codes(&v), ["SOURCE_BLURRY"], "{}", v["warnings"]);
        let w = warning(&v, "SOURCE_BLURRY");
        assert!(w["data"]["blurred_share"].as_f64().unwrap() > 0.25, "{w}");
        assert!(w["data"]["edge_spread"].as_f64().unwrap() > 2.0, "{w}");
        let regions = w["data"]["regions"].as_array().unwrap();
        assert!(!regions.is_empty(), "{w}");
        for r in regions {
            let n: Vec<f64> = r["normalized_bbox"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            assert!(
                n.iter().all(|v| (0.0..=1.0).contains(v)) && n[0] < n[2],
                "{r}"
            );
            assert!(r["edge_spread"].as_f64().unwrap() > 2.0, "{r}");
            assert!(r["edge_spread_px"].as_f64().is_some(), "{r}");
            assert!(r["score"].as_f64().unwrap() > 0.5, "{r}");
        }
    }
}

/// 被写界深度のような部分的なボケは、ぼけた側だけを区間として名指す。
#[test]
fn a_half_blurred_source_names_the_blurred_side() {
    let dir = TempDir::new().unwrap();
    let input = write_png(
        dir.path(),
        "half.png",
        &half_blurred(&scene(800, 600, 12, 0), 4.0),
    );
    let (_, v) = cutout(&input, &[]);
    let w = warning(&v, "SOURCE_BLURRY");
    // 全体の中位値は鮮明な側に引かれて小さいまま。区間が場所を言う
    let regions = w["data"]["regions"].as_array().unwrap();
    assert!(!regions.is_empty(), "{w}");
    for r in regions {
        let right = r["normalized_bbox"][2].as_f64().unwrap();
        assert!(right <= 0.6, "右半分（鮮明な側）を指している: {r}");
    }
    let scores: Vec<f64> = regions
        .iter()
        .map(|r| r["score"].as_f64().unwrap())
        .collect();
    assert!(
        scores.windows(2).all(|p| p[0] >= p[1]),
        "悪い順でない: {scores:?}"
    );
}

/// 拡大済みの素材は実効解像度の警告を出し、拡大済みの中身をキャンバスへ
/// 引き伸ばすと `OUTPUT_UPSCALED` が出る。
#[test]
fn an_upscaled_source_warns_and_its_stretched_output_too() {
    let dir = TempDir::new().unwrap();
    let native = scene(2000, 1500, 3, 30);
    let sharp = write_png(dir.path(), "native.png", &native);
    let up = write_png(dir.path(), "up2x.png", &upscaled(&native, 2));

    let v = info(&sharp);
    assert!(new_codes(&v).is_empty(), "{}", v["warnings"]);

    let v = info(&up);
    assert_eq!(
        new_codes(&v),
        ["SOURCE_LOW_EFFECTIVE_RESOLUTION"],
        "{}",
        v["warnings"]
    );
    let w = warning(&v, "SOURCE_LOW_EFFECTIVE_RESOLUTION");
    let effective = w["data"]["effective_long_side"].as_u64().unwrap();
    assert!((600..1500).contains(&effective), "{w}");
    assert_eq!(w["data"]["long_side"], 2000);

    // 商品の長辺は 1000px。画素で 0.95 倍に縮めて置いても、中身は 1.5 倍を超える
    let (_, v) = cutout(&up, &["--canvas", "1000x1000", "--fill-ratio", "0.95"]);
    assert!(
        v["canvas"]["scale"].as_f64().unwrap() <= 1.0,
        "{}",
        v["canvas"]
    );
    let w = warning(&v, "OUTPUT_UPSCALED");
    let scale = w["data"]["output_scale"].as_f64().unwrap();
    assert!(scale > 1.5, "{w}");
    assert_eq!(v["quality"]["output_scale"].as_f64().unwrap(), scale);
    assert!(!codes(&v).contains(&"CANVAS_UPSCALED".to_string()));

    // 鮮明な素材を同じ大きさで置いても出ない
    let (_, v) = cutout(&sharp, &["--canvas", "1000x1000", "--fill-ratio", "0.95"]);
    assert!(new_codes(&v).is_empty(), "{}", v["warnings"]);
}

/// 強く圧縮した JPEG は `SOURCE_JPEG_BLOCKING`。同じ画素の PNG は出さない
/// （形式で分岐せず、画素の格子で測る——PNG でも JPEG を経ていれば出る）。
#[test]
fn a_heavily_compressed_source_shows_blocks_in_any_format() {
    let dir = TempDir::new().unwrap();
    let img = RgbaImage::from_fn(640, 480, |x, y| {
        let base = 60 + x * 130 / 640 + y * 50 / 480;
        let inside = (160..480).contains(&x) && (120..360).contains(&y);
        let v = if inside { base / 2 } else { base } as u8;
        Rgba([v, v, v / 2 + 60, 255])
    });
    let clean = write_png(dir.path(), "clean.png", &img);
    assert!(new_codes(&info(&clean)).is_empty());

    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let mut bytes = Vec::new();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 20);
    rgb.write_with_encoder(enc).unwrap();
    let jpeg = dir.path().join("q20.jpg");
    std::fs::write(&jpeg, &bytes).unwrap();
    let v = info(&jpeg);
    assert!(
        new_codes(&v).contains(&"SOURCE_JPEG_BLOCKING".to_string()),
        "{}",
        v["warnings"]
    );
    let w = warning(&v, "SOURCE_JPEG_BLOCKING");
    assert!(w["data"]["jpeg_blocking"].as_f64().unwrap() > 1.75, "{w}");
    assert!(
        w["data"]["jpeg_blocking_step"].as_f64().unwrap() >= 1.0,
        "{w}"
    );

    // 同じ JPEG を PNG に書き直しても格子は残る
    let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
    let png = write_png(dir.path(), "q20.png", &decoded);
    assert!(new_codes(&info(&png)).contains(&"SOURCE_JPEG_BLOCKING".to_string()));
}

/// `--fail-on` は `quality.*` を明示の指標として受け、`default` には入れない。
#[test]
fn fail_on_gates_quality_only_when_named() {
    let dir = TempDir::new().unwrap();
    let sharp = write_png(dir.path(), "sharp.png", &scene(800, 600, 12, 0));
    let soft = write_png(
        dir.path(),
        "soft.png",
        &blurred(&scene(800, 600, 12, 0), 2.0),
    );

    let (code, v) = cutout(&soft, &["--fail-on", "blurred_share>0.25"]);
    assert_eq!(code, 5, "{}", v["compliance"]);
    let check = &v["compliance"]["checks"][0];
    assert_eq!(check["name"], "blurred_share");
    assert_eq!(check["status"], "fail");
    assert_eq!(check["code"], "SOURCE_BLURRY");
    assert_eq!(check["actual"], v["quality"]["blurred_share"]);

    let (code, _) = cutout(&sharp, &["--fail-on", "blurred_share>0.25"]);
    assert_eq!(code, 0);

    // default は素材の出来を見ない（較正済みの集合のまま）
    let (_, v) = cutout(&soft, &["--fail-on", "default"]);
    for c in v["compliance"]["checks"].as_array().unwrap() {
        assert!(!NEW_CODES.contains(&c["code"].as_str().unwrap()), "{c}");
    }

    // キャンバスの無い実行の output_scale は測れない（合格にしない）
    let (code, v) = cutout(&sharp, &["--fail-on", "output_scale>1.5"]);
    assert_eq!(code, 5);
    assert_eq!(v["compliance"]["checks"][0]["status"], "unmeasurable");
}

/// lint は完成品の出来を警告としてだけ足す。**`passed` は変えない。**
#[test]
fn lint_adds_warnings_but_not_a_verdict() {
    let dir = TempDir::new().unwrap();
    let sharp = write_srgb_png(dir.path(), "sharp.png", &scene(1000, 1000, 12, 0));
    let soft = write_srgb_png(
        dir.path(),
        "soft.png",
        &blurred(&scene(1000, 1000, 12, 0), 2.0),
    );
    let lint = |p: &Path| {
        let out = kiri()
            .args([
                "lint",
                p.to_str().unwrap(),
                "--profile",
                "shopify",
                "--json",
            ])
            .output()
            .unwrap();
        json_stdout(&out)
    };
    let a = lint(&sharp);
    let b = lint(&soft);
    assert!(new_codes(&a).is_empty(), "{}", a["warnings"]);
    assert_eq!(new_codes(&b), ["SOURCE_BLURRY"], "{}", b["warnings"]);
    assert_eq!(a["passed"], b["passed"], "素材の出来で合否が変わった");
    let statuses = |v: &Value| -> Vec<(String, String)> {
        v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["name"].to_string(), c["status"].to_string()))
            .collect()
    };
    assert_eq!(statuses(&a), statuses(&b), "checks[] に素材の出来が入った");
    assert!(b.get("quality").is_none(), "lint は警告だけを足す: {b}");
}

/// batch は項目ごとの cutout の結果をそのまま運ぶ。
#[test]
fn batch_carries_quality_per_item() {
    let dir = TempDir::new().unwrap();
    write_png(dir.path(), "sharp.png", &scene(800, 600, 12, 0));
    write_png(
        dir.path(),
        "soft.png",
        &blurred(&scene(800, 600, 12, 0), 2.0),
    );
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"items":[{"input":"sharp.png","output":"out/a.png"},
                     {"input":"soft.png","output":"out/b.png"}]}"#,
    )
    .unwrap();
    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json", "--dry-run"])
        .output()
        .unwrap();
    let v = json_stdout(&out);
    let results = v["results"].as_array().unwrap();
    assert_eq!(results.len(), 2, "{v}");
    let a = &results[0]["result"];
    let b = &results[1]["result"];
    assert_eq!(a["quality"]["measured_on"], "mask", "{a}");
    assert!(new_codes(a).is_empty(), "{}", a["warnings"]);
    assert_eq!(new_codes(b), ["SOURCE_BLURRY"], "{}", b["warnings"]);
}

/// schema は 4 つの code を remedy つきで、`quality.*` を fields に配る。
#[test]
fn the_schema_publishes_the_codes_and_the_fields() {
    let out = kiri().args(["schema", "--json"]).output().unwrap();
    let v = json_stdout(&out);
    for code in NEW_CODES {
        let entry = v["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["code"] == code)
            .unwrap_or_else(|| panic!("{code} が schema に無い"));
        let remedy = entry["remedy"].as_str().unwrap_or_default();
        assert!(!remedy.is_empty(), "{code} に remedy が無い");
    }
    // 撮り直しの判断に要るものを言う
    let blurry = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "SOURCE_BLURRY")
        .unwrap();
    assert!(blurry["remedy"].as_str().unwrap().contains("撮り直"));
    let paths: Vec<&str> = v["fields"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["path"].as_str())
        .collect();
    for path in [
        "quality.edge_spread",
        "quality.blurred_share",
        "quality.effective_long_side",
        "quality.jpeg_blocking",
        "quality.output_scale",
    ] {
        assert!(paths.contains(&path), "{path} が fields に無い");
    }
}

/// 同じ入力からは同じ quality と警告が出る。
#[test]
fn the_quality_is_deterministic() {
    let dir = TempDir::new().unwrap();
    let input = write_jpeg(
        dir.path(),
        "p.jpg",
        &half_blurred(&scene(900, 700, 10, 20), 3.0),
    );
    let a = info(&input);
    let b = info(&input);
    assert_eq!(a["quality"], b["quality"]);
    assert_eq!(a["warnings"], b["warnings"]);
}
