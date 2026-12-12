//! CLI の統合テスト。
//!
//! AI エージェントから使われる前提のため、「stdout が常に valid JSON であること」と
//! 「exit code が仕様どおりであること」を最重要の検証項目とする。
//!
//! 1 つの試験バイナリ（`cargo test --test cli`）のまま、節ごとにモジュールへ
//! 分けてある（Phase 44）。各モジュールは `use super::*;` でここの手助けを使う。
//! 定義した節の外の 3 つ以上の節から使われる手助けはここに置く。2 つまでなら
//! 定義した節に残して `pub(crate)` にし、使う側が `use super::<節>::...;` で名指しする。

#[path = "../common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use common::{
    ProductSpec, bleeding_product_scene, dense_key_grid, light_product_image, product_image,
    shadow_band_scene, split_background_scene, transparent_product, woven_background_image,
    woven_poisoned_scene, write_jpeg, write_png, write_srgb_png,
};
use serde_json::Value;
use tempfile::TempDir;

fn kiri() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kiri"))
}

/// stdout 全体を JSON として解釈する。ログが混入していれば失敗する。
fn json_stdout(output: &std::process::Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("stdout が JSON として解釈できません: {e}\n---\n{stdout}"))
}

/// 引数の段で断られたこと（exit 2、`--json` なら code 付きの JSON）を確かめ、
/// 名乗った code と message を返す（Phase 48）。
fn argument_error(output: &std::process::Output) -> (String, String) {
    assert_eq!(output.status.code(), Some(2), "引数の段で断られていない");
    let v = json_stdout(output);
    (
        v["error"]["code"].as_str().unwrap().to_string(),
        v["error"]["message"].as_str().unwrap().to_string(),
    )
}

fn fixture_dir() -> TempDir {
    TempDir::new().unwrap()
}

/// この build が推論でき、かつモデルのファイルが置いてあるか。
///
/// **モデルはリポジトリにも CI にも置かない。** 176MB あり、`--segment` を
/// 使う利用者だけが取ればよいものである。無ければモデルを要する検査は黙って
/// 飛ばす——`#[ignore]` を付けて回らない検査にすると、置いてある機械でも
/// 走らなくなる。
///
/// 存在だけを見る（ダイジェストは突き合わせない）。176MB を舐めるのは
/// `kiri model list` の仕事で、検査の前段で毎回払う費用ではない。
fn segment_ready() -> bool {
    cfg!(feature = "segment")
        && kiri::segment::model::ISNET
            .expected_path()
            .is_some_and(|p| p.is_file())
}

/// 警告に指定の `code` が含まれるか。
///
/// 文言ではなく code で照合する。`warnings` は機械可読な契約であり、
/// テストが散文を掴んでいると、推敲のたびに壊れる（そして推敲を諦めさせる）。
fn has_warning(v: &Value, code: &str) -> bool {
    warning_codes(v).iter().any(|c| c == code)
}

/// 結果 JSON と同じ丸め方。実装の定数や関数と突き合わせるときに要る。
fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

fn warning_codes(v: &Value) -> Vec<String> {
    v["warnings"]
        .as_array()
        .unwrap_or_else(|| panic!("warnings が配列ではない: {v}"))
        .iter()
        .map(|w| {
            w["code"]
                .as_str()
                .unwrap_or_else(|| panic!("警告に code がない: {w}"))
                .to_string()
        })
        .collect()
}

// --- 複数の節が使う手助け ---

fn write_spec(dir: &Path, json: &str) -> PathBuf {
    let path = dir.join("spec.json");
    std::fs::write(&path, json).unwrap();
    path
}

fn run_batch(spec: &Path, extra: &[&str]) -> std::process::Output {
    let mut args = vec!["batch", spec.to_str().unwrap(), "--json"];
    args.extend_from_slice(extra);
    kiri().args(&args).output().unwrap()
}

fn schema_json() -> Value {
    let out = kiri().args(["schema", "--json"]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    json_stdout(&out)
}

/// `convert` を 1 回回して結果 JSON を返す。
fn convert_json(input: &Path, output: &Path, extra: &[&str]) -> Value {
    let mut args = vec![
        "convert",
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
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    json_stdout(&out)
}

/// 指定サイズ・占有率で切り抜き結果を配置し、JSON から配置情報を取り出す。
fn cutout_on_canvas(dir: &Path, input: &Path, name: &str, extra: &[&str]) -> Value {
    let output = dir.join(name);
    let mut args = vec![
        "cutout",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--json",
    ];
    args.extend_from_slice(extra);
    let out = kiri().args(&args).output().unwrap();
    assert!(
        out.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    json_stdout(&out)
}

fn fields_of(v: &Value) -> Vec<Value> {
    v["fields"]
        .as_array()
        .expect("fields が配列ではない")
        .clone()
}

// --- 節ごとのモジュール ---

mod auto;
mod batch;
mod batch_compose;
mod canvas;
mod constraints;
mod contract;
mod convert;
mod crop_compare;
mod cutout;
mod cutout_rotate;
mod defaults;
mod dry_run;
mod fail_on;
mod fields;
mod info;
mod lint_many;
mod max_bytes;
mod optimize;
mod outputs;
mod panic;
mod preview;
mod profile;
mod reflection;
mod resize_rotate;
mod resume;
mod schema;
mod set;
mod shadow;
mod webp;
