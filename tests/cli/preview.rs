//! 検証用プレビューと診断値

use super::*;

#[test]
fn preview_is_written_as_a_three_panel_sheet() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 300,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("cut.png");
    let preview = dir.path().join("check.png");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--preview",
            preview.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert!(out.status.success());
    assert!(preview.exists(), "プレビューが書き出されていない");
    assert_eq!(json_stdout(&out)["preview"], preview.to_str().unwrap());

    // 元画像より小さいのでパネルは原寸のまま 3 枚並ぶ (8 + 300*3 + 8*2 + 8)
    let sheet = image::open(&preview).unwrap();
    assert_eq!(sheet.width(), 8 * 2 + 300 * 3 + 8 * 2);
    assert_eq!(sheet.height(), 8 * 2 + 200);
}

#[test]
fn preview_shrinks_a_large_image_to_the_panel_size() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 1200,
        height: 900,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("cut.png");
    let preview = dir.path().join("check.png");

    kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--preview",
            preview.to_str().unwrap(),
            "--preview-size",
            "128",
        ])
        .assert()
        .success();

    // 各パネルの長辺が 128 に収まる。原寸を視覚モデルに渡せないことが
    // --preview の存在理由なので、これが効かなければ意味がない
    let sheet = image::open(&preview).unwrap();
    assert_eq!(sheet.width(), 8 * 2 + 128 * 3 + 8 * 2);
    assert_eq!(sheet.height(), 8 * 2 + 96);
}

#[test]
fn an_absurd_preview_size_is_an_argument_error() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_png(dir.path(), "in.png", &img);

    kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            dir.path().join("cut.png").to_str().unwrap(),
            "--preview",
            dir.path().join("check.png").to_str().unwrap(),
            "--preview-size",
            "4",
        ])
        .assert()
        .failure();
}

#[test]
fn cutout_reports_separability_alongside_tolerance() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        background: [248, 248, 247],
        product: [40, 40, 45],
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            dir.path().join("cut.png").to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert!(out.status.success());
    let json = json_stdout(&out);
    let sep = json["mask"]["separability"]
        .as_f64()
        .expect("separability がない");
    assert!(
        sep > 20.0,
        "濃い商品と明るい背景なら大きく離れるはず: {sep}"
    );
}

#[test]
fn info_reports_the_spread_of_the_perimeter() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_png(dir.path(), "in.png", &img);

    let out = kiri()
        .args(["info", input.to_str().unwrap(), "--json"])
        .output()
        .unwrap();

    let json = json_stdout(&out);
    let d = &json["background"]["perimeter_delta_e"];
    for key in ["p50", "p90", "max"] {
        assert!(d[key].is_number(), "{key} がない: {d}");
    }
    assert!(
        d["p50"].as_f64().unwrap() <= d["max"].as_f64().unwrap(),
        "p50 は max を超えない"
    );
}

#[test]
fn preview_may_not_overwrite_the_output() {
    // 付随出力は本出力の後に書かれるため、パスが同じだと成果物が壊れる。
    // しかも JSON は上書き前の寸法を報告するので、エージェントには検知できない
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_png(dir.path(), "in.png", &img);
    let same = dir.path().join("same.png");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            same.to_str().unwrap(),
            "--preview",
            same.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert!(!out.status.success());
    assert_eq!(json_stdout(&out)["error"]["code"], "SIDE_OUTPUT_CONFLICT");
    assert!(!same.exists(), "重い処理に入る前に弾くべき");
}

#[test]
fn preview_respects_the_overwrite_guard() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_png(dir.path(), "in.png", &img);
    let taken = dir.path().join("taken.png");
    std::fs::write(&taken, b"do not clobber me").unwrap();

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            dir.path().join("cut.png").to_str().unwrap(),
            "--preview",
            taken.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert!(!out.status.success());
    assert_eq!(json_stdout(&out)["error"]["code"], "OUTPUT_EXISTS");
    assert_eq!(
        std::fs::read(&taken).unwrap(),
        b"do not clobber me",
        "既存ファイルを壊してはいけない"
    );
}

#[test]
fn an_unknown_preview_extension_is_an_argument_error() {
    // --output は同じ状況でエラーにするので、こちらだけ黙って PNG にはしない
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_png(dir.path(), "in.png", &img);

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            dir.path().join("cut.png").to_str().unwrap(),
            "--preview",
            dir.path().join("p.gif").to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert!(!out.status.success());
    assert_eq!(json_stdout(&out)["error"]["code"], "UNKNOWN_OUTPUT_FORMAT");
}

#[test]
fn a_failing_preview_does_not_fail_the_command() {
    // プレビューは検証用の付随物。これを理由にエラーを返すと「成果物は
    // 書けているのにエラー」となり、エージェントは再実行して OUTPUT_EXISTS で
    // 二重に詰まる
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("cut.png");

    // 通常ファイルを親に持つパスは作れない
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"x").unwrap();
    let preview = blocker.join("p.png");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--preview",
            preview.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert!(out.status.success(), "成果物が書けているなら成功で返すべき");
    assert!(output.exists());
    let json = json_stdout(&out);
    assert!(json["preview"].is_null(), "書けなかったなら報告しない");
    assert!(
        has_warning(&json, "PREVIEW_FAILED"),
        "警告として伝えるべき: {}",
        json["warnings"]
    );
}

#[test]
fn separability_is_reported_as_null_rather_than_omitted() {
    // null になるのはエージェントが最も知りたい失敗ケース。キーごと消えると
    // 「値が無い」と「そもそも報告されていない」を区別できない
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_png(dir.path(), "in.png", &img);

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            dir.path().join("cut.png").to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    let json = json_stdout(&out);
    let mask = json["mask"].as_object().unwrap();
    // 同じ理由で halo_ratio / edge_width / contour_roughness /
    // rim_contamination もキーを消さない。0 と報告すると「縁が残っていない」
    // 「輪郭は滑らか」「縁は汚れていない」に見えてしまい、「そもそも測れて
    // いない」と区別できなくなる
    for key in [
        "separability",
        "halo_ratio",
        "edge_width",
        "contour_roughness",
        "rim_contamination",
    ] {
        assert!(mask.contains_key(key), "{key} のキーは常に存在すべき");
    }
}

#[test]
fn cutout_reports_the_edge_diagnostics() {
    // separability は境界の内側を測るため、前景の外側に残った背景色の縁を
    // 検出できない。縁そのものを測る値を別に返す
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        product: [40, 40, 45],
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            dir.path().join("cut.png").to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert!(out.status.success());
    let json = json_stdout(&out);
    let halo = json["mask"]["halo_ratio"]
        .as_f64()
        .expect("halo_ratio がない");
    let width = json["mask"]["edge_width"]
        .as_f64()
        .expect("edge_width がない");
    assert!(halo < 0.05, "既定の経路で縁が残っている: {halo}");
    assert!(width > 0.0, "境界の遷移幅が測れていない: {width}");
}

#[test]
fn no_refine_falls_back_to_the_old_boundary_handling() {
    // 逃げ道が実際に別の結果を出すこと。旧経路はマスクの形からアルファを作るため、
    // エッジ堤防が残す背景色の縁がそのまま不透明で残る
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        product: [40, 40, 45],
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let halo = |args: &[&str]| -> f64 {
        let mut cmd = kiri();
        cmd.args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            dir.path().join("cut.png").to_str().unwrap(),
            "--force",
            "--json",
        ]);
        cmd.args(args);
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)["mask"]["halo_ratio"].as_f64().unwrap()
    };

    let refined = halo(&[]);
    let legacy = halo(&["--no-refine"]);
    // 差の下限が 0.02 なのは、旧経路が残す縁そのものが薄くなったため。
    // 稜線の細線化で堤防が 1px になり、測地的オープニングも堤防の分を
    // 補うようになったので、背景色のまま不透明で残る画素は実測 3.0% しかない
    // （どちらも入る前は 33.9% だった）。それでも 0 ではない点が肝で、
    // 色から決め直す経路だけが 0 にできる
    assert!(
        legacy > refined + 0.02,
        "--no-refine で旧挙動に戻っていない: {legacy} vs {refined}"
    );
}

#[test]
fn batch_accepts_the_refine_key() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"defaults":{"refine":false},
             "items":[{"input":"a.png","output":"out.png"}]}"#,
    )
    .unwrap();

    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(json_stdout(&out)["succeeded"], 1);
}

/// matting の 3 つのスイッチが `settings` に出て、**実際に効いた**帯幅の
/// 下限も出ること。
///
/// `band_min_radius` は指定値からは読めない——輪郭が粗ければ粗さぶんだけ
/// 持ち上がる。`edge_threshold` の自動調整と同じで、**黙って変えた値は
/// 結果に出す**という約束の側にある。
#[test]
fn the_report_states_which_matting_took_effect() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");

    let settings = |extra: &[&str]| -> Value {
        let mut args = vec![
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--force",
            "--json",
        ];
        args.extend_from_slice(extra);
        let out = kiri().args(&args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)["settings"].clone()
    };

    let defaults = settings(&[]);
    assert_eq!(defaults["matting"], "guided");
    assert_eq!(defaults["smooth_contour"], 2.0);
    assert_eq!(defaults["reclassify"], true);
    assert!(
        defaults["band_min_radius"].as_u64().is_some(),
        "実際に効いた帯幅の下限が出ていない: {defaults}"
    );
    // **要求値と実効値を並べて出す。** `--smooth-contour` は長辺 1000px 換算
    // なので、指定値だけでは「実寸で何 px 均したか」を語らない
    assert!(
        defaults["smooth_radius_px"].as_u64().is_some(),
        "実際に効いた平滑化の半径が出ていない: {defaults}"
    );

    let plain = settings(&[
        "--matting",
        "projection",
        "--smooth-contour",
        "0",
        "--no-reclassify",
    ]);
    assert_eq!(plain["matting"], "projection");
    assert_eq!(plain["smooth_contour"], 0.0);
    assert_eq!(plain["reclassify"], false);

    // 帯そのものが無い経路では、帯幅の下限はキーごと出さない。
    // **0 と「帯が無い」を同じ形にしない**
    let legacy = settings(&["--no-refine"]);
    assert!(
        legacy.get("band_min_radius").is_none(),
        "--no-refine なのに帯幅の下限を名乗っている: {legacy}"
    );
    assert!(
        legacy.get("smooth_radius_px").is_none(),
        "--no-refine なのに平滑化の半径を名乗っている: {legacy}"
    );
}

/// `--smooth-contour` の上限が CLI と spec の両方で効くこと。
///
/// **要求値をそのまま結果に書き写していた。** 実効の半径は `RADIUS_CEILING`
/// （48px）で頭打ちになるので、100 と指定しても効くのはそこまでなのに
/// `settings.smooth_contour` には 100 が出ていた。「指定したのに効かない」が
/// 数値の上では見分けられない。入口で断り、実効値は別のキーで出す。
#[test]
fn an_out_of_range_smooth_contour_is_refused_everywhere() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--force",
            "--json",
            "--smooth-contour",
            "100",
        ])
        .output()
        .unwrap();
    let (code, message) = argument_error(&out);
    assert_eq!(code, "INVALID_ARGUMENT_VALUE");
    assert!(
        message.contains("16"),
        "上限を文面に出していない: {message}"
    );

    // spec も同じ関門を通ること。**CLI だけに置くと batch が素通りする**
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        serde_json::json!({
            "items": [{
                "input": input.to_str().unwrap(),
                "output": dir.path().join("b.png").to_str().unwrap(),
                "smooth_contour": 100.0,
            }]
        })
        .to_string(),
    )
    .unwrap();
    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json", "--force"])
        .output()
        .unwrap();
    let report = json_stdout(&out);
    let item = &report["results"][0];
    assert_eq!(
        item["status"], "error",
        "spec の上限越えが通っている: {report}"
    );
    assert!(
        item["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("16"),
        "上限を文面に出していない: {item}"
    );
}

/// 綴りを外した `matting` を黙って既定へ落とさないこと。
///
/// 数百点を回した後に仕上がりを見るまで気づけない種類の失敗になる。
///
/// **例は `closed_form` である。** `closed-form` が実在する値になったので、
/// 落とすべきものは「実在しない語」から「実在する値のありそうな綴り違い」へ
/// 変わった。区切りが `-` か `_` かはエージェントが最も取り違えるところで、
/// ここを既定へ落とすと **guided で切ったものを closed-form の結果として
/// 読む**ことになる。
#[test]
fn an_unknown_matting_is_refused_everywhere() {
    // CLI は clap が弾く（code の無い exit 2）
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_png(dir.path(), "a.png", &img);
    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            dir.path().join("o.png").to_str().unwrap(),
            "--matting",
            "closed_form",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success(), "未知の matting が通っている");

    // spec は自前の関門を通す
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"items":[{"input":"a.png","output":"b.png","matting":"closed_form"}]}"#,
    )
    .unwrap();
    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let json = json_stdout(&out);
    assert_eq!(json["results"][0]["error"]["code"], "SPEC_INVALID");
}

/// `closed-form` が CLI と spec の両方から届き、`settings` がそれを名乗ること。
///
/// **名乗りを固定するのが目的である。** 帯をどう解いたかは JSON からしか
/// 分からないので、ここが `guided` を返していると「指定したのに効いていない」
/// と「指定が効いて結果が同じ」が区別できなくなる。
#[test]
fn closed_form_matting_arrives_from_both_entrances() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    let input = write_png(dir.path(), "a.png", &img);

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            dir.path().join("o.png").to_str().unwrap(),
            "--matting",
            "closed-form",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(json_stdout(&out)["settings"]["matting"], "closed-form");

    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"defaults":{"matting":"closed-form"},
             "items":[{"input":"a.png","output":"out.png"}]}"#,
    )
    .unwrap();
    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json = json_stdout(&out);
    assert_eq!(json["succeeded"], 1);
    assert_eq!(
        json["results"][0]["result"]["settings"]["matting"],
        "closed-form"
    );
}

/// spec が matting の 3 つを受けること。
#[test]
fn batch_accepts_the_matting_keys() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"defaults":{"matting":"projection","smooth_contour":0,"reclassify":false},
             "items":[{"input":"a.png","output":"out.png"}]}"#,
    )
    .unwrap();

    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json = json_stdout(&out);
    assert_eq!(json["succeeded"], 1);
    let settings = &json["results"][0]["result"]["settings"];
    assert_eq!(settings["matting"], "projection");
    assert_eq!(settings["smooth_contour"], 0.0);
    assert_eq!(settings["reclassify"], false);
}

/// spec が `segment` と `model_path` を受けること。
///
/// **モデルは要らない。** ここで確かめるのは spec の入口が 2 つのキーを
/// 受け取って `settings` へ流すところまでで、`off` なら推論の経路は
/// 1 行も走らない（走らせる側は tests/segment.rs が受け持つ）。
#[test]
fn batch_accepts_the_segment_keys() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"defaults":{"segment":"off"},
             "items":[{"input":"a.png","output":"out.png"}]}"#,
    )
    .unwrap();

    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json = json_stdout(&out);
    assert_eq!(json["succeeded"], 1);
    let settings = &json["results"][0]["result"]["settings"];
    assert_eq!(settings["segment"], "off");
    assert_eq!(settings["segment_ran"], false);
}

/// spec の `segment` は綴りを検査する。**未知の値を既定へ落とさない。**
///
/// 落とすと、その項目だけ黙ってモデル無しで処理され、数百点を回した後に
/// 仕上がりを見るまで気づけない（`matting` と同じ理由）。
#[test]
fn an_unknown_segment_value_is_refused() {
    let dir = fixture_dir();
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"items":[{"input":"a.png","output":"b.png","segment":"isnet2"}]}"#,
    )
    .unwrap();
    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let json = json_stdout(&out);
    assert_eq!(json["results"][0]["error"]["code"], "SPEC_INVALID");
}

/// spec の綴り違いに候補を返すこと（`refine` と同じ関門）。
#[test]
fn a_misspelled_matting_key_suggests_the_right_one() {
    let dir = fixture_dir();
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"items":[{"input":"a.png","output":"b.png","smooth_contur":1}]}"#,
    )
    .unwrap();

    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let json = json_stdout(&out);
    assert_eq!(json["error"]["code"], "SPEC_UNKNOWN_FIELD");
    assert!(
        json["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("smooth_contour"),
        "候補に smooth_contour が出ていない: {}",
        json["error"]["hint"]
    );
}

#[test]
fn a_misspelled_refine_key_suggests_the_right_one() {
    let dir = fixture_dir();
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"items":[{"input":"a.png","output":"b.png","refien":false}]}"#,
    )
    .unwrap();

    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let json = json_stdout(&out);
    assert_eq!(json["error"]["code"], "SPEC_UNKNOWN_FIELD");
    assert!(
        json["error"]["hint"].as_str().unwrap().contains("refine"),
        "候補に refine が出ていない: {}",
        json["error"]["hint"]
    );
}

/// spec が影の 5 つのキーを受けること。
#[test]
fn batch_accepts_the_shadow_keys() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r##"{"defaults":{"canvas":"1000","shadow":"synth","shadow_offset":[6,20],
                         "shadow_blur":4,"shadow_color":"#204060","shadow_opacity":0.4},
             "items":[{"input":"a.png","output":"out.png"}]}"##,
    )
    .unwrap();

    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json = json_stdout(&out);
    assert_eq!(json["succeeded"], 1);
    let result = &json["results"][0]["result"];
    assert_eq!(result["settings"]["shadow"], "synth");
    assert_eq!(result["shadow"]["offset"], serde_json::json!([6, 20]));
    assert_eq!(
        result["shadow"]["blur"].as_f64().unwrap(),
        round4(kiri::transform::shadow::effective_sigma(4.0))
    );
    assert_eq!(result["shadow"]["color"], "#204060");
    assert_eq!(result["shadow"]["opacity"], 0.4);
}

/// 影のキーの綴り違いも候補を返す。
///
/// `shadow_tolerance`（実写の影を消す側）と綴りが近いので、黙って無視されると
/// 「消す側を指定したつもりが足す側だった」の取り違えが残る。
#[test]
fn a_misspelled_shadow_offset_key_suggests_the_right_one() {
    let dir = fixture_dir();
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"items":[{"input":"a.png","output":"b.png","shadow_ofset":[0,12]}]}"#,
    )
    .unwrap();

    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let json = json_stdout(&out);
    assert_eq!(json["error"]["code"], "SPEC_UNKNOWN_FIELD");
    assert!(
        json["error"]["hint"]
            .as_str()
            .unwrap()
            .contains("shadow_offset"),
        "候補に shadow_offset が出ていない: {}",
        json["error"]["hint"]
    );
}

/// spec でも範囲外の影の設定は断る（CLI と同じ関門）。
#[test]
fn an_out_of_range_shadow_opacity_is_refused_in_a_spec_too() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"items":[{"input":"a.png","output":"out.png","shadow":"synth","shadow_opacity":1.5}]}"#,
    )
    .unwrap();

    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let json = json_stdout(&out);
    assert_eq!(json["results"][0]["error"]["code"], "INVALID_SETTING");
}
