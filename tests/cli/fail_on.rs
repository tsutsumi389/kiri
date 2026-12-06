//! --fail-on / exit 5

use super::schema::published_docs;
use super::*;

/// 前景の無い素材。**測れない指標を作るためだけに要る。**
///
/// `separability` / `halo_ratio` / `edge_width` / `contour_roughness` /
/// `rim_contamination` の 5 つは、測る境界が 1 本も無ければ `null` になる。
/// 商品を描いた素材ではその状態を作れない。
fn featureless_scene() -> image::RgbaImage {
    image::RgbaImage::from_pixel(200, 200, image::Rgba([250, 250, 249, 255]))
}

/// `cutout --dry-run --json` を走らせ、終了コードと結果 JSON を返す。
///
/// **`--dry-run` で回す。** 合否は書き出しの前に決まる値（`mask`）だけから
/// 出るので、ファイルを書く必要が無い。
fn cutout_gated(input: &Path, output: &Path, extra: &[&str]) -> (i32, Value) {
    let mut args = vec![
        "cutout",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
    ];
    args.extend_from_slice(extra);
    let out = kiri().args(&args).output().unwrap();
    (out.status.code().unwrap(), json_stdout(&out))
}

/// `--fail-on` の指標の実測値。`mask.*` に無ければ `quality.*` から読む
/// （キーが無い `quality.output_scale` は null として返る）。
fn metric_value<'a>(v: &'a Value, metric: &str) -> &'a Value {
    if v["mask"].get(metric).is_some() {
        &v["mask"][metric]
    } else {
        &v["quality"][metric]
    }
}

/// 値が `mask.*` の外にある指標か。素材の出来（`quality.*`）と、batch の `set` の中で
/// しか測れないセットの色差（`match_color_delta_e`）がそうである。**単発の cutout では
/// 測れないことがある**ので、`mask.*` を総当たりする検査はこれらを別に扱う
/// （色差の両側は `tests/match_color.rs` が batch で確かめる）。
fn metric_is_quality(metric: &str) -> bool {
    metric == "match_color_delta_e"
        || kiri::compliance::Metric::ALL
            .into_iter()
            .any(|m| m.as_str() == metric && m.is_quality())
}

/// `compliance.checks[]` から 1 つの指標の判定を引く。
fn check_of<'a>(v: &'a Value, name: &str) -> &'a Value {
    v["compliance"]["checks"]
        .as_array()
        .unwrap_or_else(|| panic!("checks が配列ではない: {v}"))
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("{name} の判定が無い: {v}"))
}

/// 外周まで商品が伸びた素材。**`touches_edge` を true にするためだけに要る。**
///
/// 全面を商品にすると外周サンプルまで商品色になり、背景推定そのものが成立しない
/// （`cutout_flags_a_product_running_off_the_frame` と同じ作り）。
fn cropped_scene() -> image::RgbaImage {
    let mut img = image::RgbaImage::from_pixel(120, 120, image::Rgba([250, 250, 249, 255]));
    for y in 70..120 {
        for x in 40..80 {
            img.put_pixel(x, y, image::Rgba([40, 40, 40, 255]));
        }
    }
    img
}

/// 受け入れ基準 (a)。**各指標 × しきい値 → exit code の対応表。**
///
/// 7 指標それぞれを「触れる」「触れない」の 2 通りで回す。数値のしきい値は実測値
/// そのものから組む——`halo_ratio>=<実測>` は必ず触れ、`halo_ratio<<実測>` は
/// 必ず触れない。**定数を書き写さない**ので、較正で指標の出方が動いても
/// この表は意味を保つ。
///
/// **真偽の指標だけは素材のほうを取り替える。** 裸のトークンは向きを持たない
/// （「外周に接していたら不合格」の 1 通りしか書けない）ので、接している素材と
/// 接していない素材の 2 枚で 2 通りを作る。向きを書けるようにすると
/// 「接していないことを咎める」指定が書けてしまい、良い画像が落ちる。
#[test]
fn every_metric_maps_a_threshold_to_an_exit_code() {
    let dir = fixture_dir();
    let input = write_jpeg(
        dir.path(),
        "product.jpg",
        &product_image(&ProductSpec::default()),
    );
    let cropped = write_png(dir.path(), "cropped.png", &cropped_scene());
    let output = dir.path().join("out.png");

    let (code, base) = cutout_gated(&input, &output, &[]);
    assert_eq!(code, 0, "素材そのものが通らない: {base}");

    for metric in kiri::compliance::FAIL_ON_METRICS {
        let measured = metric_value(&base, metric);
        // **素材の出来（`quality.*`）は合成画像では測れないものがある。**
        // `output_scale` はキャンバスを使った実行にしか出ず、ここで測れなかった
        // 指標の「測れない → unmeasurable」は次の検査が見る。測れたものは
        // `mask.*` と同じ表で回す
        if metric_is_quality(metric) && measured.is_null() {
            continue;
        }
        let (touching, clear) = match measured {
            Value::Bool(false) => {
                let (code, v) = cutout_gated(&input, &output, &["--fail-on", metric]);
                assert_eq!(code, 0, "接していない素材が {metric} で落ちた: {v}");
                assert_eq!(check_of(&v, metric)["status"], "pass");

                let (code, v) = cutout_gated(&cropped, &output, &["--fail-on", metric]);
                assert_eq!(code, 5, "接している素材が {metric} で落ちない: {v}");
                assert_eq!(check_of(&v, metric)["status"], "fail");
                // **明示でも code を名乗る。** 同じ失敗が書き方によって
                // `checks[].code` で拾えたり拾えなかったりしない
                assert_eq!(check_of(&v, metric)["code"], "SUBJECT_TOUCHES_EDGE");
                continue;
            }
            Value::Bool(true) => panic!("{metric} の前提が崩れている: {}", base["mask"]),
            // 実測が 0 なら「0 未満」は発火しえない門として断られるので、
            // 触れない側は「0 を超えたら」で書く（どちらも落ちない条件である）
            Value::Number(n) => {
                let x = n.as_f64().unwrap();
                let clear = if x > 0.0 {
                    format!("{metric}<{x}")
                } else {
                    format!("{metric}>0")
                };
                (format!("{metric}>={x}"), clear)
            }
            other => panic!("{metric} が測れていない: {other}"),
        };

        let (code, v) = cutout_gated(&input, &output, &["--fail-on", &touching]);
        assert_eq!(code, 5, "{touching} が落ちない: {v}");
        assert_eq!(check_of(&v, metric)["status"], "fail", "{touching}");
        assert_eq!(v["compliance"]["passed"], Value::Bool(false), "{touching}");
        assert_eq!(
            v["compliance"]["code"], "QUALITY_GATE_FAILED",
            "不合格は code を名乗る: {touching}"
        );

        let (code, v) = cutout_gated(&input, &output, &["--fail-on", &clear]);
        assert_eq!(code, 0, "{clear} が落ちた: {v}");
        assert_eq!(check_of(&v, metric)["status"], "pass", "{clear}");
        assert_eq!(v["compliance"]["passed"], Value::Bool(true), "{clear}");
        assert!(
            v["compliance"]["code"].is_null(),
            "合格で code を名乗っている: {v}"
        );
    }
}

/// 受け入れ基準 (a) の 3 通り目。**測れなかったものは合格にしない。**
///
/// `separability` の null は「前景が無い」、`halo_ratio` の null は「測る境界が
/// 無い」である。0 と報告するのと同じで、黙って通すと最も知りたい失敗が
/// 合格として返る。**`fail` とは別の名前で名乗る**——次の一手が違う
/// （測れなかったのは素材か指示の問題で、しきい値をいじっても動かない）。
#[test]
fn an_unmeasurable_metric_is_rejected_under_its_own_name() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "flat.png", &featureless_scene());
    let output = dir.path().join("out.png");

    let (_, base) = cutout_gated(&input, &output, &[]);
    let nullable: Vec<&str> = kiri::compliance::FAIL_ON_METRICS
        .into_iter()
        .filter(|m| metric_value(&base, m).is_null())
        .collect();
    let in_mask = nullable.iter().filter(|m| !metric_is_quality(m)).count();
    assert_eq!(
        in_mask, 5,
        "測れない指標が 5 つ揃っていない: {}",
        base["mask"]
    );
    // 素材の出来も、エッジの無い素材では測れない（null）。同じ規約で落ちる
    for metric in [
        "edge_spread",
        "blurred_share",
        "effective_ratio",
        "output_scale",
    ] {
        assert!(nullable.contains(&metric), "{metric}: {}", base["quality"]);
    }

    for metric in nullable {
        // dB は 0 以下の値域なので、値域の中のしきい値で書く
        let spec = if metric == "high_band_db" {
            format!("{metric}>-50")
        } else {
            format!("{metric}>0.5")
        };
        let (code, v) = cutout_gated(&input, &output, &["--fail-on", &spec]);
        assert_eq!(code, 5, "{spec} が通ってしまった: {v}");
        let check = check_of(&v, metric);
        assert_eq!(check["status"], "unmeasurable", "{spec}");
        assert!(check["actual"].is_null(), "{spec}");
        // 頼んだ条件は残す。測れたかどうかに関わらず事実である
        assert_eq!(check["operator"], "gt", "{spec}");
    }
}

/// 受け入れ基準 (b)。**`--fail-on` を指定しない実行は 1 バイトも変わらない。**
///
/// 既存のテストを 1 本も書き換えずに通すことが第一の証拠だが、それは
/// 「変わっていない」を直接は言わない。ここでは同じ実行の結果 JSON を
/// `compliance` ごと突き合わせる——所要時間だけが実行ごとに動くので落とす。
#[test]
fn no_fail_on_means_no_compliance_block_and_no_new_exit_code() {
    let dir = fixture_dir();
    let input = write_jpeg(
        dir.path(),
        "product.jpg",
        &product_image(&ProductSpec::default()),
    );
    let output = dir.path().join("out.png");

    let (code, plain) = cutout_gated(&input, &output, &[]);
    assert_eq!(code, 0);
    assert!(
        plain.get("compliance").is_none(),
        "--fail-on 無しで compliance が現れた: {plain}"
    );

    let (code, gated) = cutout_gated(&input, &output, &["--fail-on", "foreground_ratio>0.99"]);
    assert_eq!(code, 0);

    let strip = |v: &Value| {
        let mut o = v.as_object().unwrap().clone();
        o.remove("compliance");
        o.remove("elapsed_ms");
        Value::Object(o)
    };
    assert_eq!(
        strip(&plain),
        strip(&gated),
        "--fail-on が結果の他の部分を動かしている"
    );
}

/// 受け入れ基準 (b) の裏。**exit 5 でも結果 JSON は通常どおり全部返る。**
///
/// 処理は成功していて成果物も存在する。`ErrorReport` へ差し替えると
/// 「何が不合格だったか」も「何が書かれたか」も追えなくなる——batch が
/// 数百枚書いた後に `BatchReport` を捨てていた Phase 20 の失敗と同じ形である。
#[test]
fn a_rejected_cutout_still_returns_the_whole_result_json() {
    let dir = fixture_dir();
    let input = write_jpeg(
        dir.path(),
        "product.jpg",
        &product_image(&ProductSpec::default()),
    );
    let written = dir.path().join("out.png");

    // **本当に書かせる。** dry-run では「成果物がある」ことを確かめられない
    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            written.to_str().unwrap(),
            "--json",
            "--fail-on",
            "foreground_ratio>=0.0",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(5));
    let v = json_stdout(&out);

    assert!(
        v.get("error").is_none(),
        "エラー本体に差し替わっている: {v}"
    );
    assert_eq!(v["schema_version"], 2);
    assert!(!v["outputs"].as_array().unwrap().is_empty(), "{v}");
    assert!(!v["mask"]["foreground_ratio"].is_null(), "{v}");
    assert!(!v["background"]["uniformity"].is_null(), "{v}");
    assert!(written.is_file(), "成果物が書かれていない");
    assert_eq!(
        v["outputs"][0]["bytes"].as_u64().unwrap(),
        std::fs::metadata(&written).unwrap().len(),
        "報告したバイト数と実ファイルが食い違う"
    );
}

/// `default` と明示が同じ指標に当たったら**明示が勝つ。**
///
/// 利用者が書いた値のほうが強い、という `--optimize` の規約と同じ。同じ指標を
/// 2 通りに測って 2 つの答えを持たせない。
#[test]
fn an_explicit_threshold_beats_the_default_for_the_same_metric() {
    let dir = fixture_dir();
    let input = write_jpeg(
        dir.path(),
        "product.jpg",
        &product_image(&ProductSpec::default()),
    );
    let output = dir.path().join("out.png");

    let (code, v) = cutout_gated(&input, &output, &["--fail-on", "default,halo_ratio>=0.0"]);
    assert_eq!(code, 5, "明示のほうが厳しいのに通った: {v}");

    let halo: Vec<&Value> = v["compliance"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["name"] == "halo_ratio")
        .collect();
    assert_eq!(halo.len(), 1, "同じ指標が 2 度出ている: {v}");
    assert_eq!(halo[0]["threshold"], 0.0);
    assert_eq!(halo[0]["status"], "fail");
    // `default` の他の指標はそのまま残る
    assert!(
        v["compliance"]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["code"] == "NOT_SEPARABLE"),
        "{v}"
    );
}

/// `checks[]` の並びは決定的である。
///
/// 指定の順にも `HashMap` の順にも依らない。並びが動くと、結果の差分で
/// 品質を見張れなくなる。
#[test]
fn the_compliance_checks_are_in_a_deterministic_order() {
    let dir = fixture_dir();
    let input = write_jpeg(
        dir.path(),
        "product.jpg",
        &product_image(&ProductSpec::default()),
    );
    let output = dir.path().join("out.png");

    let names = |v: &Value| -> Vec<String> {
        v["compliance"]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap().to_string())
            .collect()
    };

    // 指定の順を逆にしても同じ並びになる
    let (_, a) = cutout_gated(
        &input,
        &output,
        &["--fail-on", "touches_edge,foreground_ratio>0.99"],
    );
    let (_, b) = cutout_gated(
        &input,
        &output,
        &["--fail-on", "foreground_ratio>0.99,touches_edge"],
    );
    assert_eq!(names(&a), names(&b));
    assert_eq!(names(&a), vec!["foreground_ratio", "touches_edge"]);

    // 2 回走らせても同じ
    let (_, first) = cutout_gated(&input, &output, &["--fail-on", "default"]);
    let (_, second) = cutout_gated(&input, &output, &["--fail-on", "default"]);
    assert_eq!(first["compliance"], second["compliance"]);
    // 並びは FAIL_ON_METRICS の順で、指標ごとにまとまっている
    let order: Vec<usize> = names(&first)
        .iter()
        .map(|n| {
            kiri::compliance::FAIL_ON_METRICS
                .iter()
                .position(|m| m == n)
                .unwrap()
        })
        .collect();
    assert!(order.windows(2).all(|w| w[0] <= w[1]), "{order:?}");
}

/// `--fail-on` が受ける指標と、schema が配る `mask.*` と `quality.*` の数値は
/// **過不足なく一致する。**
///
/// `quality.*` のうち数値でない 2 つ（`measured_on` は綴り、`edge_count` は
/// 測った本数で、しきい値を置く値ではない）だけは指標にしない。
///
/// 片方に足してもう片方を忘れる、を構造的に防ぐ。忘れると「JSON に出ている
/// 値の名前を書いたのに指標ではないと断られる」という、綴りを疑いようのない
/// 失敗になる。
#[test]
fn the_fail_on_metrics_are_exactly_the_published_mask_fields() {
    let mut published: Vec<String> = fields_of(&schema_json())
        .into_iter()
        .filter_map(|f| f["path"].as_str().map(str::to_string))
        .filter_map(|p| {
            p.strip_prefix("mask.")
                .or_else(|| p.strip_prefix("quality."))
                .map(str::to_string)
        })
        .filter(|p| p != "measured_on" && p != "edge_count")
        .collect();
    // **セットの色差だけは `mask.*` でも `quality.*` でもない。** batch の項目の
    // `match_color.delta_e_after` を読む指標で、葉の名前（`delta_e_after`）では
    // 何の色差か分からないので、ブロックの名前を冠した綴りにしてある
    assert!(
        fields_of(&schema_json())
            .iter()
            .any(|f| f["path"] == "results[].result.match_color.delta_e_after"),
        "match_color_delta_e が読む項目が fields に無い"
    );
    published.push("match_color_delta_e".to_string());
    let mut ours: Vec<String> = kiri::compliance::FAIL_ON_METRICS
        .into_iter()
        .map(str::to_string)
        .collect();
    published.sort();
    ours.sort();
    assert_eq!(ours, published);
}

/// `--fail-on default` の集合は `FATAL_CODES` ∪ `QUALITY_CODES` と一致する。
///
/// どちらかへ code を足したときにここが落ちる。別の集合を新しく定義すると、
/// **`--optimize` が「きれい」と言った結果を `--fail-on default` が落とす**
/// という食い違いが起こりうる。
#[test]
fn the_default_gate_is_exactly_the_fatal_and_quality_codes() {
    let dir = fixture_dir();
    let input = write_jpeg(
        dir.path(),
        "product.jpg",
        &product_image(&ProductSpec::default()),
    );
    let output = dir.path().join("out.png");
    let (_, v) = cutout_gated(&input, &output, &["--fail-on", "default"]);

    let mut seen: Vec<String> = v["compliance"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap().to_string())
        .collect();
    let mut want: Vec<String> = kiri::cutout::optimize::FATAL_CODES
        .iter()
        .chain(kiri::cutout::optimize::QUALITY_CODES.iter())
        .map(|c| c.as_str().to_string())
        .collect();
    seen.sort();
    want.sort();
    assert_eq!(seen, want);
}

/// CLI 側の書式違いは clap が断る。**code は伴わない**（`INVALID_MAX_BYTES` /
/// `INVALID_DERIVATION` と同じ前例）ので、stdout は空のままになる。
///
/// **入力を読む前に断る。** 切り抜きを回し切ってから綴り違いに気づく形だと、
/// `--optimize` 込みの 1 枚で十数秒を捨てることになる。
#[test]
fn a_malformed_fail_on_on_the_command_line_is_refused_by_the_parser() {
    let dir = fixture_dir();
    let input = dir.path().join("does-not-exist.jpg");
    let output = dir.path().join("out.png");

    for spec in [
        "",
        "halo",
        "halo_ration>0.1",
        "halo_ratio",
        "halo_ratio=0.1",
        "halo_ratio>abc",
        "halo_ratio>2",
        // **値域の端で発火しえない門も断る。** 比率を % と取り違えた
        // `foreground_ratio>1.0` は、断らなければ全件を黙って通し続ける
        "halo_ratio>1.0",
        "foreground_ratio>1.0",
        "halo_ratio<0.0",
        "edge_width<0.0",
        "touches_edge>0.5",
        "touches_edge=yes",
        // 真偽の指標に `=` は付けない（向きを選べる形を廃した）
        "touches_edge=true",
        "touches_edge=false",
        "default,default",
        "halo_ratio>0.1,halo_ratio>0.2",
    ] {
        let out = kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--json",
                "--fail-on",
                spec,
            ])
            .output()
            .unwrap();
        // **入力が存在しないのに exit 3 にならない**ことが、引数の検査が
        // 先に走っている証拠である
        assert_eq!(out.status.code(), Some(2), "--fail-on '{spec}'");
        assert!(out.stdout.is_empty(), "--fail-on '{spec}' で stdout が出た");
        assert!(!out.stderr.is_empty(), "--fail-on '{spec}' で stderr が空");
    }
}

/// spec 経由の書式違いは `INVALID_FAIL_ON` でその項目を落とす。
///
/// clap を通らないので、CLI と同じ関門（`FailOn::parse`）を `commands::batch`
/// が通す。抜けていると、CLI では断る書き方が spec でだけ通る。
#[test]
fn a_malformed_fail_on_in_a_spec_is_refused_with_a_code() {
    let dir = fixture_dir();
    write_jpeg(
        dir.path(),
        "p.jpg",
        &product_image(&ProductSpec {
            width: 60,
            height: 60,
            ..Default::default()
        }),
    );

    for written in [
        "\"halo\"",
        "\"halo_ratio\"",
        "\"touches_edge=yes\"",
        "\"touches_edge=true\"",
        "\"halo_ratio>1.0\"",
        "\"\"",
    ] {
        let spec = write_spec(
            dir.path(),
            &format!(
                r#"{{"items":[{{"input":"p.jpg","output":"out/x.png","fail_on":{written}}}]}}"#
            ),
        );
        let out = run_batch(&spec, &[]);
        assert_eq!(out.status.code(), Some(4), "fail_on:{written}");
        let v = json_stdout(&out);
        assert_eq!(
            v["results"][0]["error"]["code"], "INVALID_FAIL_ON",
            "fail_on:{written}"
        );
    }
}

/// 受け入れ基準 (c)。**1 件でも不合格なら 5。ただし `failed > 0` の 4 が優先。**
///
/// 両方あるときに 5 を返すと、成果物が 1 つも無い項目があることが番号から
/// 消え、「見れば分かる結果」として扱われてしまう。
#[test]
fn a_batch_rejection_exits_five_unless_something_actually_failed() {
    let dir = fixture_dir();
    write_jpeg(
        dir.path(),
        "p.jpg",
        &product_image(&ProductSpec {
            width: 60,
            height: 60,
            ..Default::default()
        }),
    );

    // 1 件不合格 + 0 件失敗 → 5
    let spec = write_spec(
        dir.path(),
        r#"{"items":[
             {"input":"p.jpg","output":"out/a.png"},
             {"input":"p.jpg","output":"out/b.png","fail_on":"foreground_ratio>=0.0"}
           ]}"#,
    );
    let out = run_batch(&spec, &[]);
    assert_eq!(out.status.code(), Some(5));
    let v = json_stdout(&out);
    assert_eq!(v["total"], 2);
    assert_eq!(v["failed"], 0);
    assert_eq!(v["rejected"], 1);
    // **`succeeded` の定義は変えていない。** 不合格でも処理は成功しており、
    // 成果物は書かれている
    assert_eq!(v["succeeded"], 2);
    assert_eq!(v["results"][0]["status"], "ok");
    assert_eq!(v["results"][1]["status"], "rejected");
    // 不合格の項目も `result` を通常どおり持つ
    assert!(
        !v["results"][1]["result"]["outputs"]
            .as_array()
            .unwrap()
            .is_empty(),
        "{v}"
    );
    assert_eq!(
        v["results"][1]["result"]["compliance"]["passed"],
        Value::Bool(false)
    );
    assert!(dir.path().join("out/b.png").is_file(), "成果物が無い");

    // 1 件失敗 + 1 件不合格 → 4
    let spec = write_spec(
        dir.path(),
        r#"{"items":[
             {"input":"missing.jpg","output":"out/c.png"},
             {"input":"p.jpg","output":"out/d.png","fail_on":"foreground_ratio>=0.0"}
           ]}"#,
    );
    let out = run_batch(&spec, &[]);
    assert_eq!(out.status.code(), Some(4), "4 が 5 に優先する");
    let v = json_stdout(&out);
    assert_eq!(v["failed"], 1);
    assert_eq!(v["rejected"], 1);
}

/// spec の `fail_on` は `defaults` から継げる。
///
/// **`batch.rs` の 3 箇所（`ItemSettings` / `pick!` / `SETTING_KEYS`）が
/// 揃っていること**を実行で確かめる。綴りの揃いそのものは
/// `setting_keys_are_exactly_what_serde_reads` が構造で守る。
#[test]
fn a_spec_inherits_fail_on_from_the_defaults() {
    let dir = fixture_dir();
    write_jpeg(
        dir.path(),
        "p.jpg",
        &product_image(&ProductSpec {
            width: 60,
            height: 60,
            ..Default::default()
        }),
    );
    // 項目側は「必ず合格する条件」だが、**発火しうる値で書く**——`>1.0` は
    // 割合が 1 を超えないので「永久に落ちない門」として断られる
    let spec = write_spec(
        dir.path(),
        r#"{"defaults":{"fail_on":"foreground_ratio>=0.0"},
             "items":[
               {"input":"p.jpg","output":"out/a.png"},
               {"input":"p.jpg","output":"out/b.png","fail_on":"foreground_ratio>0.999"}
             ]}"#,
    );
    let out = run_batch(&spec, &[]);
    assert_eq!(out.status.code(), Some(5));
    let v = json_stdout(&out);
    assert_eq!(v["results"][0]["status"], "rejected", "既定が効いていない");
    assert_eq!(v["results"][1]["status"], "ok", "項目の指定が勝つべき");
    assert_eq!(v["rejected"], 1);
}

/// 配る文書が並べる `--fail-on default` の code は、実装の集合と一致する。
///
/// `the_readme_warning_table_lists_every_warning_in_the_contract` は
/// **表**しか見ない。`default` の内訳は表とは別の場所にあるので、`FATAL_CODES` /
/// `QUALITY_CODES` へ code を足して文書を直し忘れると素通りする——そして
/// その表は「この条件で落ちる」と名乗っているので、外れたまま読まれると
/// **落ちない条件を落ちると信じて運用される。**
///
/// **名前に README を残しているのは識別子だからである**（`docs/phases/` が
/// この綴りで名指ししている）。囲みは README の分割で `docs/commands/` へ移った
/// ので、読む先は `published_docs` が歩く
#[test]
fn the_readme_spells_the_real_default_gate() {
    let docs = published_docs();
    // `default` の説明の直後にある囲みだけを見る。**どの文書にあるかは問わない**
    let after = docs
        .iter()
        .find_map(|(_, text)| {
            text.split_once("いずれかが出たら不合格**とする。")
                .map(|(_, rest)| rest.to_string())
        })
        .expect("配る文書のどれも default の集合を説明していない");
    let after = after.as_str();
    let block = after
        .split_once("```")
        .expect("囲みが無い")
        .1
        .split_once("```")
        .expect("囲みが閉じていない")
        .0;

    let mut listed: Vec<String> = block
        .split(|c: char| !(c.is_ascii_uppercase() || c == '_'))
        .filter(|w| w.contains('_'))
        .map(str::to_string)
        .collect();
    let mut want: Vec<String> = kiri::cutout::optimize::FATAL_CODES
        .iter()
        .chain(kiri::cutout::optimize::QUALITY_CODES.iter())
        .map(|c| c.as_str().to_string())
        .collect();
    listed.sort();
    want.sort();
    assert_eq!(listed, want);
}

/// 値域の**端**で発火しえない門は、入力を読む前に断る。
///
/// `halo_ratio>2` を断る理由（永久に発火せず、書いた本人は合格が出続けるのを
/// 見て「見ている」と読む）が `>1.0` にそっくり当てはまる。**片方だけ閉じた
/// 関門にしない。** 比率を % と取り違えた `foreground_ratio>1.0` は典型で、
/// 断らなければ kiri は何も言わずに全件を通し続けた。
///
/// 端ちょうどで発火しうる向き（`>=1.0` / `<=0.0`）と、逆向きの「必ず発火する門」
/// （`foreground_ratio>=0.0` は 1 枚目の exit 5 で気づく）は通す。
#[test]
fn a_gate_that_can_never_fire_is_refused_before_the_image_is_read() {
    let dir = fixture_dir();
    let input = write_jpeg(
        dir.path(),
        "product.jpg",
        &product_image(&ProductSpec::default()),
    );
    let output = dir.path().join("out.png");

    for spec in [
        "halo_ratio>1.0",
        "foreground_ratio>1.0",
        "rim_contamination>1",
        "halo_ratio<0.0",
        "edge_width<0.0",
        "separability<0",
    ] {
        let out = kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--dry-run",
                "--json",
                "--fail-on",
                spec,
            ])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "'{spec}' が通ってしまった");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("発火しません"),
            "'{spec}' が別の理由で断られた: {stderr}"
        );
    }

    // 端ちょうどで落ちうる書き方は受けて、実際に評価する。**合否は素材しだい**
    // （この素材の halo_ratio は 0 なので `<=0.0` は落ちる）で、ここで見るのは
    // 「書式として断られない」ことと「見た結果が返る」ことである
    for spec in ["halo_ratio>=1.0", "halo_ratio<=0.0", "edge_width<=0"] {
        let (code, v) = cutout_gated(&input, &output, &["--fail-on", spec]);
        assert!(code == 0 || code == 5, "'{spec}' が断られた: exit {code}");
        assert_eq!(
            v["compliance"]["checks"].as_array().unwrap().len(),
            1,
            "'{spec}' が評価されていない: {v}"
        );
    }
}

/// 明示した外周接触は、`default` とまったく同じ事実を同じ code で名乗る。
///
/// 旧 `touches_edge=true` は `code` が常に `null` で、`checks[].code` で分岐する
/// エージェントは同じ失敗を書き方によって拾えたり拾えなかったりした。
/// 旧 `=false` はさらに悪く、**外周に接していない良い画像を落としながら、
/// 既定の外周接触の検査を消していた**（8 本が 7 本に減っていた）。
#[test]
fn an_explicit_edge_token_keeps_the_default_verdict_for_a_clean_image() {
    let dir = fixture_dir();
    let input = write_jpeg(
        dir.path(),
        "product.jpg",
        &product_image(&ProductSpec::default()),
    );
    let output = dir.path().join("out.png");

    let (code, plain) = cutout_gated(&input, &output, &["--fail-on", "default"]);
    assert_eq!(code, 0, "素材そのものが通らない: {plain}");

    // **良い画像は落ちない。** 明示を足しても答えが変わらないことが要点である
    let (code, both) = cutout_gated(&input, &output, &["--fail-on", "default,touches_edge"]);
    assert_eq!(code, 0, "外周に接していない画像が落ちた: {both}");
    assert_eq!(both["compliance"]["passed"], Value::Bool(true));

    // 明示は `default` のその指標の検査（2 つの code）を 1 本に置き換える
    let edges: Vec<&Value> = both["compliance"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["name"] == "touches_edge")
        .collect();
    assert_eq!(edges.len(), 1, "明示が勝っていない: {both}");
    assert_eq!(edges[0]["code"], "SUBJECT_TOUCHES_EDGE", "code が消えた");
    assert!(edges[0]["operator"].is_null(), "比べる相手は無い");
    assert!(edges[0]["threshold"].is_null());
    assert_eq!(
        both["compliance"]["checks"].as_array().unwrap().len(),
        plain["compliance"]["checks"].as_array().unwrap().len() - 1,
        "置き換えたのは外周接触の 2 本だけのはず"
    );

    // 接している画像では、明示も `default` も同じ code で落ちる
    let cropped = write_png(dir.path(), "cropped.png", &cropped_scene());
    let (code, v) = cutout_gated(&cropped, &output, &["--fail-on", "touches_edge"]);
    assert_eq!(code, 5, "接している画像が落ちない: {v}");
    assert_eq!(check_of(&v, "touches_edge")["code"], "SUBJECT_TOUCHES_EDGE");
}

/// 人間向けの行は**見た件数と落ちた件数**を言い、markdown を漏らさない。
///
/// 「不合格です」とだけ言うと「見た上で通った」が伝わらず、かといって pass を
/// 全部並べると 20 行が埋まる。`**` は端末に出しても強調にならない——
/// `src/main.rs` の他の `println!` に `**` を含むものは 1 つも無い。
#[test]
fn the_human_readable_compliance_line_counts_what_it_looked_at() {
    let dir = fixture_dir();
    let input = write_jpeg(
        dir.path(),
        "product.jpg",
        &product_image(&ProductSpec::default()),
    );
    let output = dir.path().join("out.png");

    let run = |spec: &str| -> String {
        let out = kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--dry-run",
                "--fail-on",
                spec,
            ])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).to_string()
    };

    let passed = run("default");
    let line = passed
        .lines()
        .find(|l| l.contains("規格"))
        .unwrap_or_else(|| panic!("合否の行が無い:\n{passed}"));
    assert!(line.contains("合格"), "{line}");
    assert!(
        line.contains("8 件中 0 件不合格"),
        "見た件数が出ていない: {line}"
    );

    let rejected = run("foreground_ratio>=0.0");
    let line = rejected
        .lines()
        .find(|l| l.contains("規格"))
        .unwrap_or_else(|| panic!("合否の行が無い:\n{rejected}"));
    assert!(line.contains("1 件中 1 件不合格"), "{line}");
    assert!(
        !rejected.contains("**"),
        "markdown が漏れている:\n{rejected}"
    );
}
