//! info と色空間

use super::*;

#[test]
fn info_reports_dimensions_and_background_for_a_studio_shot() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 160,
        height: 240,
        ..Default::default()
    });
    let input = write_jpeg(dir.path(), "product.jpg", &img);

    let out = kiri()
        .args(["info", input.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);

    assert_eq!(v["width"], 160);
    assert_eq!(v["height"], 240);
    assert_eq!(v["format"], "jpeg");
    assert_eq!(v["has_alpha"], false);

    // 単色背景として検出されること
    let uniformity = v["background"]["uniformity"].as_f64().unwrap();
    assert!(
        uniformity >= 0.9,
        "uniformity={uniformity} (JPEG のノイズ込みでも単色と判定されるべき)"
    );

    let rgb: Vec<u64> = v["background"]["rgb"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_u64().unwrap())
        .collect();
    for c in rgb {
        assert!((240..=255).contains(&c), "背景色が白付近でない: {c}");
    }
    assert!(v["warnings"].as_array().unwrap().is_empty());
}

#[test]
fn info_warns_when_the_background_is_not_uniform() {
    let dir = fixture_dir();
    // 左半分が黒、右半分が白の背景。単色背景ではないので警告が出るべき
    let mut img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    for y in 0..120 {
        for x in 0..60 {
            img.put_pixel(x, y, image::Rgba([20, 20, 22, 255]));
        }
    }
    let input = write_png(dir.path(), "split.png", &img);

    let out = kiri()
        .args(["info", input.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let v = json_stdout(&out);

    assert!(v["background"]["uniformity"].as_f64().unwrap() < 0.9);
    let warnings = v["warnings"].as_array().unwrap();
    assert!(!warnings.is_empty(), "均一度が低いのに警告が出ていない");
    assert!(has_warning(&v, "LOW_UNIFORMITY"), "{warnings:?}");
    // 判断に使った数値も返す。エージェントが message をパースせずに検算できる
    assert!(warnings[0]["data"]["uniformity"].as_f64().unwrap() < 0.9);
}

/// 警告は機械可読でなければならない。
///
/// `error.rs` は当初から `code` を持たせているのに、警告だけが日本語の散文だった。
/// エージェントは文字列マッチで分岐するしかなく、文言を推敲するたびに壊れる。
/// **同じ道具の中で契約の形が違うほうが不自然である。**
#[test]
fn every_warning_carries_a_machine_readable_code() {
    let dir = fixture_dir();
    // 左半分だけ暗い背景。均一度が下がり、必ず 1 件以上の警告が出る
    let mut img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    for y in 0..120 {
        for x in 0..60 {
            img.put_pixel(x, y, image::Rgba([20, 20, 22, 255]));
        }
    }
    let input = write_png(dir.path(), "split.png", &img);
    let output = dir.path().join("cut.png");

    let runs: Vec<Vec<String>> = vec![
        vec![
            "info".into(),
            input.to_str().unwrap().into(),
            "--json".into(),
        ],
        vec![
            "cutout".into(),
            input.to_str().unwrap().into(),
            "-o".into(),
            output.to_str().unwrap().into(),
            "--json".into(),
        ],
    ];

    for args in runs {
        let out = kiri().args(&args).output().unwrap();
        let v = json_stdout(&out);
        let warnings = v["warnings"].as_array().unwrap();
        assert!(!warnings.is_empty(), "{args:?} で警告が出ていない");

        for w in warnings {
            let obj = w
                .as_object()
                .unwrap_or_else(|| panic!("{args:?}: 警告が文字列のまま: {w}"));
            let code = obj["code"].as_str().unwrap();
            assert!(
                code.chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'),
                "code は SCREAMING_SNAKE_CASE であるべき: {code}"
            );
            assert!(!obj["message"].as_str().unwrap().is_empty(), "{w}");
            // 空の hint / data はキーごと消える。null を出すと
            // 「中身の無い手がかりがある」と読まれる
            assert!(
                obj.get("hint").map(|h| h.is_string()).unwrap_or(true),
                "{w}"
            );
            assert!(
                obj.get("data").map(|d| d.is_object()).unwrap_or(true),
                "{w}"
            );
        }
    }
}

/// `subject` は `info` と `cutout` の両方に、検出できなくても必ず出る。
///
/// `separability` / `halo_ratio` と同じ規約。キーごと消すと「主体が無い」と
/// 「このコマンドは報告しない」を区別できず、エージェントは分岐を書けない。
#[test]
fn the_subject_key_is_always_present_in_both_commands() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("cut.png");

    let runs: Vec<Vec<String>> = vec![
        vec![
            "info".into(),
            input.to_str().unwrap().into(),
            "--json".into(),
        ],
        vec![
            "cutout".into(),
            input.to_str().unwrap().into(),
            "-o".into(),
            output.to_str().unwrap().into(),
            "--json".into(),
        ],
    ];

    for args in runs {
        let out = kiri().args(&args).output().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v = json_stdout(&out);
        let subject = v
            .get("subject")
            .unwrap_or_else(|| panic!("{args:?} に subject キーが無い: {v}"));
        // 合成の商品画像なので検出できるはず。ここが null なら仕組みが死んでいる
        let s = subject
            .as_object()
            .unwrap_or_else(|| panic!("{args:?}: 主体を見つけられていない: {subject}"));
        assert_eq!(s["confidence"], "high", "{subject}");

        // そのまま --bbox --normalized へ渡せる形であること
        let bbox = s["normalized_bbox"].as_array().unwrap();
        assert_eq!(bbox.len(), 4);
        for c in bbox {
            let c = c.as_f64().unwrap();
            assert!((0.0..=1.0).contains(&c), "正規化されていない: {c}");
        }
        assert!(bbox[0].as_f64().unwrap() < bbox[2].as_f64().unwrap());
        assert!(bbox[1].as_f64().unwrap() < bbox[3].as_f64().unwrap());
    }
}

/// 主体の傾きが `--rotate` にそのまま渡せる形で返り、渡すと水平になること。
///
/// **`info` → `rotate` の 1 往復で閉じることを確かめる。** 符号が逆でも
/// 「角度は返っている」ので、値の存在だけを見るテストでは捕まらない。
#[test]
fn the_reported_level_rotation_actually_levels_the_subject() {
    let dir = fixture_dir();
    // 5 度傾いた濃色の矩形を白背景に置く
    let (w, h) = (400u32, 400u32);
    let mut scene = image::RgbaImage::from_pixel(w, h, image::Rgba([250, 250, 249, 255]));
    let (sin, cos) = 5.0f64.to_radians().sin_cos();
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (f64::from(x) - 200.0, f64::from(y) - 200.0);
            let (u, v) = (dx * cos + dy * sin, -dx * sin + dy * cos);
            if u.abs() <= 130.0 && v.abs() <= 55.0 {
                scene.put_pixel(x, y, image::Rgba([40, 40, 45, 255]));
            }
        }
    }
    let input = write_png(dir.path(), "tilted.png", &scene);

    let v = json_stdout(
        &kiri()
            .args(["info", input.to_str().unwrap(), "--json"])
            .output()
            .unwrap(),
    );
    let deg = v["subject"]["level_rotation"]
        .as_f64()
        .unwrap_or_else(|| panic!("傾きが返っていない: {v}"));
    assert!(
        (deg + 5.0).abs() < 1.0,
        "5 度傾いた主体に対して {deg} を返した（期待は -5 付近）"
    );

    // 返った値をそのまま `rotate` に渡すと、次の `info` は 0 付近を返す
    let rotated = dir.path().join("level.png");
    let out = kiri()
        .args([
            "rotate",
            input.to_str().unwrap(),
            "-o",
            rotated.to_str().unwrap(),
            "--angle",
            &deg.to_string(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let after = json_stdout(
        &kiri()
            .args(["info", rotated.to_str().unwrap(), "--json"])
            .output()
            .unwrap(),
    );
    let left = after["subject"]["level_rotation"].as_f64().unwrap();
    assert!(
        left.abs() < 1.0,
        "水平出しした後もまだ {left} 度傾いていると言う"
    );
}

/// テキストの「主体候補」行と hint は、同じ矩形を同じ丸めで出す。
///
/// **貼り付け可能と謳う行が、貼り付けたときに違う結果になってはいけない。**
/// 見栄えのために小数第 2 位へ落とすと、`bbox_argument` 自身のコメントどおり
/// 20MP で 28px 内側に入る。bbox の外は色によらず背景と確定されるので、
/// その差はそのまま商品の欠けになる。
#[test]
fn the_subject_line_and_the_hint_round_the_box_the_same_way() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "split.png", &split_background_scene(300, 300));

    let v = json_stdout(
        &kiri()
            .args(["info", input.to_str().unwrap(), "--json"])
            .output()
            .unwrap(),
    );
    let expected = v["subject"]["normalized_bbox"]
        .as_array()
        .unwrap_or_else(|| panic!("主体が見つかっていない: {v}"))
        .iter()
        .map(|c| c.as_f64().unwrap().to_string())
        .collect::<Vec<_>>()
        .join(",");

    // hint 側（既に `bbox_argument` を使っている）
    let hint = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "LOW_UNIFORMITY")
        .unwrap_or_else(|| panic!("{v}"))["hint"]
        .as_str()
        .unwrap()
        .to_string();
    // **この行が先に要る。** hint に `--bbox` が載るのは信頼度が high のときだけで、
    // 主体の規則を触ると、丸めとは無関係な理由でこのテストが落ちる。
    // 「丸めが違う」という失敗文言のまま、原因が別の場所にある状態を避ける
    assert!(
        hint.contains("--bbox"),
        "主体が high でなくなっている。丸めではなく主体の判定を疑うこと: {hint}\n{v}"
    );
    assert!(
        hint.contains(&format!("--bbox {expected} ")),
        "hint が JSON と違う丸めで出ている: {hint}"
    );

    // テキスト出力側
    let out = kiri()
        .args(["info", input.to_str().unwrap()])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        text.contains(&format!("主体候補  {expected}  ")),
        "テキストが JSON と違う丸めで出ている: 期待 {expected}\n---\n{text}"
    );
}

/// 主体を検出できなければ `null` を返す。0 や空配列で埋めない。
#[test]
fn a_background_only_image_reports_a_null_subject() {
    let dir = fixture_dir();
    let img = image::RgbaImage::from_pixel(120, 120, image::Rgba([250, 250, 248, 255]));
    let input = write_png(dir.path(), "empty.png", &img);

    let out = kiri()
        .args(["info", input.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let v = json_stdout(&out);
    assert!(
        v["subject"].is_null(),
        "主体が無いなら null: {}",
        v["subject"]
    );
}

/// 主体の検出が切り抜き本体へ影響していないこと。
///
/// `subject` は報告と警告のためだけの情報で、マスクの生成には一切関与しない。
/// **ここが崩れると「診断を足したら結果が変わった」という最悪の壊れ方をする。**
///
/// 同じバイナリを二度走らせて比べるだけでは足りない。**主体検出が本体へ副作用を
/// 持ち込めば、二度とも同じように壊れて通り続ける。** 二度走らせるのは決定性の
/// 検査であって、副作用が無いことの検査ではない。だから期待値を数値で固定する。
///
/// 数値は `product_image(200x200, 既定)` の実測。ここが動いたら、切り抜きの
/// 挙動そのものが変わったということなので、**期待値を書き換える前に何が
/// 変わったのかを説明できること。**
#[test]
fn detecting_the_subject_does_not_change_the_cutout() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let run = |name: &str| -> (Vec<u8>, Value) {
        let output = dir.path().join(name);
        let out = kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        (std::fs::read(&output).unwrap(), json_stdout(&out))
    };
    let (a, va) = run("a.png");
    let (b, vb) = run("b.png");
    assert_eq!(a, b, "同じ入力で出力が揺れている");
    assert_eq!(va["mask"], vb["mask"]);

    let mask = &va["mask"];
    assert_eq!(
        mask["bbox"],
        serde_json::json!([44, 32, 155, 167]),
        "{mask}"
    );
    assert_eq!(mask["touches_edge"], false, "{mask}");
    // 比率と色差は浮動小数のまま比べる。値が動いたら切り抜きが変わっている
    assert_eq!(mask["foreground_ratio"].as_f64().unwrap(), 0.3753, "{mask}");
    assert_eq!(mask["separability"].as_f64().unwrap(), 77.6231, "{mask}");
    assert_eq!(mask["halo_ratio"].as_f64().unwrap(), 0.0, "{mask}");
}

/// 均一な背景では `LOW_UNIFORMITY` を出さない。偽陽性の回帰防止。
///
/// 警告が常に出る道具は、警告が無いのと同じである。
#[test]
fn a_uniform_background_produces_no_uniformity_warning() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 160,
        height: 160,
        ..Default::default()
    });
    let input = write_png(dir.path(), "studio.png", &img);

    let out = kiri()
        .args(["info", input.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let v = json_stdout(&out);
    assert!(
        !has_warning(&v, "LOW_UNIFORMITY"),
        "単色背景で誤警告している: {:?}",
        warning_codes(&v)
    );
}

#[test]
fn info_detects_existing_transparency() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "cut.png", &transparent_product(120, 120));

    let out = kiri()
        .args(["info", input.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let v = json_stdout(&out);
    assert_eq!(v["has_alpha"], true);
}

// --- 色空間 ---

/// ICC を持たない画像は sRGB として報告し、何も変換しない。
#[test]
fn info_reports_the_color_space_and_whether_it_was_converted() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 60,
        height: 60,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let out = kiri()
        .args(["info", input.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let v = json_stdout(&out);
    assert_eq!(v["color_space"], "sRGB");
    assert_eq!(v["color_converted"], false);
    assert_eq!(v["icc_profile"], false);
    assert!(v["warnings"].as_array().unwrap().is_empty());
}

/// 色空間はどのコマンドの結果からも読めること。
///
/// エージェントは cutout の JSON しか見ないことがある。そこに色の扱いが
/// 出ていなければ、色がずれていても気づく手立てが無い。
#[test]
fn every_command_reports_the_color_space() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 80,
        height: 80,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_string();

    let runs: Vec<Vec<String>> = vec![
        vec![
            "convert".into(),
            input.to_str().unwrap().into(),
            "-o".into(),
            path("c.png"),
        ],
        vec![
            "resize".into(),
            input.to_str().unwrap().into(),
            "--width".into(),
            "40".into(),
            "-o".into(),
            path("r.png"),
        ],
        vec![
            "cutout".into(),
            input.to_str().unwrap().into(),
            "-o".into(),
            path("k.png"),
        ],
    ];

    for args in runs {
        let out = kiri().args(&args).arg("--json").output().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v = json_stdout(&out);
        assert_eq!(v["color_space"], "sRGB", "{args:?}");
        assert_eq!(v["color_converted"], false, "{args:?}");
        assert!(
            v.get("color_profile").is_none(),
            "ICC が無いのに名乗りが出ている: {args:?}"
        );
    }
}

/// `--no-color-convert` はどのコマンドでも受け付けること。
#[test]
fn no_color_convert_is_accepted_by_every_command() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 60,
        height: 60,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_string();

    let runs: Vec<Vec<String>> = vec![
        vec!["info".into(), input.to_str().unwrap().into()],
        vec![
            "convert".into(),
            input.to_str().unwrap().into(),
            "-o".into(),
            path("c.png"),
        ],
        vec![
            "resize".into(),
            input.to_str().unwrap().into(),
            "--width".into(),
            "30".into(),
            "-o".into(),
            path("r.png"),
        ],
        vec![
            "cutout".into(),
            input.to_str().unwrap().into(),
            "-o".into(),
            path("k.png"),
        ],
    ];

    for args in runs {
        let out = kiri()
            .args(&args)
            .args(["--no-color-convert", "--json"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out);
    }
}
