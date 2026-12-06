//! resize と rotate

use super::*;

#[test]
fn resize_by_width_preserves_the_aspect_ratio() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 400,
        height: 500,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");

    let out = kiri()
        .args([
            "resize",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--width",
            "200",
            "--json",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    assert_eq!(v["source"]["width"], 400);
    assert_eq!(v["outputs"][0]["width"], 200);
    assert_eq!(v["outputs"][0]["height"], 250);
}

#[test]
fn resize_fit_modes_produce_the_documented_shapes() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 400,
        height: 500,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    // 400x500 を 200x200 の枠へ
    let cases = [
        ("contain", 160, 200), // 枠に収まる
        ("cover", 200, 200),   // 枠ちょうど（はみ出しは切る）
        ("exact", 200, 200),   // 枠ちょうど（比率無視）
    ];
    for (fit, w, h) in cases {
        let output = dir.path().join(format!("{fit}.png"));
        let out = kiri()
            .args([
                "resize",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--width",
                "200",
                "--height",
                "200",
                "--fit",
                fit,
                "--json",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{fit}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v = json_stdout(&out);
        assert_eq!(v["outputs"][0]["width"], w, "fit={fit}");
        assert_eq!(v["outputs"][0]["height"], h, "fit={fit}");
    }
}

#[test]
fn resize_rejects_upscaling_by_default() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");

    let out = kiri()
        .args([
            "resize",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--width",
            "800",
            "--json",
        ])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2));
    let v = json_stdout(&out);
    assert_eq!(v["error"]["code"], "UPSCALE_NOT_ALLOWED");
    assert!(!output.exists(), "拒否したのにファイルを作っている");
}

#[test]
fn resize_upscales_with_an_explicit_flag_and_warns() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");

    let out = kiri()
        .args([
            "resize",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--width",
            "400",
            "--allow-upscale",
            "--json",
        ])
        .output()
        .unwrap();

    assert!(out.status.success());
    let v = json_stdout(&out);
    assert_eq!(v["outputs"][0]["width"], 400);
    assert!(
        has_warning(&v, "UPSCALED"),
        "拡大した旨の警告がない: {:?}",
        warning_codes(&v)
    );
}

#[test]
fn resize_without_any_dimension_is_an_argument_error() {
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
            "resize",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json_stdout(&out)["error"]["code"], "MISSING_DIMENSION");
}

#[test]
fn resize_can_change_the_format_at_the_same_time() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 400,
        height: 400,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.avif");

    let out = kiri()
        .args([
            "resize",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--width",
            "200",
            "--json",
        ])
        .output()
        .unwrap();

    assert!(out.status.success());
    let v = json_stdout(&out);
    assert_eq!(v["outputs"][0]["format"], "avif");
    assert_eq!(v["outputs"][0]["width"], 200);
}

#[test]
fn resize_preserves_transparency() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "cut.png", &transparent_product(200, 200));
    let output = dir.path().join("small.png");

    let out = kiri()
        .args([
            "resize",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--width",
            "100",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());

    // 出力を読み直して、透過が残っていることを確かめる
    let check = kiri()
        .args(["info", output.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert_eq!(json_stdout(&check)["has_alpha"], true);
}

#[test]
fn resize_respects_the_overwrite_guard() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 100,
        height: 100,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");
    std::fs::write(&output, b"existing").unwrap();

    let out = kiri()
        .args([
            "resize",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--width",
            "50",
            "--json",
        ])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json_stdout(&out)["error"]["code"], "OUTPUT_EXISTS");
    assert_eq!(std::fs::read(&output).unwrap(), b"existing");
}

// --- rotate ---

/// PNG のチャンクの型を並べる。
pub(crate) fn png_chunk_kinds(bytes: &[u8]) -> Vec<[u8; 4]> {
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "PNG ではない");
    let mut kinds = Vec::new();
    let mut i = 8;
    while i < bytes.len() {
        let len = u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        kinds.push(bytes[i + 4..i + 8].try_into().unwrap());
        i += 12 + len;
    }
    kinds
}

/// 回転結果の JSON を取る。角度以外は常に同じ呼び方をする。
fn rotate_json(input: &Path, output: &Path, angle: &str, extra: &[&str]) -> Value {
    let mut args: Vec<String> = vec![
        "rotate".into(),
        input.to_str().unwrap().into(),
        "-o".into(),
        output.to_str().unwrap().into(),
        "--angle".into(),
        angle.into(),
        "--json".into(),
    ];
    args.extend(extra.iter().map(|s| (*s).to_string()));

    let out = kiri().args(&args).output().unwrap();
    assert!(
        out.status.success(),
        "angle={angle}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    json_stdout(&out)
}

fn rotate_fixture(dir: &TempDir) -> PathBuf {
    let img = product_image(&ProductSpec {
        width: 400,
        height: 500,
        ..Default::default()
    });
    write_png(dir.path(), "in.png", &img)
}

#[test]
fn rotate_by_a_quarter_turn_swaps_the_dimensions_without_resampling() {
    let dir = fixture_dir();
    let input = rotate_fixture(&dir);

    let v = rotate_json(&input, &dir.path().join("out.png"), "90", &[]);
    assert_eq!(v["source"]["width"], 400);
    assert_eq!(v["outputs"][0]["width"], 500);
    assert_eq!(v["outputs"][0]["height"], 400);
    assert_eq!(v["rotate"]["angle"], 90.0);
    assert_eq!(
        v["rotate"]["resampled"], false,
        "90 度単位は補間せずに回すこと"
    );
}

#[test]
fn rotate_normalizes_a_negative_angle_to_a_clockwise_one() {
    let dir = fixture_dir();
    let input = rotate_fixture(&dir);

    // 反時計回りに 90 は、時計回りに 270 と同じ操作
    let v = rotate_json(&input, &dir.path().join("out.png"), "-90", &[]);
    assert_eq!(v["rotate"]["angle"], 270.0);
    assert_eq!(v["rotate"]["resampled"], false);
    assert_eq!(v["outputs"][0]["width"], 500);
}

#[test]
fn rotate_by_a_full_turn_returns_the_original_pixels() {
    let dir = fixture_dir();
    let input = rotate_fixture(&dir);
    let output = dir.path().join("out.png");

    let v = rotate_json(&input, &output, "360", &[]);
    assert_eq!(v["rotate"]["angle"], 0.0);
    assert_eq!(v["outputs"][0]["icc"], "embedded");
    let written = std::fs::read(&output).unwrap();
    assert_eq!(
        png_chunk_kinds(&written)
            .iter()
            .filter(|k| *k == b"iCCP")
            .count(),
        1
    );
    // **バイト列では比べない。** 入力は `image` の素のエンコーダで書いたもので、
    // kiri の PNG は deflate を塊ごとに並列に回すので、同じ画素でも圧縮の中身が違う
    let decode = |bytes: &[u8]| {
        image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8()
    };
    assert_eq!(
        decode(&std::fs::read(&input).unwrap()),
        decode(&written),
        "1 周は何もしないのと同じでなければならない"
    );
}

#[test]
fn rotate_by_an_arbitrary_angle_expands_to_hold_the_corners() {
    let dir = fixture_dir();
    let input = rotate_fixture(&dir);

    let v = rotate_json(&input, &dir.path().join("out.png"), "45", &[]);
    assert_eq!(v["rotate"]["resampled"], true);
    // 400x500 を 45 度回した外接矩形は一辺 (400+500)/sqrt(2) = 636.4
    assert_eq!(v["outputs"][0]["width"], 637);
    assert_eq!(v["outputs"][0]["height"], 637);
}

#[test]
fn rotate_leaves_the_new_corners_transparent() {
    let dir = fixture_dir();
    let input = rotate_fixture(&dir);
    let output = dir.path().join("out.png");
    rotate_json(&input, &output, "30", &[]);

    let img = image::open(&output).unwrap().to_rgba8();
    for (x, y) in [
        (0, 0),
        (img.width() - 1, 0),
        (0, img.height() - 1),
        (img.width() - 1, img.height() - 1),
    ] {
        assert_eq!(
            img.get_pixel(x, y)[3],
            0,
            "({x},{y}) は回転で生じた余白なので透過であるべき"
        );
    }
}

#[test]
fn rotate_into_a_format_without_alpha_reports_the_flattening() {
    let dir = fixture_dir();
    let input = rotate_fixture(&dir);

    // 余白は透過で作るので、JPEG へ出すなら塗り潰すしかない。
    // 黙って塗ると「背景色の枠が付いた」に見えるため、必ず知らせる
    let v = rotate_json(&input, &dir.path().join("out.jpg"), "30", &[]);
    assert!(
        has_warning(&v, "ALPHA_FLATTENED"),
        "警告: {:?}",
        warning_codes(&v)
    );
}

#[test]
fn rotate_rejects_an_angle_that_is_not_a_number() {
    let dir = fixture_dir();
    let input = rotate_fixture(&dir);

    for angle in ["nan", "inf", "sideways"] {
        let out = kiri()
            .args([
                "rotate",
                input.to_str().unwrap(),
                "-o",
                dir.path().join("out.png").to_str().unwrap(),
                "--angle",
                angle,
            ])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "angle={angle} は拒否すること");
    }
}

#[test]
fn rotate_respects_the_overwrite_guard() {
    let dir = fixture_dir();
    let input = rotate_fixture(&dir);
    let output = dir.path().join("out.png");
    std::fs::write(&output, b"existing").unwrap();

    let out = kiri()
        .args([
            "rotate",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--angle",
            "90",
            "--json",
        ])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json_stdout(&out)["error"]["code"], "OUTPUT_EXISTS");
    assert_eq!(std::fs::read(&output).unwrap(), b"existing");
}

#[test]
fn other_commands_do_not_report_a_rotation() {
    // rotate だけが持つキーであることを固定する。convert / resize が
    // `"rotate": null` を返し始めると、「回さなかった」と「回せない」が混ざる
    let dir = fixture_dir();
    let input = rotate_fixture(&dir);

    let out = kiri()
        .args([
            "convert",
            input.to_str().unwrap(),
            "-o",
            dir.path().join("out.png").to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(json_stdout(&out).get("rotate").is_none());
}
