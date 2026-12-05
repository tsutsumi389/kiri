//! セット内の色・露出の統一（`set.match_color`）の統合テスト。
//!
//! 素材はすべてここで決定的に作る（リポジトリに画像を置かない）。1 枚の「撮影」から
//! 線形光のゲインで露出違い・色温度違いを作り、商品だけを塗り替えて色違いと
//! 濃淡違いを作る。見たいのは**両側**である——同じ商品の撮影条件の違いは基準へ
//! 寄り、色違いの商品は 1 画素も動かずに警告が出ること。
//! 実写での比較と門の掃引は docs/phases/20-phase-39.md
//! （`examples/match_color_bench.rs`）。

mod common;

use common::{json_stdout, kiri, write_png};
use image::{Rgba, RgbaImage};
use serde_json::Value;
use std::path::Path;
use tempfile::TempDir;

const NEW_CODES: [&str; 3] = [
    "SET_COLOR_MISMATCH",
    "MATCH_COLOR_SKIPPED",
    "SET_COLOR_NOT_MEASURED",
];

fn hash(x: u32, y: u32, salt: u32) -> u32 {
    let mut v = x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B) ^ salt;
    v ^= v >> 15;
    v = v.wrapping_mul(0x2C1B_3C6D);
    v ^= v >> 12;
    v
}

fn encode(linear: f32) -> u8 {
    let l = linear.clamp(0.0, 1.0);
    let s = if l <= 0.003_130_8 {
        12.92 * l
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round() as u8
}

/// 1 枚の撮影。背景（線形の灰 `paper`）の中央に、`albedo` の色の商品を置く。
/// 商品は升ごとに明るさが違い（陰影の代わり）、画素ごとに少し揺らぐ。
/// `light` は撮影条件（線形光のゲイン）で、**背景にも商品にも同じに掛かる**。
fn shot(albedo: [f32; 3], paper: f32, light: [f32; 3]) -> RgbaImage {
    let (w, h) = (480u32, 480u32);
    RgbaImage::from_fn(w, h, |x, y| {
        let inside = x >= w / 4 && x < w * 3 / 4 && y >= h / 4 && y < h * 3 / 4;
        let rgb = if inside {
            let shade = 0.25 + 0.15 * (hash(x / 12, y / 12, 1) % 6) as f32;
            let grain = 1.0 + ((hash(x, y, 2) % 21) as f32 - 10.0) / 400.0;
            albedo.map(|c| c * shade * grain)
        } else {
            [paper; 3]
        };
        let [r, g, b] = [0, 1, 2].map(|i| encode(rgb[i] * light[i]));
        Rgba([r, g, b, 255])
    })
}

const RED: [f32; 3] = [0.75, 0.25, 0.20];
const PAPER: f32 = 0.55;
const SAME: [f32; 3] = [1.0; 3];
/// -0.5EV
const DARK: [f32; 3] = [std::f32::consts::FRAC_1_SQRT_2; 3];
const WARM: [f32; 3] = [1.10, 1.0, 0.88];

/// 基準（a）・露出違い（b）・色温度違い（c）のセットを書く。
fn variants(dir: &Path) {
    write_png(dir, "a.png", &shot(RED, PAPER, SAME));
    write_png(dir, "b.png", &shot(RED, PAPER, DARK));
    write_png(dir, "c.png", &shot(RED, PAPER, WARM));
}

fn spec(dir: &Path, name: &str, set: &str, out: &str, inputs: &[&str]) -> std::path::PathBuf {
    let items: Vec<String> = inputs
        .iter()
        .map(|i| format!(r#"{{"input":"{i}.png","output":"{out}/{i}.png"}}"#))
        .collect();
    let set = if set.is_empty() {
        String::new()
    } else {
        format!(r#""set":{set},"#)
    };
    // 大きさの揃えはキャンバスの上の話なので、`align` を書くときだけ canvas が要る
    let canvas = if set.contains("align") {
        r#""canvas":"400x400","#
    } else {
        ""
    };
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!(
            r#"{{{set}"defaults":{{{canvas}"format":"png"}},"items":[{}]}}"#,
            items.join(",")
        ),
    )
    .unwrap();
    path
}

fn batch(spec: &Path, extra: &[&str]) -> (i32, Value) {
    let mut args = vec!["batch", spec.to_str().unwrap(), "--json", "--force"];
    args.extend_from_slice(extra);
    let out = kiri().args(&args).output().unwrap();
    let code = out.status.code().unwrap();
    (code, json_stdout(&out))
}

fn ok(spec: &Path) -> Value {
    let (code, v) = batch(spec, &[]);
    assert_eq!(code, 0, "{v}");
    v
}

fn block(v: &Value, index: usize) -> &Value {
    &v["results"][index]["result"]["match_color"]
}

fn codes(v: &Value) -> Vec<String> {
    v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["code"].as_str().unwrap().to_string())
        .filter(|c| NEW_CODES.contains(&c.as_str()))
        .collect()
}

fn item_codes(v: &Value, index: usize) -> Vec<String> {
    codes(&v["results"][index]["result"])
}

fn bytes(dir: &Path, rel: &str) -> Vec<u8> {
    std::fs::read(dir.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// 時刻だけを落とした結果。決定性の比較に使う。
fn without_time(mut v: Value) -> Value {
    fn strip(v: &mut Value) {
        match v {
            Value::Object(map) => {
                map.remove("elapsed_ms");
                map.values_mut().for_each(strip);
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    strip(&mut v);
    v
}

/// 同じ商品の露出違いと色温度違いは基準へ寄る。基準は 1 画素も動かない。
#[test]
fn apply_brings_the_same_product_to_the_reference() {
    let dir = TempDir::new().unwrap();
    variants(dir.path());
    let plain = spec(dir.path(), "plain.json", "", "plain", &["a", "b", "c"]);
    let matched = spec(
        dir.path(),
        "set.json",
        r#"{"match_color":"apply"}"#,
        "out",
        &["a", "b", "c"],
    );
    ok(&plain);
    let v = ok(&matched);

    let set = &v["set"]["match_color"];
    assert_eq!(set["mode"], "apply", "{v}");
    assert!(set["reference"].as_str().unwrap().ends_with("a.png"));
    assert_eq!(set["measured"], 2);
    assert_eq!(set["applied"], 2);
    assert_eq!(set["skipped"], 0);
    assert_eq!(set["mismatched"], 0);
    // 揃える前ははっきり離れていて、揃えた後は見分けがつかない
    assert!(
        set["delta_e_before"]["max"].as_f64().unwrap() > 4.0,
        "{set}"
    );
    assert!(set["delta_e_after"]["max"].as_f64().unwrap() < 1.0, "{set}");
    // 大きさの揃えは頼んでいないので、その 5 つは出ない
    assert!(v["set"].get("align").is_none(), "{}", v["set"]);

    assert_eq!(block(&v, 0)["status"], "reference");
    assert_eq!(block(&v, 0)["role"], "reference");
    for i in [1, 2] {
        let b = block(&v, i);
        assert_eq!(b["status"], "applied", "{b}");
        assert!(b["reason"].is_null(), "{b}");
        let before = b["delta_e_before"].as_f64().unwrap();
        let after = b["delta_e_after"].as_f64().unwrap();
        assert!(before > 2.0 && after < 1.0, "{before} -> {after}");
        assert!(item_codes(&v, i).is_empty(), "{}", v["results"][i]);
        // 商品の画素は実際に動いている
        assert!(b["shift"]["mean"].as_f64().unwrap() > 2.0, "{b}");
        assert_eq!(b["clipped_ratio"].as_f64().unwrap(), 0.0, "{b}");
    }
    // -0.5EV を戻すゲインは +0.5EV、色かぶりは無い
    let dark = block(&v, 1);
    assert!((dark["exposure_stops"].as_f64().unwrap() - 0.5).abs() < 0.03);
    assert!((dark["estimate"]["cast"].as_f64().unwrap() - 1.0).abs() < 0.02);
    // 色温度の違いは逆向きのゲインで戻る
    let gain = block(&v, 2)["gain"].as_array().unwrap();
    assert!(
        (gain[0].as_f64().unwrap() - 1.0 / 1.10).abs() < 0.02,
        "{gain:?}"
    );
    assert!(
        (gain[2].as_f64().unwrap() - 1.0 / 0.88).abs() < 0.03,
        "{gain:?}"
    );

    // 基準は動かさない。寄せた項目は動く
    assert_eq!(
        bytes(dir.path(), "out/a.png"),
        bytes(dir.path(), "plain/a.png")
    );
    assert_ne!(
        bytes(dir.path(), "out/b.png"),
        bytes(dir.path(), "plain/b.png")
    );
}

/// 色違い・濃淡違いの商品は寄せない。画素は 1 つも動かず、警告が理由を言う。
#[test]
fn a_different_product_is_left_alone_and_reported() {
    let dir = TempDir::new().unwrap();
    write_png(dir.path(), "a.png", &shot(RED, PAPER, SAME));
    // 青い色違い（要る補正が大きすぎる）
    write_png(
        dir.path(),
        "blue.png",
        &shot([0.20, 0.25, 0.75], PAPER, SAME),
    );
    // 濃い色違い（露出違いと同じ形の差だが、背景は動いていない）
    write_png(
        dir.path(),
        "deep.png",
        &shot(RED.map(|c| c * 0.6), PAPER, SAME),
    );
    let inputs = ["a", "blue", "deep"];
    ok(&spec(dir.path(), "plain.json", "", "plain", &inputs));
    let v = ok(&spec(
        dir.path(),
        "set.json",
        r#"{"match_color":"apply"}"#,
        "out",
        &inputs,
    ));

    let set = &v["set"]["match_color"];
    assert_eq!(set["applied"], 0, "{set}");
    assert_eq!(set["skipped"], 2, "{set}");
    assert_eq!(set["mismatched"], 2, "{set}");
    assert_eq!(set["delta_e_before"], set["delta_e_after"], "{set}");

    for (i, name, reason) in [
        (1, "blue", "gain_out_of_range"),
        (2, "deep", "background_disagrees"),
    ] {
        let b = block(&v, i);
        assert_eq!(b["status"], "skipped", "{b}");
        assert_eq!(b["reason"], reason, "{b}");
        assert_eq!(b["gain"], serde_json::json!([1.0, 1.0, 1.0]), "{b}");
        assert_eq!(b["delta_e_before"], b["delta_e_after"], "{b}");
        assert_eq!(
            item_codes(&v, i),
            ["MATCH_COLOR_SKIPPED", "SET_COLOR_MISMATCH"],
            "{}",
            v["results"][i]["result"]["warnings"]
        );
        let skipped = v["results"][i]["result"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["code"] == "MATCH_COLOR_SKIPPED")
            .unwrap();
        assert_eq!(skipped["data"]["reason"], reason, "{skipped}");
        assert_eq!(
            bytes(dir.path(), &format!("out/{name}.png")),
            bytes(dir.path(), &format!("plain/{name}.png")),
            "{name} が動いた"
        );
    }
}

/// `measure` は測って報告するだけで、どの画素も動かさない。
#[test]
fn measure_reports_the_spread_and_moves_nothing() {
    let dir = TempDir::new().unwrap();
    variants(dir.path());
    let inputs = ["a", "b", "c"];
    ok(&spec(dir.path(), "plain.json", "", "plain", &inputs));
    let v = ok(&spec(
        dir.path(),
        "set.json",
        r#"{"match_color":"measure"}"#,
        "out",
        &inputs,
    ));
    let set = &v["set"]["match_color"];
    assert_eq!(set["mode"], "measure");
    assert_eq!(set["applied"], 0);
    assert_eq!(set["skipped"], 0);
    assert_eq!(set["mismatched"], 2, "{set}");
    assert_eq!(set["delta_e_before"], set["delta_e_after"]);
    for i in [1, 2] {
        assert_eq!(block(&v, i)["status"], "measured");
        assert_eq!(item_codes(&v, i), ["SET_COLOR_MISMATCH"]);
        // 当てていなくても、要る量の見積もりは返る
        assert!(block(&v, i)["estimate"]["gain"].is_array());
    }
    for name in inputs {
        assert_eq!(
            bytes(dir.path(), &format!("out/{name}.png")),
            bytes(dir.path(), &format!("plain/{name}.png")),
            "{name} が動いた"
        );
    }
}

/// 書かなければ何も足されない。`off` も、`align` だけの set も同じ。
#[test]
fn nothing_appears_unless_it_is_asked_for() {
    let dir = TempDir::new().unwrap();
    variants(dir.path());
    let inputs = ["a", "b"];
    let plain = ok(&spec(dir.path(), "plain.json", "", "out", &inputs));
    assert!(plain.get("set").is_none(), "{plain}");
    assert!(plain["results"][0]["result"].get("match_color").is_none());

    let aligned = ok(&spec(
        dir.path(),
        "aligned.json",
        r#"{"align":"height"}"#,
        "out",
        &inputs,
    ));
    let off = ok(&spec(
        dir.path(),
        "off.json",
        r#"{"align":"height","match_color":"off"}"#,
        "out",
        &inputs,
    ));
    assert!(aligned["set"].get("match_color").is_none(), "{aligned}");
    assert!(aligned["results"][1]["result"].get("match_color").is_none());
    // spec のファイル名だけが違う
    let same = |mut v: Value| {
        v.as_object_mut().unwrap().remove("spec");
        without_time(v)
    };
    assert_eq!(same(aligned), same(off));
}

/// 基準は明示でき、大きさの揃えと一緒に書ける。
#[test]
fn the_reference_can_be_named_and_combined_with_align() {
    let dir = TempDir::new().unwrap();
    variants(dir.path());
    let v = ok(&spec(
        dir.path(),
        "set.json",
        r#"{"align":"height","match_color":"apply","color_reference":"b.png"}"#,
        "out",
        &["a", "b", "c"],
    ));
    assert_eq!(v["set"]["align"], "height", "{}", v["set"]);
    let set = &v["set"]["match_color"];
    assert!(set["reference"].as_str().unwrap().ends_with("b.png"));
    assert_eq!(set["applied"], 2, "{set}");
    assert_eq!(block(&v, 1)["status"], "reference");
    // 明るい a を暗い b へ寄せるので、露出は下がる
    assert_eq!(block(&v, 0)["status"], "applied");
    assert!((block(&v, 0)["exposure_stops"].as_f64().unwrap() + 0.5).abs() < 0.03);
    // 結果の並びは spec の並びのまま
    assert!(
        v["results"][0]["input"]
            .as_str()
            .unwrap()
            .ends_with("a.png")
    );

    let (code, bad) = batch(
        &spec(
            dir.path(),
            "bad.json",
            r#"{"match_color":"apply","color_reference":"nowhere.png"}"#,
            "out",
            &["a", "b"],
        ),
        &[],
    );
    assert_eq!(code, 2, "{bad}");
    assert_eq!(bad["error"]["code"], "INVALID_SET", "{bad}");
}

/// 背景が白く飛んでいると、撮影条件の違いを裏づけられないので寄せない。
#[test]
fn a_blown_background_cannot_vouch_for_the_change() {
    let dir = TempDir::new().unwrap();
    write_png(dir.path(), "a.png", &shot(RED, 1.2, SAME));
    write_png(dir.path(), "b.png", &shot(RED, 1.2, [0.80; 3]));
    let v = ok(&spec(
        dir.path(),
        "set.json",
        r#"{"match_color":"apply"}"#,
        "out",
        &["a", "b"],
    ));
    let b = block(&v, 1);
    assert_eq!(b["status"], "skipped", "{b}");
    assert_eq!(b["reason"], "background_unusable", "{b}");
    assert!(b["estimate"]["background_disagreement"].is_null(), "{b}");
    assert_eq!(
        item_codes(&v, 1),
        ["MATCH_COLOR_SKIPPED", "SET_COLOR_MISMATCH"]
    );
}

/// 名指しした基準が失敗したら、色は測らない。残りの項目は普通に処理する。
#[test]
fn a_failed_reference_is_said_once_for_the_whole_run() {
    let dir = TempDir::new().unwrap();
    variants(dir.path());
    let (code, v) = batch(
        &spec(
            dir.path(),
            "set.json",
            r#"{"match_color":"apply","color_reference":"missing.png"}"#,
            "out",
            &["missing", "b", "c"],
        ),
        &[],
    );
    assert_ne!(code, 0, "{v}");
    assert_eq!(codes(&v), ["SET_COLOR_NOT_MEASURED"], "{}", v["warnings"]);
    let warning = &v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "SET_COLOR_NOT_MEASURED")
        .unwrap();
    assert_eq!(warning["data"]["reason"], "failed", "{warning}");
    assert!(v.get("set").is_none(), "{v}");
    assert_eq!(v["results"][1]["status"], "ok", "{v}");
    assert!(v["results"][1]["result"].get("match_color").is_none());
    assert!(dir.path().join("out/b.png").exists());
}

/// `--fail-on` で色差を門にできる。寄せられなかった項目だけが落ちる。
#[test]
fn the_colour_difference_can_be_gated() {
    let dir = TempDir::new().unwrap();
    write_png(dir.path(), "a.png", &shot(RED, PAPER, SAME));
    write_png(dir.path(), "b.png", &shot(RED, PAPER, DARK));
    write_png(
        dir.path(),
        "deep.png",
        &shot(RED.map(|c| c * 0.6), PAPER, SAME),
    );
    let path = dir.path().join("gate.json");
    std::fs::write(
        &path,
        r#"{"set":{"match_color":"apply"},
            "defaults":{"format":"png","fail_on":"match_color_delta_e>2"},
            "items":[{"input":"a.png","output":"out/a.png"},
                     {"input":"b.png","output":"out/b.png"},
                     {"input":"deep.png","output":"out/deep.png"}]}"#,
    )
    .unwrap();
    let (code, v) = batch(&path, &[]);
    assert_eq!(code, 5, "{v}");
    let check = |i: usize| v["results"][i]["result"]["compliance"]["checks"][0].clone();
    for i in [0, 1] {
        assert_eq!(check(i)["name"], "match_color_delta_e", "{}", check(i));
        assert_eq!(check(i)["status"], "pass", "{}", check(i));
    }
    assert_eq!(check(2)["status"], "fail", "{}", check(2));
    assert_eq!(check(2)["code"], "SET_COLOR_MISMATCH", "{}", check(2));
    assert_eq!(check(2)["actual"], block(&v, 2)["delta_e_after"]);

    // セットの外では測れない。測れなかったものを合格にしない
    let out = kiri()
        .args([
            "cutout",
            dir.path().join("a.png").to_str().unwrap(),
            "-o",
            dir.path().join("solo.png").to_str().unwrap(),
            "--json",
            "--fail-on",
            "match_color_delta_e>2",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(5));
    let solo = json_stdout(&out);
    assert_eq!(solo["compliance"]["checks"][0]["status"], "unmeasurable");
}

/// スレッド数にも並列度にも依らず、同じ出力と同じ JSON になる。
#[test]
fn the_result_does_not_depend_on_threads() {
    let dir = TempDir::new().unwrap();
    variants(dir.path());
    write_png(
        dir.path(),
        "blue.png",
        &shot([0.20, 0.25, 0.75], PAPER, SAME),
    );
    let inputs = ["a", "b", "c", "blue"];
    let run = |threads: &str, jobs: &str, out: &str| -> Value {
        let path = spec(
            dir.path(),
            "set.json",
            r#"{"match_color":"apply"}"#,
            out,
            &inputs,
        );
        let output = kiri()
            .env("RAYON_NUM_THREADS", threads)
            .args([
                "batch",
                path.to_str().unwrap(),
                "--json",
                "--force",
                "--jobs",
                jobs,
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout)
            .unwrap()
            .replace(&format!("{out}/"), "OUT/");
        without_time(serde_json::from_str(&text).unwrap())
    };
    let one = run("1", "1", "one");
    let many = run("4", "3", "many");
    assert_eq!(one, many);
    for name in inputs {
        assert_eq!(
            bytes(dir.path(), &format!("one/{name}.png")),
            bytes(dir.path(), &format!("many/{name}.png")),
            "{name}"
        );
    }
}

/// schema は 3 つの code を remedy つきで、項目と門の綴りを配る。
#[test]
fn the_schema_publishes_the_codes_and_the_fields() {
    let out = kiri().args(["schema", "--json"]).output().unwrap();
    let v = json_stdout(&out);
    for code in NEW_CODES {
        let entry = v["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["code"] == code)
            .unwrap_or_else(|| panic!("{code} が schema に無い"));
        assert!(
            !entry["remedy"].as_str().unwrap_or_default().is_empty(),
            "{code} に remedy が無い"
        );
    }
    let fields = v["fields"].as_array().unwrap();
    let field = |path: &str| {
        fields
            .iter()
            .find(|f| f["path"] == path)
            .unwrap_or_else(|| panic!("{path} が fields に無い"))
    };
    for path in [
        "set.match_color.mode",
        "set.match_color.reference",
        "set.match_color.delta_e_before",
        "set.match_color.delta_e_after",
        "results[].result.match_color.status",
        "results[].result.match_color.reason",
        "results[].result.match_color.gain",
        "results[].result.match_color.gamma",
        "results[].result.match_color.shift",
        "set.match_color.reference_source",
        "set.match_color.reference_selection",
    ] {
        assert_eq!(field(path)["appears_in"], serde_json::json!(["batch"]));
    }
    // しきい値は実装の定数のまま配る
    let warns = &field("results[].result.match_color.delta_e_after")["warns"][0];
    assert_eq!(warns["code"], "SET_COLOR_MISMATCH", "{warns}");
    assert_eq!(
        warns["threshold"].as_f64().unwrap(),
        kiri::color::match_color::MISMATCH_DELTA_E
    );
    assert!(
        kiri::compliance::FAIL_ON_METRICS.contains(&"match_color_delta_e"),
        "--fail-on に色差の指標が無い"
    );
}

/// 階調の違い（明るさで倍率が変わる差）を、背景ごと掛かった撮影条件として写す。
fn shot_tone(albedo: [f32; 3], paper: f32, gamma: f32) -> RgbaImage {
    let (w, h) = (480u32, 480u32);
    RgbaImage::from_fn(w, h, |x, y| {
        let inside = x >= w / 4 && x < w * 3 / 4 && y >= h / 4 && y < h * 3 / 4;
        let rgb = if inside {
            let shade = 0.25 + 0.15 * (hash(x / 12, y / 12, 1) % 6) as f32;
            let grain = 1.0 + ((hash(x, y, 2) % 21) as f32 - 10.0) / 400.0;
            albedo.map(|c| c * shade * grain)
        } else {
            [paper; 3]
        };
        let [r, g, b] = [0, 1, 2].map(|i| encode(rgb[i].powf(gamma)));
        Rgba([r, g, b, 255])
    })
}

/// 基準を省くと、セットの真ん中にいる項目を選ぶ。先頭に色違いが居ても、
/// それを基準にして全点を見送ることはしない（Phase 41）。
#[test]
fn the_reference_is_picked_from_the_middle_of_the_set() {
    let dir = TempDir::new().unwrap();
    variants(dir.path());
    write_png(
        dir.path(),
        "blue.png",
        &shot([0.20, 0.25, 0.75], PAPER, SAME),
    );
    let inputs = ["blue", "b", "a", "c"];
    let v = ok(&spec(
        dir.path(),
        "auto.json",
        r#"{"match_color":"apply"}"#,
        "auto",
        &inputs,
    ));
    let set = &v["set"]["match_color"];
    assert_eq!(set["reference_source"], "auto", "{set}");
    assert!(
        set["reference"].as_str().unwrap().ends_with("a.png"),
        "{set}"
    );
    assert_eq!(set["reference_selection"]["measured"], 4, "{set}");
    assert_eq!(set["reference_selection"]["compatible"], 2, "{set}");
    assert_eq!(set["applied"], 2, "{set}");
    assert_eq!(block(&v, 0)["reason"], "gain_out_of_range");
    assert_eq!(block(&v, 2)["status"], "reference");

    // "auto" と書いても同じ。名指しすれば選ばない
    let named = ok(&spec(
        dir.path(),
        "named.json",
        r#"{"match_color":"apply","color_reference":"a.png"}"#,
        "named",
        &inputs,
    ));
    assert_eq!(named["set"]["match_color"]["reference_source"], "specified");
    assert!(named["set"]["match_color"]["reference_selection"].is_null());
    // 選んだ基準が同じなら、項目の結果も出力も名指ししたときと同じ
    for (i, name) in inputs.iter().enumerate() {
        assert_eq!(
            without_time(v["results"][i]["result"]["match_color"].clone()),
            without_time(named["results"][i]["result"]["match_color"].clone()),
            "{name}"
        );
        assert_eq!(
            bytes(dir.path(), &format!("auto/{name}.png")),
            bytes(dir.path(), &format!("named/{name}.png")),
            "{name}"
        );
    }
    let explicit = ok(&spec(
        dir.path(),
        "explicit.json",
        r#"{"match_color":"apply","color_reference":"auto"}"#,
        "explicit",
        &inputs,
    ));
    assert_eq!(
        explicit["set"]["match_color"]["reference"],
        v["set"]["match_color"]["reference"]
    );
}

/// 露出の外れた 1 枚が先頭に居ても、基準にはならない。
#[test]
fn an_exposure_outlier_is_not_the_reference() {
    let dir = TempDir::new().unwrap();
    let bright = [2f32.powf(1.0); 3];
    let slight = [2f32.powf(-0.3); 3];
    write_png(dir.path(), "bright.png", &shot(RED, 0.4, bright));
    write_png(dir.path(), "a.png", &shot(RED, 0.4, SAME));
    write_png(dir.path(), "s.png", &shot(RED, 0.4, slight));
    write_png(dir.path(), "c.png", &shot(RED, 0.4, WARM));
    let v = ok(&spec(
        dir.path(),
        "set.json",
        r#"{"match_color":"apply"}"#,
        "out",
        &["bright", "a", "s", "c"],
    ));
    let set = &v["set"]["match_color"];
    assert_eq!(set["reference_source"], "auto", "{set}");
    assert!(
        !set["reference"].as_str().unwrap().ends_with("bright.png"),
        "{set}"
    );
    assert_eq!(set["applied"], 3, "{set}");
}

/// 全点が互いに色違いなら真ん中は無いので、先頭を基準にする。
#[test]
fn a_set_with_nothing_in_common_falls_back_to_the_first() {
    let dir = TempDir::new().unwrap();
    write_png(dir.path(), "a.png", &shot(RED, PAPER, SAME));
    write_png(
        dir.path(),
        "blue.png",
        &shot([0.20, 0.25, 0.75], PAPER, SAME),
    );
    write_png(
        dir.path(),
        "green.png",
        &shot([0.20, 0.70, 0.25], PAPER, SAME),
    );
    let v = ok(&spec(
        dir.path(),
        "set.json",
        r#"{"match_color":"apply"}"#,
        "out",
        &["a", "blue", "green"],
    ));
    let set = &v["set"]["match_color"];
    assert_eq!(set["reference_source"], "first", "{set}");
    assert!(
        set["reference"].as_str().unwrap().ends_with("a.png"),
        "{set}"
    );
    assert_eq!(set["reference_selection"]["compatible"], 0, "{set}");
    assert_eq!(set["applied"], 0, "{set}");
}

/// 階調の違いは、対角ゲインの代わりに階調の写像で寄せる（Phase 41）。
#[test]
fn a_tone_difference_is_matched_with_a_curve() {
    let dir = TempDir::new().unwrap();
    write_png(dir.path(), "a.png", &shot_tone(RED, PAPER, 1.0));
    write_png(dir.path(), "g.png", &shot_tone(RED, PAPER, 1.1));
    let v = ok(&spec(
        dir.path(),
        "set.json",
        r#"{"match_color":"apply","color_reference":"a.png"}"#,
        "out",
        &["a", "g"],
    ));
    let b = block(&v, 1);
    assert_eq!(b["status"], "applied", "{b}");
    let gamma = b["gamma"].as_f64().unwrap();
    assert!((gamma - 1.0 / 1.1).abs() < 0.03, "{b}");
    assert_eq!(b["estimate"]["tone"]["chosen"], true, "{b}");
    assert_eq!(b["estimate"]["gamma"], b["gamma"], "{b}");
    let (before, after) = (
        b["delta_e_before"].as_f64().unwrap(),
        b["delta_e_after"].as_f64().unwrap(),
    );
    assert!(after < 1.0 && after < before / 2.0, "{b}");
    // 露出だけの違いは、これまでどおり対角ゲインで寄せる
    variants(dir.path());
    let v = ok(&spec(
        dir.path(),
        "plain.json",
        r#"{"match_color":"apply","color_reference":"a.png"}"#,
        "plain",
        &["a", "b"],
    ));
    let b = block(&v, 1);
    assert_eq!(b["status"], "applied", "{b}");
    assert_eq!(b["gamma"], 1.0, "{b}");
    assert_eq!(b["estimate"]["tone"]["chosen"], false, "{b}");
}
