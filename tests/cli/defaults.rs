//! 既定値の重複

use super::*;

/// CLI の既定値とライブラリの既定値が食い違っていないこと。
///
/// 同じ数字が clap の `default_value_t`、`CutoutOptions::default()`、そして
/// batch の `unwrap_or` の 3 箇所に書かれている。片方だけ動かしても
/// コンパイルは通り、テストも「その値でたまたま通る」ので誰も気づかない。
/// ここでは CLI とライブラリを突き合わせる。batch の `to_cutout_args` は非公開で
/// ここからは触れないので、同じモジュール内のユニットテストで押さえている。
#[test]
fn the_cli_defaults_match_the_library_defaults() {
    use clap::Parser;
    use kiri::cli::{Cli, Command as CliCommand};
    use kiri::cutout::CutoutOptions;

    let cli = Cli::parse_from(["kiri", "cutout", "in.png", "-o", "out.png"]);
    let CliCommand::Cutout(args) = cli.command else {
        panic!("cutout として解釈されていない");
    };
    let defaults = CutoutOptions::default();

    assert_eq!(args.tolerance, defaults.tolerance, "--tolerance の既定値");
    assert_eq!(args.border, defaults.border, "--border の既定値");
    assert_eq!(args.cleanup, defaults.cleanup, "--cleanup の既定値");
    assert_eq!(args.feather, defaults.feather, "--feather の既定値");
    // --edge-threshold だけは「既定値」がここに無い。CLI もライブラリも
    // 未指定を None のまま持ち回り、DEFAULT_EDGE_THRESHOLD を起点にした
    // 自動調整へ渡すためである。両者が None であることは
    // 「未指定と 8 の明示を区別する」という約束そのものなので、ここで固定する
    assert_eq!(
        args.edge_threshold, None,
        "--edge-threshold の未指定が None のまま渡っていない"
    );
    assert_eq!(
        defaults.edge_threshold, None,
        "CutoutOptions の edge_threshold が未指定でなくなっている"
    );
    assert_eq!(
        args.step_tolerance, defaults.step_tolerance,
        "--step-tolerance の既定値"
    );
    assert_eq!(
        args.shadow_tolerance, defaults.shadow_tolerance,
        "--shadow-tolerance の既定値"
    );
    assert_eq!(args.seal, defaults.seal, "--seal の既定値");
    assert_eq!(!args.no_despill, defaults.despill, "デスピルの既定");
    assert_eq!(!args.no_refine, defaults.refine, "アルファ再推定の既定");
    // 色変換だけ既定値の持ち主が CutoutOptions ではなく LoadOptions になる。
    // 読み込み側の設定なので、切り抜きの設定に混ぜるとかえって追えない
    assert_eq!(
        !args.color.no_color_convert,
        kiri::image_io::LoadOptions::default().convert_color,
        "--no-color-convert の既定値"
    );
}

/// `--quality` / `--effort` の既定値が、実装側の 3 箇所で 1 つの定数に揃っていること。
///
/// 上の `the_cli_defaults_match_the_library_defaults` は `CutoutOptions` を通る
/// つまみしか見ていない。出力側の 2 つは `OutputOpts` にあって、同じ数が
/// clap の `default_value_t` / `SaveOptions::default()` / batch spec の
/// `unwrap_or` の 3 箇所に手書きされていた。**ここは前 2 者を突き合わせ、
/// 3 つ目は `the_spec_defaults_for_the_quality_match_the_cli` が外から押さえる。**
#[test]
fn the_cli_defaults_for_the_output_match_the_library_defaults() {
    use clap::Parser;
    use kiri::cli::{Cli, Command as CliCommand};
    use kiri::image_io::{DEFAULT_EFFORT, DEFAULT_QUALITY, SaveOptions};

    let cli = Cli::parse_from(["kiri", "convert", "in.png", "-o", "out.avif"]);
    let CliCommand::Convert(args) = cli.command else {
        panic!("convert として解釈されていない");
    };
    let defaults = SaveOptions::default();

    assert_eq!(args.out.quality, DEFAULT_QUALITY, "--quality の既定値");
    assert_eq!(
        defaults.quality, DEFAULT_QUALITY,
        "SaveOptions が定数を引いていない"
    );
    assert_eq!(args.out.effort, DEFAULT_EFFORT, "--effort の既定値");
    assert_eq!(
        defaults.effort, DEFAULT_EFFORT,
        "SaveOptions が定数を引いていない"
    );
}

/// spec を通した品質の既定値が、CLI の既定値と食い違わないこと。
///
/// `the_spec_defaults_for_the_reflection_match_the_cli`（Phase 25）と同じ形の
/// 突き合わせを quality にも置く。**spec は clap を通らない**ので、
/// `commands/batch.rs` の `unwrap_or` だけが取り残されてもコンパイルは通る。
/// JPEG を選ぶのは、PNG が品質を持たず `quality_used` が null になるため。
#[test]
fn the_spec_defaults_for_the_quality_match_the_cli() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "a.png", &img);

    let cli = cutout_on_canvas(dir.path(), &input, "cli.jpg", &["--canvas", "1000"]);
    let spec = write_spec(
        dir.path(),
        r#"{"items":[{"input":"a.png","output":"spec.jpg","canvas":"1000"}]}"#,
    );
    let out = run_batch(&spec, &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        json_stdout(&out)["results"][0]["result"]["outputs"][0]["quality_used"],
        cli["outputs"][0]["quality_used"],
        "spec の既定値が CLI と食い違っている"
    );
}

/// `--help` が語る既定値が `DEFAULT_EDGE_THRESHOLD` と食い違っていないこと。
///
/// `--edge-threshold` の既定値は clap の `default_value_t` に無く、ヘルプの
/// 文言としてしか現れない。**AI エージェントは `--help` を読んで判断する**ので、
/// 定数を動かしてヘルプが取り残されると「指定しなくても 8 が効く」という
/// 誤った前提のまま使われる。上のテストが拾えない唯一の抜け道がここにある。
#[test]
fn the_help_text_quotes_the_real_default_edge_threshold() {
    use clap::CommandFactory;
    use kiri::cli::Cli;

    let help = Cli::command()
        .find_subcommand_mut("cutout")
        .expect("cutout サブコマンドが無い")
        .render_long_help()
        .to_string();
    let expected = format!("既定 {:.0}", kiri::cutout::DEFAULT_EDGE_THRESHOLD);
    assert!(
        help.contains(&expected),
        "--help が「{expected}」を語っていない:\n{help}"
    );
}

#[test]
fn batch_accepts_the_new_fill_keys() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        shadow: true,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"defaults":{"step_tolerance":3.0,"shadow_tolerance":20.0,"seal":2},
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

#[test]
fn a_misspelled_shadow_tolerance_key_suggests_the_right_one() {
    let dir = fixture_dir();
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"items":[{"input":"a.png","output":"b.png","shadow_tolerence":20}]}"#,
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
            .contains("shadow_tolerance"),
        "候補に shadow_tolerance が出ていない: {}",
        json["error"]["hint"]
    );
}

/// 効いた設定が結果の JSON に載ること。
///
/// 結果が期待と違ったとき、エージェントがまず知りたいのは「自分の指定が
/// 効いたのか、既定のまま走ったのか」である。画像を開いても分からないし、
/// バッチでは defaults と item の継承が絡むので、結果側に答えが要る。
#[test]
fn the_report_states_the_settings_that_took_effect() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 80,
        height: 80,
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
    assert_eq!(defaults["tolerance"], 12.0);
    assert_eq!(defaults["edge_threshold"], 8.0);
    assert_eq!(defaults["step_tolerance"], 2.2);
    assert_eq!(defaults["shadow_tolerance"], 35.0);
    assert_eq!(defaults["seal"], 1);
    assert_eq!(defaults["cleanup"], 2);
    assert_eq!(defaults["feather"], 1);
    assert_eq!(defaults["despill"], true);
    assert_eq!(defaults["refine"], true);

    let tuned = settings(&[
        "--step-tolerance",
        "3.5",
        "--shadow-tolerance",
        "0",
        "--seal",
        "2",
        "--no-refine",
    ]);
    assert_eq!(tuned["step_tolerance"], 3.5);
    assert_eq!(tuned["shadow_tolerance"], 0.0);
    assert_eq!(tuned["seal"], 2);
    assert_eq!(tuned["refine"], false);
}

/// バッチの spec でも「未指定」と「8 を明示」が区別されること。
///
/// spec は clap を通らない経路なので、既定値で埋める実装が残っていると
/// 自動調整が働かない。数百点を回した後で気づくのでは遅い。
#[test]
fn a_batch_spec_distinguishes_an_unset_dam_from_an_explicit_one() {
    let dir = fixture_dir();
    write_png(dir.path(), "a.png", &woven_background_image(240, 240));
    let spec = dir.path().join("spec.json");

    let run = |body: &str| -> Value {
        std::fs::write(&spec, body).unwrap();
        let out = kiri()
            .args(["batch", spec.to_str().unwrap(), "--json", "--force"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)["results"][0]["result"].clone()
    };

    let auto = run(r#"{"items":[{"input":"a.png","output":"auto.png"}]}"#);
    assert!(
        auto["settings"]["edge_threshold"].as_f64().unwrap() > 8.0,
        "spec で未指定なのに自動調整が働いていない: {}",
        auto["settings"]
    );

    let pinned =
        run(r#"{"defaults":{"edge_threshold":8.0},"items":[{"input":"a.png","output":"p.png"}]}"#);
    assert_eq!(
        pinned["settings"]["edge_threshold"], 8.0,
        "spec の明示指定に割り込んでいる"
    );
}

/// 範囲外の数値は受け取る前に断ること。
///
/// 負値や nan は比較が常に偽になるだけなので、通してしまうと「指定したのに
/// 効かない」という形で黙って無視される。エージェントは結果の JSON を見て
/// 判断するので、無視されたことに気づく手がかりが無い。
#[test]
fn out_of_range_numeric_options_are_rejected() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 60,
        height: 60,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    for bad in [
        "--tolerance=-1",
        "--step-tolerance=-0.5",
        "--shadow-tolerance=nan",
        "--edge-threshold=inf",
        // 半径に比例して走査量が増えるので、二桁の指定は事故しかない
        "--seal=400",
        // 長辺 1000px 換算の半径。上限を超えると商品そのものが
        // 「孤立ノイズ」になり、消す道具ではなく全消しの道具になる
        "--cleanup=65",
        "--cleanup=4294967295",
    ] {
        let out = kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                dir.path().join("out.png").to_str().unwrap(),
                "--force",
                bad,
            ])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{bad} が受け付けられてしまった");
    }
}

/// バッチの spec も同じ約束で弾くこと。clap を通らない経路なので別立てで見る。
#[test]
fn an_out_of_range_setting_in_a_batch_spec_is_rejected() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 60,
        height: 60,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    for defaults in [
        r#"{"step_tolerance":-1.0}"#,
        r#"{"seal":400}"#,
        // 上限を超えた cleanup。clap 側と同じ関門を spec にも掛ける
        r#"{"cleanup":65}"#,
        r#"{"cleanup":4294967295}"#,
    ] {
        let spec = dir.path().join("spec.json");
        std::fs::write(
            &spec,
            format!(
                r#"{{"defaults":{defaults},"items":[{{"input":"a.png","output":"out.png"}}]}}"#
            ),
        )
        .unwrap();

        let out = kiri()
            .args(["batch", spec.to_str().unwrap(), "--json", "--force"])
            .output()
            .unwrap();
        let json = json_stdout(&out);
        assert_eq!(
            json["results"][0]["error"]["code"], "INVALID_SETTING",
            "spec の {defaults} が弾かれていない: {json}"
        );
    }
}

/// 落ち影が既定で消えること。CLI から通しで確かめる。
#[test]
fn cutout_removes_a_cast_shadow_by_default() {
    let dir = fixture_dir();
    // 落ち影の裾は商品の大きさに比例するので、小さすぎる画像では
    // 消えても消えなくても前景比率がほとんど動かない
    let img = product_image(&ProductSpec {
        width: 600,
        height: 600,
        shadow: true,
        ..Default::default()
    });
    let input = write_png(dir.path(), "shadow.png", &img);
    let plain = write_png(
        dir.path(),
        "plain.png",
        &product_image(&ProductSpec {
            width: 600,
            height: 600,
            ..Default::default()
        }),
    );

    let ratio = |src: &Path, extra: &[&str]| -> f64 {
        let output = dir.path().join(format!(
            "out-{}{}.png",
            src.file_stem().unwrap().to_str().unwrap(),
            extra.join("")
        ));
        let mut args = vec![
            "cutout",
            src.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--json",
        ];
        args.extend_from_slice(extra);
        let out = kiri().args(&args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)["mask"]["foreground_ratio"]
            .as_f64()
            .unwrap()
    };

    // 影が残ると前景比率がその分だけ膨らむ。判定は絶対値の差ではなく
    // 「影を置かなかった場合」との距離で見る。600px では影の裾が前景比率を
    // 0.005 しか動かさないので、固定のマージンでは実測との差が薄すぎて、
    // 影の消え方が少し変わっただけで落ちたり通ったりしてしまう
    let removed = ratio(&input, &[]);
    let kept = ratio(&input, &["--shadow-tolerance", "0"]);
    let none = ratio(&plain, &[]);
    assert!(
        (removed - none).abs() < (kept - none) * 0.5,
        "既定で影が消えていない: 影あり {removed} / 影判定なし {kept} / 影なし {none}"
    );
}
