//! panic しても JSON を返す（Phase 45）
//!
//! panic は `KIRI_TEST_PANIC` で起こす。値を含むパスの画像を読もうとした時点で
//! panic する入口で、**`debug_assertions` を有効にした build でしか効かない**
//! （ci-test は有効）。無効な build では panic が起きないので、この節は丸ごと回さない。
#![cfg(debug_assertions)]

use super::batch::batch_fixture;
use super::*;

const POISON: &str = "KIRI_TEST_PANIC";

/// 1 コマンドの panic は `INTERNAL_ERROR` の JSON になり、exit 1 で終わる。
///
/// 囲む前は stdout が空のまま exit 101 だった。
#[test]
fn a_panic_returns_an_internal_error_as_json() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 1);
    let input = dir.path().join("p0.png");

    let out = kiri()
        .env(POISON, "p0.png")
        .args(["info", input.to_str().unwrap(), "--json"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let v = json_stdout(&out);
    assert_eq!(v["error"]["code"], "INTERNAL_ERROR", "{v}");
    let message = v["error"]["message"].as_str().unwrap();
    // 中身と位置（ファイル:行:列）の両方が載る。報告を受けた側が場所を引ける
    assert!(message.contains(POISON), "{message}");
    assert!(message.contains("panic_guard.rs:"), "位置が無い: {message}");
    assert!(v["error"]["hint"].as_str().is_some(), "{v}");
}

/// `--json` の無いときは stderr に出し、stdout には何も書かない（他のエラーと同じ）。
#[test]
fn a_panic_without_json_is_reported_on_stderr() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 1);
    let input = dir.path().join("p0.png");

    let out = kiri()
        .env(POISON, "p0.png")
        .args(["info", input.to_str().unwrap()])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("INTERNAL_ERROR"));
}

/// 他のコマンドも同じ関門を通る。cutout は rayon の並列の中で読み込む経路を持つ。
#[test]
fn a_panic_in_cutout_is_also_json() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 1);
    let input = dir.path().join("p0.png");
    let output = dir.path().join("out.png");

    let out = kiri()
        .env(POISON, "p0.png")
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    assert_eq!(json_stdout(&out)["error"]["code"], "INTERNAL_ERROR");
    assert!(!output.exists(), "panic した切り抜きが何かを書いている");
}

fn three_item_spec(dir: &Path, set: &str) -> PathBuf {
    batch_fixture(dir, 3);
    write_spec(
        dir,
        &format!(
            r#"{{{set}"defaults":{{"canvas":"400x400","format":"png"}},
                "items":[{{"input":"p0.png","output":"out/a.png"}},
                         {{"input":"p1.png","output":"out/b.png"}},
                         {{"input":"p2.png","output":"out/c.png"}}]}}"#
        ),
    )
}

fn assert_only_the_poisoned_item_failed(out: &std::process::Output, dir: &Path) -> Value {
    // 1 件の失敗は他の失敗と同じく 4。101 ではない
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    let v = json_stdout(out);
    assert_eq!(v["total"], 3, "{v}");
    assert_eq!(v["succeeded"], 2, "{v}");
    assert_eq!(v["failed"], 1, "{v}");
    let statuses: Vec<&str> = v["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["ok", "error", "ok"], "{v}");
    assert_eq!(v["results"][1]["error"]["code"], "INTERNAL_ERROR", "{v}");
    assert!(dir.join("out/a.png").exists());
    assert!(!dir.join("out/b.png").exists());
    assert!(dir.join("out/c.png").exists());
    v
}

/// batch は 1 項目ずつ囲む。panic した項目だけが落ち、残りは書き出される。
///
/// `--jobs 1`（プールを建てない経路）と既定（プールの上）の両方を見る。
#[test]
fn a_panic_in_one_batch_item_does_not_stop_the_rest() {
    for jobs in [&["--jobs", "1"][..], &[]] {
        let dir = fixture_dir();
        let spec = three_item_spec(dir.path(), "");
        let mut args = vec!["batch", spec.to_str().unwrap(), "--json"];
        args.extend_from_slice(jobs);
        let out = kiri().env(POISON, "p1.png").args(&args).output().unwrap();
        assert_only_the_poisoned_item_failed(&out, dir.path());
    }
}

/// `set` の pass 1（寸法を測るだけの段）で panic しても、実行は止まらない。
///
/// pass 1 は panic した項目を「測れなかった」に数え、残りの 2 点で目標を決める。
/// その項目の失敗は pass 2 が報告する。
#[test]
fn a_panic_while_measuring_the_set_is_counted_as_unmeasured() {
    let dir = fixture_dir();
    let spec = three_item_spec(dir.path(), r#""set":{"align":"height"},"#);
    let out = kiri()
        .env(POISON, "p1.png")
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let v = assert_only_the_poisoned_item_failed(&out, dir.path());
    assert_eq!(v["set"]["measured"], 2, "{v}");
}

/// 色を揃えるセットで、自動で選ぶ基準の候補を測る段も同じ。
#[test]
fn a_panic_while_picking_the_colour_reference_is_counted_as_unmeasured() {
    let dir = fixture_dir();
    let spec = three_item_spec(dir.path(), r#""set":{"match_color":"measure"},"#);
    let out = kiri()
        .env(POISON, "p1.png")
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let v = assert_only_the_poisoned_item_failed(&out, dir.path());
    assert_ne!(
        v["set"]["match_color"]["reference"]
            .as_str()
            .unwrap_or_default(),
        dir.path().join("p1.png").display().to_string(),
        "panic した項目が基準に選ばれている: {v}"
    );
}

/// `kiri lint` を複数の入力で回すときも、1 枚ずつ囲む。
#[test]
fn a_panic_in_one_lint_input_does_not_stop_the_rest() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 3);
    let inputs: Vec<String> = (0..3)
        .map(|i| dir.path().join(format!("p{i}.png")).display().to_string())
        .collect();
    let mut args = vec!["lint"];
    args.extend(inputs.iter().map(String::as_str));
    args.extend(["--profile", "amazon", "--json"]);

    let out = kiri().env(POISON, "p1.png").args(&args).output().unwrap();
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    let v = json_stdout(&out);
    assert_eq!(v["failed"], 1, "{v}");
    assert_eq!(v["results"][1]["status"], "error", "{v}");
    assert_eq!(v["results"][1]["error"]["code"], "INTERNAL_ERROR", "{v}");
    assert_ne!(v["results"][0]["status"], "error", "{v}");
    assert_ne!(v["results"][2]["status"], "error", "{v}");
}
