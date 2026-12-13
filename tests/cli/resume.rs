//! batch の `--state`（Phase 46）。変わっていない項目を飛ばし、止まった実行を続きから流す。

use super::*;
use crate::batch::batch_fixture;

const SPEC: &str = r#"{"defaults":{"canvas":"400x400","format":"png"},
    "items":[{"input":"p0.png","output":"out/a.png"},
             {"input":"p1.png","output":"out/b.png"},
             {"input":"p2.png","output":"out/c.png"}]}"#;

fn run_with_state(spec: &Path, state: &Path, extra: &[&str]) -> (Option<i32>, Value) {
    let mut args = vec!["--state", state.to_str().unwrap()];
    args.extend_from_slice(extra);
    let out = run_batch(spec, &args);
    (out.status.code(), json_stdout(&out))
}

fn skipped_flags(v: &Value) -> Vec<bool> {
    v["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["skipped"] == true)
        .collect()
}

fn modified(path: &Path) -> std::time::SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

/// 同じ spec を流し直すと全項目を飛ばし、成果物に触れない。結果 JSON は前回の結果を返す。
#[test]
fn an_unchanged_spec_is_skipped_entirely_and_reports_the_previous_results() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(dir.path(), SPEC);
    let state = dir.path().join("run.state");

    let (code, first) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{first}");
    assert_eq!(first["skipped"], 0);
    assert_eq!(skipped_flags(&first), [false, false, false]);
    assert!(state.exists());
    let before = modified(&dir.path().join("out/a.png"));

    // `--force` は要らない（飛ばすので上書きもしない）
    let (code, second) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{second}");
    assert_eq!(second["skipped"], 3, "{second}");
    assert_eq!(second["succeeded"], 3);
    assert_eq!(skipped_flags(&second), [true, true, true]);
    assert_eq!(modified(&dir.path().join("out/a.png")), before);
    for (a, b) in first["results"]
        .as_array()
        .unwrap()
        .iter()
        .zip(second["results"].as_array().unwrap())
    {
        assert_eq!(a["status"], b["status"]);
        assert_eq!(a["result"], b["result"], "前回の結果がそのまま返っていない");
    }
}

/// `--state` を渡さない実行の結果 JSON は形を変えない（項目に `skipped` が現れない）。
#[test]
fn without_state_items_carry_no_skipped_key() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 1);
    let spec = write_spec(
        dir.path(),
        r#"{"defaults":{"format":"png"},"items":[{"input":"p0.png","output":"a.png"}]}"#,
    );
    let v = json_stdout(&run_batch(&spec, &[]));
    assert_eq!(v["skipped"], 0);
    assert!(v["results"][0].get("skipped").is_none(), "{v}");
}

/// 設定を変えた項目だけをやり直す。前回この記録の下で書いた出力は `--force` 無しで上書きする。
#[test]
fn only_the_item_whose_settings_changed_is_redone() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(dir.path(), SPEC);
    let state = dir.path().join("run.state");
    run_with_state(&spec, &state, &[]);

    write_spec(
        dir.path(),
        &SPEC.replace(
            r#""output":"out/b.png"}"#,
            r#""output":"out/b.png","tolerance":6}"#,
        ),
    );
    let (code, v) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(skipped_flags(&v), [true, false, true], "{v}");
    assert_eq!(v["skipped"], 2);

    // 書き直した記録で、次は全部飛ぶ
    let (_, v) = run_with_state(&spec, &state, &[]);
    assert_eq!(v["skipped"], 3, "{v}");
}

/// 入力の中身を差し替えた項目、出力を消された項目はやり直す。
#[test]
fn a_replaced_input_or_a_missing_output_is_redone() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(dir.path(), SPEC);
    let state = dir.path().join("run.state");
    run_with_state(&spec, &state, &[]);

    let img = product_image(&ProductSpec {
        product: [40, 90, 170],
        ..Default::default()
    });
    write_png(dir.path(), "p0.png", &img);
    std::fs::remove_file(dir.path().join("out/c.png")).unwrap();

    let (code, v) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(skipped_flags(&v), [false, true, false], "{v}");
    assert!(dir.path().join("out/c.png").exists());
}

/// 途中で落ちた項目だけを、次の実行で続きから処理する（失敗は記録しない）。
#[test]
fn a_failed_item_is_retried_and_the_finished_ones_are_not() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(dir.path(), SPEC);
    let state = dir.path().join("run.state");

    let out = kiri()
        .env("KIRI_TEST_PANIC", "p1.png")
        .args(["batch", spec.to_str().unwrap(), "--json", "--state"])
        .arg(&state)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(4));

    let (code, v) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(skipped_flags(&v), [true, false, true], "{v}");
    assert_eq!(v["failed"], 0);
}

/// 記録に無い既存の出力は、これまでどおり `--force` が無ければ断る。
#[test]
fn an_output_the_state_does_not_know_still_needs_force() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(dir.path(), SPEC);
    run_batch(&spec, &[]);

    let state = dir.path().join("run.state");
    let (code, v) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(4), "{v}");
    assert_eq!(v["results"][0]["error"]["code"], "OUTPUT_EXISTS");

    let (code, v) = run_with_state(&spec, &state, &["--force"]);
    assert_eq!(code, Some(0), "{v}");
    let (_, v) = run_with_state(&spec, &state, &[]);
    assert_eq!(v["skipped"], 3, "{v}");
}

/// `set` の目標は指紋に入る。目標を変えれば全点、1 枚を差し替えればその 1 枚。
#[test]
fn the_set_target_is_part_of_every_fingerprint() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let with = |ratio: &str| {
        SPEC.replacen(
            '{',
            &format!(r#"{{"set":{{"align":"bbox","fill_ratio":{ratio}}},"#),
            1,
        )
    };
    let spec = write_spec(dir.path(), &with("0.8"));
    let state = dir.path().join("run.state");
    let (code, v) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{v}");

    let img = product_image(&ProductSpec {
        product: [40, 90, 170],
        ..Default::default()
    });
    write_png(dir.path(), "p2.png", &img);
    let (_, v) = run_with_state(&spec, &state, &[]);
    assert_eq!(skipped_flags(&v), [true, true, false], "{v}");
    assert_eq!(v["set"]["fill_ratio"], 0.8);

    write_spec(dir.path(), &with("0.7"));
    let (code, v) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["skipped"], 0, "{v}");
}

/// 色を揃えるセットで基準を飛ばしても、変えた項目は基準へ寄せて書き直す。
#[test]
fn a_skipped_colour_reference_still_serves_the_items_that_changed() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(
        dir.path(),
        &SPEC.replacen(
            '{',
            r#"{"set":{"match_color":"apply","color_reference":"p0.png"},"#,
            1,
        ),
    );
    let state = dir.path().join("run.state");
    let (code, first) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{first}");

    let img = product_image(&ProductSpec {
        width: 150,
        height: 140,
        product: [180, 75, 60],
        ..Default::default()
    });
    write_png(dir.path(), "p1.png", &img);
    let (code, v) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(skipped_flags(&v), [true, false, true], "{v}");
    let block = &v["results"][1]["result"]["match_color"];
    assert_eq!(block["role"], "item", "{v}");
    assert!(
        block["delta_e_before"].is_number(),
        "基準へ寄せていない: {v}"
    );
    // セット全体の報告は飛ばした基準の結果からも組める
    assert_eq!(
        v["set"]["match_color"]["reference"],
        first["set"]["match_color"]["reference"]
    );

    // 基準を差し替えれば全点がやり直し
    let img = product_image(&ProductSpec {
        product: [170, 80, 50],
        ..Default::default()
    });
    write_png(dir.path(), "p0.png", &img);
    let (_, v) = run_with_state(&spec, &state, &[]);
    assert_eq!(v["skipped"], 0, "{v}");
}

/// `--dry-run` は記録を読んで飛ばす項目を言うが、記録には書かない。
#[test]
fn dry_run_reads_the_state_but_never_writes_it() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(dir.path(), SPEC);
    let state = dir.path().join("run.state");

    let (_, v) = run_with_state(&spec, &state, &["--dry-run"]);
    assert_eq!(v["skipped"], 0);
    assert!(!state.exists(), "dry-run が記録を作った");

    run_with_state(&spec, &state, &[]);
    let written = std::fs::read(&state).unwrap();
    write_spec(
        dir.path(),
        &SPEC.replace(
            r#""output":"out/b.png"}"#,
            r#""output":"out/b.png","tolerance":6}"#,
        ),
    );
    let (code, v) = run_with_state(&spec, &state, &["--dry-run"]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(skipped_flags(&v), [true, false, true], "{v}");
    assert_eq!(std::fs::read(&state).unwrap(), written);
}

/// 記録でないファイルを渡したら、1 件も処理する前に `STATE_INVALID`（exit 3）で断る。
#[test]
fn a_file_that_is_not_a_state_is_refused_before_anything_is_written() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(dir.path(), SPEC);
    let (code, v) = run_with_state(&spec, &spec, &[]);
    assert_eq!(code, Some(3), "{v}");
    assert_eq!(v["error"]["code"], "STATE_INVALID");
    assert!(!dir.path().join("out").exists());
}

/// 記録とマニフェストを同じパスにすると、互いを壊すので断る。
#[test]
fn state_and_manifest_may_not_share_a_path() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 1);
    let spec = write_spec(dir.path(), SPEC);
    let same = dir.path().join("same.json");
    let (code, v) = run_with_state(&spec, &same, &["--manifest", same.to_str().unwrap()]);
    assert_eq!(code, Some(2), "{v}");
    assert_eq!(v["error"]["code"], "SIDE_OUTPUT_CONFLICT");
}

/// 飛ばした項目もマニフェストに載る（目録は「セットの今」を言う）。
#[test]
fn skipped_items_are_listed_in_the_manifest() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(dir.path(), SPEC);
    let state = dir.path().join("run.state");
    let manifest = dir.path().join("manifest.json");
    let m = manifest.to_str().unwrap();
    run_with_state(&spec, &state, &["--manifest", m]);
    let first = std::fs::read(&manifest).unwrap();

    let (_, v) = run_with_state(&spec, &state, &["--manifest", m, "--force"]);
    assert_eq!(v["skipped"], 3, "{v}");
    // **バイト列で比べる。** 欄の並びも契約で、記録から写した `outputs[]` が
    // 綴りの順へ並べ替わっていないことまで見る
    let second = std::fs::read(&manifest).unwrap();
    assert_eq!(
        String::from_utf8(first).unwrap(),
        String::from_utf8(second).unwrap()
    );
}

/// 記録の行を読み、`f` で書き換えて書き戻す（見出しの 1 行はそのまま）。
fn rewrite_records(state: &Path, f: impl Fn(&mut Value)) {
    let text = std::fs::read_to_string(state).unwrap();
    let mut lines = text.lines();
    let mut out = format!("{}\n", lines.next().unwrap());
    for line in lines.filter(|l| !l.trim().is_empty()) {
        let mut record: Value = serde_json::from_str(line).unwrap();
        f(&mut record);
        out.push_str(&serde_json::to_string(&record).unwrap());
        out.push('\n');
    }
    std::fs::write(state, out).unwrap();
}

/// 出力先ごとの最後の記録（後の行が勝つ）。
fn records(state: &Path) -> std::collections::HashMap<String, Value> {
    std::fs::read_to_string(state)
        .unwrap()
        .lines()
        .skip(1)
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|r| (r["output"].as_str().unwrap().to_string(), r))
        .collect()
}

fn bits(bbox: [f64; 4]) -> Value {
    serde_json::json!(bbox.map(f64::to_bits))
}

/// **中央値で決める `set` の目標は、記録の見立てから決め直す。** 前回と同じ入力の
/// 項目は画像を読まない。それを見るために記録の矩形を書き換えると、目標 T が
/// 書き換えた値から出る。入力を差し替えた項目だけは測り直す。
#[test]
fn the_median_target_is_decided_from_the_recorded_surveys() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(
        dir.path(),
        &SPEC.replacen('{', r#"{"set":{"align":"bbox"},"#, 1),
    );
    let state = dir.path().join("run.state");
    let (code, first) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{first}");
    assert_eq!(first["set"]["source"], "median", "{first}");
    for (output, r) in records(&state) {
        assert!(r["survey"]["subject"]["value"].is_array(), "{output}: {r}");
    }

    // 何も変えずに流し直すと、同じ T で全点を飛ばす（T がビット単位で一致するので
    // 指紋も一致する）
    let (_, second) = run_with_state(&spec, &state, &[]);
    assert_eq!(second["skipped"], 3, "{second}");
    assert_eq!(second["set"]["fill_ratio"], first["set"]["fill_ratio"]);

    // 記録の矩形を「占有率 0.5」に書き換える。画像を読んでいれば元の T に戻る
    let half = bits([0.25, 0.25, 0.75, 0.75]);
    rewrite_records(&state, |r| r["survey"]["subject"]["value"] = half.clone());
    let (code, third) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{third}");
    assert_eq!(
        third["set"]["fill_ratio"], 0.5,
        "記録の見立てを使っていない: {third}"
    );
    // T が動いたので全点をやり直す（見立ては測り直さない）
    assert_eq!(third["skipped"], 0, "{third}");

    // 入力を差し替えた項目だけ測り直す。残り 2 点は書き換えた値のまま
    let img = product_image(&ProductSpec {
        width: 200,
        height: 150,
        ..Default::default()
    });
    write_png(dir.path(), "p0.png", &img);
    let (code, fourth) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{fourth}");
    assert_eq!(fourth["set"]["fill_ratio"], 0.5, "{fourth}");
    let now = records(&state);
    let output = |name: &str| dir.path().join(name).display().to_string();
    assert_ne!(
        now[&output("out/a.png")]["survey"]["subject"]["value"],
        half
    );
    assert_eq!(
        now[&output("out/b.png")]["survey"]["subject"]["value"],
        half
    );
    assert_eq!(
        now[&output("out/c.png")]["survey"]["subject"]["value"],
        half
    );
}

/// **色の基準の自動選択も、記録の見立てから選び直す。** 記録の見立てを全部
/// 「測れなかった」に書き換えると、画像を読まずに選ぶので先頭へ落ちる。
#[test]
fn the_automatic_colour_reference_is_picked_from_the_recorded_surveys() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(
        dir.path(),
        &SPEC.replacen('{', r#"{"set":{"match_color":"apply"},"#, 1),
    );
    let state = dir.path().join("run.state");
    let (code, first) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{first}");
    assert_eq!(
        first["set"]["match_color"]["reference_source"], "auto",
        "{first}"
    );
    let reference = first["set"]["match_color"]["reference"].clone();
    let kept = records(&state);
    for (output, r) in &kept {
        assert!(r["survey"]["colour"]["value"].is_object(), "{output}: {r}");
    }
    // 基準の項目には、切り抜いたときの署名も残る
    let with_probe = kept
        .values()
        .filter(|r| r.get("reference_probe").is_some())
        .count();
    assert_eq!(with_probe, 1, "{kept:?}");

    let (_, second) = run_with_state(&spec, &state, &[]);
    assert_eq!(second["skipped"], 3, "{second}");
    assert_eq!(second["set"]["match_color"]["reference"], reference);

    rewrite_records(&state, |r| r["survey"]["colour"]["value"] = Value::Null);
    let (code, third) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{third}");
    assert_eq!(
        third["set"]["match_color"]["reference_source"], "first",
        "記録の見立てを使っていない: {third}"
    );
}

/// **飛ばした基準の署名は記録から戻す。** 基準でない 1 点を差し替えた実行で、
/// 基準を切り抜き直さずに寄せる。記録の署名を壊すと切り抜き直して寄せる
/// （どちらでも結果は同じ）。
#[test]
fn a_skipped_reference_lends_its_recorded_signature() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(
        dir.path(),
        &SPEC.replacen(
            '{',
            r#"{"set":{"match_color":"apply","color_reference":"p0.png"},"#,
            1,
        ),
    );
    let state = dir.path().join("run.state");
    let (code, first) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{first}");

    let img = product_image(&ProductSpec {
        width: 150,
        height: 140,
        product: [180, 75, 60],
        ..Default::default()
    });
    write_png(dir.path(), "p1.png", &img);
    let (code, from_record) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{from_record}");
    assert_eq!(skipped_flags(&from_record), [true, false, true]);

    // 同じ差し替えを、署名の無い記録から流す（切り抜き直して測る）
    write_png(
        dir.path(),
        "p1.png",
        &product_image(&ProductSpec {
            product: [40, 90, 170],
            ..Default::default()
        }),
    );
    run_with_state(&spec, &state, &[]);
    rewrite_records(&state, |r| {
        r.as_object_mut().unwrap().remove("reference_probe");
    });
    write_png(dir.path(), "p1.png", &img);
    let (code, recut) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0), "{recut}");
    assert_eq!(skipped_flags(&recut), [true, false, true]);
    assert_eq!(
        from_record["results"][1]["result"]["match_color"],
        recut["results"][1]["result"]["match_color"],
        "記録の署名と切り抜き直した署名で寄せ方が違う"
    );
    // 切り抜き直した署名は書き足され、次の実行から使える
    let with_probe = records(&state)
        .values()
        .filter(|r| r.get("reference_probe").is_some())
        .count();
    assert_eq!(with_probe, 1);
}

/// Phase 51 より前の記録（見立ての無い行）も読み、飛ばした項目に見立てを書き足す。
#[test]
fn an_older_state_without_surveys_is_amended() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(
        dir.path(),
        &SPEC.replacen('{', r#"{"set":{"align":"bbox"},"#, 1),
    );
    let state = dir.path().join("run.state");
    let (code, _) = run_with_state(&spec, &state, &[]);
    assert_eq!(code, Some(0));
    rewrite_records(&state, |r| {
        r.as_object_mut().unwrap().remove("survey");
    });
    let (_, v) = run_with_state(&spec, &state, &[]);
    assert_eq!(v["skipped"], 3, "{v}");
    for (output, r) in records(&state) {
        assert!(r["survey"]["subject"]["value"].is_array(), "{output}: {r}");
    }
}

/// `set` の無い spec の記録には見立てを書かない（記録を太らせない）。
#[test]
fn a_spec_without_set_records_no_survey() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let spec = write_spec(dir.path(), SPEC);
    let state = dir.path().join("run.state");
    run_with_state(&spec, &state, &[]);
    for (output, r) in records(&state) {
        assert!(r.get("survey").is_none(), "{output}: {r}");
    }
}
