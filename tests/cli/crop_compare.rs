//! crop と compare（kiri-review が画像を見せるのに使う 2 つ）

use super::*;

fn ok(args: &[&str]) -> Value {
    let out = kiri().args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    json_stdout(&out)
}

/// 範囲を切り出し、枠ちょうどへ拡大する。返した矩形は渡した矩形そのもの
#[test]
fn crop_cuts_the_rect_and_scales_it_to_the_frame() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 400,
        height: 300,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.jpg");
    let v = ok(&[
        "crop",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--rect",
        "100,50,199,99",
        "--width",
        "512",
        "--height",
        "256",
        "--fit",
        "exact",
        "--allow-upscale",
        "--quality",
        "70",
        "--json",
    ]);
    assert_eq!(v["crop"]["rect"], serde_json::json!([100, 50, 199, 99]));
    assert_eq!(v["crop"]["source_has_alpha"], false);
    assert_eq!(v["crop"]["checker"], false);
    assert_eq!(v["source"]["width"], 400);
    assert_eq!(v["outputs"][0]["width"], 512);
    assert_eq!(v["outputs"][0]["height"], 256);
    assert_eq!(v["outputs"][0]["format"], "jpeg");
    assert!(has_warning(&v, "UPSCALED"));
    let written = image::open(&output).unwrap();
    assert_eq!((written.width(), written.height()), (512, 256));
}

/// `--rect` を省けば画像全体
#[test]
fn crop_without_a_rect_takes_the_whole_image() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 80,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");
    let v = ok(&[
        "crop",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--width",
        "60",
        "--json",
    ]);
    assert_eq!(v["crop"]["rect"], serde_json::json!([0, 0, 119, 79]));
    assert_eq!(v["outputs"][0]["width"], 60);
    assert_eq!(v["outputs"][0]["height"], 40);
}

/// 画像からはみ出す矩形は詰めずに断る
#[test]
fn crop_refuses_a_rect_past_the_edge() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 100,
        height: 100,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");
    let out = kiri()
        .args([
            "crop",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--rect",
            "0,0,100,50",
            "--json",
        ])
        .output()
        .unwrap();
    let (code, _) = argument_error(&out);
    assert_eq!(code, "INVALID_BBOX");
    assert!(!output.exists());

    // 読めない綴りも同じ code
    let out = kiri()
        .args([
            "crop",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--rect",
            "50,0,10,10",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(argument_error(&out).0, "INVALID_BBOX");
}

/// `--checker` は透過の下にだけ市松模様を出し、出力を不透明にする
#[test]
fn crop_checker_shows_the_pattern_under_transparency() {
    let dir = fixture_dir();
    let img = transparent_product(64, 64);
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");
    let v = ok(&[
        "crop",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--checker",
        "--json",
    ]);
    assert_eq!(v["crop"]["source_has_alpha"], true);
    assert_eq!(v["crop"]["checker"], true);
    let written = image::open(&output).unwrap().to_rgba8();
    assert!(written.pixels().all(|p| p.0[3] == 255));
    // 左上の隅は透過していたので、市松の明るいマスと暗いマスが見える
    assert_eq!(written.get_pixel(0, 0).0, [255, 255, 255, 255]);
    assert_eq!(written.get_pixel(8, 0).0, [199, 199, 199, 255]);

    // 単色に重ねる --flatten とは一緒に使えない
    let out = kiri()
        .args([
            "crop",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--checker",
            "--flatten",
            "--force",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(argument_error(&out).0, "ARGUMENT_CONFLICT");
}

/// 輪郭を 8px 外へずらした出力は、漏れとしてその幅が出る
#[test]
fn compare_measures_a_shifted_edge_as_leak() {
    let dir = fixture_dir();
    let (w, h) = (128u32, 96u32);
    let out_img = image::RgbaImage::from_fn(w, h, |x, _| {
        image::Rgba([90, 60, 30, if x < 72 { 255 } else { 0 }])
    });
    let truth_img = image::RgbaImage::from_fn(w, h, |x, _| {
        let v = if x < 64 { 255 } else { 0 };
        image::Rgba([v, v, v, 255])
    });
    let input = write_png(dir.path(), "out.png", &out_img);
    let truth = write_png(dir.path(), "out.alpha.png", &truth_img);
    let diff = dir.path().join("diff.png");
    let args = [
        "compare",
        input.to_str().unwrap(),
        "--truth",
        truth.to_str().unwrap(),
        "--source-rect",
        "0,0,127,95",
        "--content-rect",
        "0,0,127,95",
        "--region",
        "56,0,79,95",
        "--region",
        "0,0,31,31",
        "--region",
        "500,500,600,600",
        "-o",
        diff.to_str().unwrap(),
        "--json",
    ];
    let v = ok(&args);
    assert_eq!(v["missing"], 0.0);
    assert!((v["leak"].as_f64().unwrap() - 0.125).abs() < 1e-3, "{v}");
    assert_eq!(v["truth_area"], 0.5);
    let leak = v["regions"][0]["leak_px"].as_f64().unwrap();
    assert!((leak - 8.0).abs() < 0.6, "{v}");
    assert_eq!(v["regions"][1]["leak_px"], 0.0);
    assert!(v["regions"][2].is_null());
    assert_eq!(v["output"], diff.display().to_string());
    let written = image::open(&diff).unwrap();
    assert_eq!((written.width(), written.height()), (w, h));

    // 書き出し先が既にあれば、--force なしでは断る
    let out = kiri().args(args).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(json_stdout(&out)["error"]["code"], "OUTPUT_EXISTS");
}

/// 正解は source_rect を content_rect へ拡縮して置く（余白の外は背景）
#[test]
fn compare_places_the_truth_through_the_mapping() {
    let dir = fixture_dir();
    // 入力 100x100 の左半分が商品。出力は 50x50 へ縮め、200x100 のキャンバスの右側に置いた形
    let truth_img = image::RgbaImage::from_fn(100, 100, |x, _| {
        let v = if x < 50 { 255 } else { 0 };
        image::Rgba([v, v, v, 255])
    });
    let out_img = image::RgbaImage::from_fn(200, 100, |x, y| {
        let inside = (100..125).contains(&x) && (25..75).contains(&y);
        image::Rgba([0, 0, 0, if inside { 255 } else { 0 }])
    });
    let input = write_png(dir.path(), "out.png", &out_img);
    let truth = write_png(dir.path(), "t.alpha.png", &truth_img);
    let v = ok(&[
        "compare",
        input.to_str().unwrap(),
        "--truth",
        truth.to_str().unwrap(),
        "--source-rect",
        "0,0,99,99",
        "--content-rect",
        "100,25,149,74",
        "--json",
    ]);
    assert!(v["missing"].as_f64().unwrap() < 0.02, "{v}");
    assert!(v["leak"].as_f64().unwrap() < 0.02, "{v}");
    assert!(v["output"].is_null());
    assert_eq!(v["cell_px"], 32.0);
}
