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
