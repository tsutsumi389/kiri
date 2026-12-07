//! batch の `compose`（Phase 49）。切り抜いた項目ごとに、ひな形の 1 枚を組む。
//!
//! **字体を使わない。** ひな形の層は画像と図形だけにして、どの機械でも走らせる。
//! 文字の層の差し替えは、図形の層の差し替えと同じ 1 本（層の `id` で引いて
//! キーを上書きする）を通る。

use super::*;
use crate::batch::batch_fixture;

/// 商品の層と、項目ごとに色を変える札の層を持つひな形。
const LAYOUT: &str = r##"{"canvas":{"width":320,"height":160,"background":"#ffffff"},
    "layers":[
      {"id":"badge","type":"shape","rect":[10,10,80,40],"color":"#000000"},
      {"id":"subject","type":"image","role":"subject","rect":[160,10,150,140]}]}"##;

fn setup(spec: &str) -> (TempDir, PathBuf) {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 2);
    std::fs::write(dir.path().join("banner.json"), LAYOUT).unwrap();
    let spec = write_spec(dir.path(), spec);
    (dir, spec)
}

fn spec_with(template: &str, items: &str) -> String {
    format!(
        r#"{{"defaults":{{"canvas":"200x200","format":"png"}},
            "compose":[{template}],
            "items":[{items}]}}"#
    )
}

const TEMPLATE: &str = r#"{"name":"banner","layout":"banner.json","subject":"subject","output":"out/{stem}_banner.png"}"#;

const ITEMS: &str = r#"{"input":"p0.png","output":"out/a.png"},
                       {"input":"p1.png","output":"out/b.png"}"#;

fn error_code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

/// 項目ごとに、切り抜いた出力を商品の層へ差し込んだ 1 枚が組まれる。
#[test]
fn each_item_is_composed_with_its_own_cutout() {
    let (dir, spec) = setup(&spec_with(TEMPLATE, ITEMS));
    let out = run_batch(&spec, &[]);
    let v = json_stdout(&out);
    assert_eq!(out.status.code(), Some(0), "{v}");
    assert_eq!(v["succeeded"], 2);

    for (r, stem) in v["results"].as_array().unwrap().iter().zip(["a", "b"]) {
        let composed = r["compose"].as_array().expect("compose[] がある");
        assert_eq!(composed.len(), 1);
        let c = &composed[0];
        assert_eq!(c["name"], "banner");
        assert_eq!(c["status"], "ok");
        let path = dir.path().join(format!("out/{stem}_banner.png"));
        assert!(path.exists(), "{} が書かれていない", path.display());
        assert_eq!(c["result"]["output"]["width"], 320);
        let image = image::open(&path).unwrap().to_rgba8();
        // 商品の層の枠の中に、白でない画素（差し込んだ切り抜き）がある
        let painted = (160..310)
            .flat_map(|x| (10..150).map(move |y| (x, y)))
            .any(|(x, y)| image.get_pixel(x, y).0[..3] != [255, 255, 255]);
        assert!(painted, "商品の層に何も描かれていない");
    }
}

/// 項目ごとの上書きは層の `id` で引き、`false` はその項目で組まない。
#[test]
fn an_item_can_override_a_layer_or_opt_out() {
    let items = r##"{"input":"p0.png","output":"out/a.png",
                      "compose":{"banner":{"layers":{"badge":{"color":"#ff0000"}}}}},
                     {"input":"p1.png","output":"out/b.png","compose":{"banner":false}}"##;
    let (dir, spec) = setup(&spec_with(TEMPLATE, items));
    let out = run_batch(&spec, &[]);
    let v = json_stdout(&out);
    assert_eq!(out.status.code(), Some(0), "{v}");

    let a = image::open(dir.path().join("out/a_banner.png"))
        .unwrap()
        .to_rgba8();
    assert_eq!(
        a.get_pixel(20, 20).0,
        [255, 0, 0, 255],
        "札の色が上書きされていない"
    );
    assert_eq!(v["results"][1]["compose"], serde_json::json!([]));
    assert!(!dir.path().join("out/b_banner.png").exists());
}

/// 項目ごとの `output` はテンプレートより強い。
#[test]
fn an_item_output_overrides_the_template() {
    let items = r#"{"input":"p0.png","output":"out/a.png",
                     "compose":{"banner":{"output":"special/hero.png"}}}"#;
    let (dir, spec) = setup(&spec_with(TEMPLATE, items));
    let out = run_batch(&spec, &[]);
    assert_eq!(out.status.code(), Some(0), "{}", json_stdout(&out));
    assert!(dir.path().join("special/hero.png").exists());
}

/// spec の誤りは 1 枚も切り抜く前に断る（同じ誤りを項目数ぶん返さない）。
#[test]
fn spec_mistakes_are_refused_before_anything_is_cut_out() {
    let cases: &[(&str, &str, &str)] = &[
        (
            TEMPLATE,
            r##"{"input":"p0.png","output":"out/a.png",
                "compose":{"banner":{"layers":{"badgee":{"color":"#ff0000"}}}}}"##,
            "SPEC_INVALID",
        ),
        (
            TEMPLATE,
            r#"{"input":"p0.png","output":"out/a.png","compose":{"baner":false}}"#,
            "SPEC_UNKNOWN_FIELD",
        ),
        (
            TEMPLATE,
            r#"{"input":"p0.png","output":"out/a.png",
                "compose":{"banner":{"layers":{"subject":{"source":"x.png"}}}}}"#,
            "SPEC_INVALID",
        ),
        (
            TEMPLATE,
            r#"{"input":"p0.png","output":"out/a.png",
                "compose":{"banner":{"layers":{"badge":{"type":"image"}}}}}"#,
            "SPEC_INVALID",
        ),
        (
            TEMPLATE,
            r##"{"input":"p0.png","output":"out/a.png",
                "compose":{"banner":{"layers":{"badge":{"colour":"#ff0000"}}}}}"##,
            "SPEC_UNKNOWN_FIELD",
        ),
        (
            r#"{"name":"banner","layout":"banner.json","subject":"badge","output":"out/{stem}_x.png"}"#,
            ITEMS,
            "SPEC_INVALID",
        ),
        (
            r#"{"name":"banner","layout":"banner.json","subject":"subjet","output":"out/{stem}_x.png"}"#,
            ITEMS,
            "SPEC_INVALID",
        ),
        (
            r#"{"name":"banner","layout":"banner.json","output":"out/{sku}.png"}"#,
            ITEMS,
            "SPEC_INVALID",
        ),
        (
            r#"{"name":"banner","layout":"banner.json","subject":"subject","output":"out/banner.png"}"#,
            ITEMS,
            "SIDE_OUTPUT_CONFLICT",
        ),
        (
            r#"{"name":"banner","layout":"banner.json","subject":"subject","output":"out/{stem}.png"}"#,
            ITEMS,
            "SIDE_OUTPUT_CONFLICT",
        ),
        (
            r#"{"name":"banner","layout":"banner.json","subject":"subject","output":"out/{stem}.bmp"}"#,
            ITEMS,
            "UNKNOWN_OUTPUT_FORMAT",
        ),
        (
            r#"{"name":"banner","layout":"missing.json","output":"out/{stem}_x.png"}"#,
            ITEMS,
            "SPEC_UNREADABLE",
        ),
        (
            r#"{"name":"banner","layout":"banner.json","output":"out/{stem}_x.png","profile":"amazon"}"#,
            ITEMS,
            "UNKNOWN_PROFILE",
        ),
        (
            r#"{"name":"banner","layout":"banner.json","output":"out/{stem}_x.png","fail_on":"halo_ratio>0.1"}"#,
            ITEMS,
            "INVALID_FAIL_ON",
        ),
        (
            r#"{"name":"banner","layout":"banner.json","output":"out/{stem}_x.png","fial_on":"default"}"#,
            ITEMS,
            "SPEC_UNKNOWN_FIELD",
        ),
    ];
    for (template, items, code) in cases {
        let (dir, spec) = setup(&spec_with(template, items));
        let out = run_batch(&spec, &[]);
        let v = json_stdout(&out);
        assert_eq!(error_code(&v), *code, "{template} / {items}: {v}");
        assert!(
            !dir.path().join("out").exists(),
            "断る前に書いている: {template} / {items}"
        );
    }
}

/// 最上位の `compose` が無いのに項目が `compose` を書けば断る。
#[test]
fn an_item_compose_without_templates_is_refused() {
    let spec = r#"{"items":[{"input":"p0.png","output":"out/a.png","compose":{"banner":false}}]}"#;
    let (_dir, spec) = setup(spec);
    let v = json_stdout(&run_batch(&spec, &[]));
    assert_eq!(error_code(&v), "SPEC_INVALID", "{v}");
}

/// `--dry-run` では組まない（差し込む切り抜きが書かれない）。書く先だけを返す。
#[test]
fn a_dry_run_plans_the_compositions_without_writing() {
    let (dir, spec) = setup(&spec_with(TEMPLATE, ITEMS));
    let out = run_batch(&spec, &["--dry-run"]);
    let v = json_stdout(&out);
    assert_eq!(out.status.code(), Some(0), "{v}");
    let c = &v["results"][0]["compose"][0];
    assert_eq!(c["status"], "planned");
    assert!(c["output"].as_str().unwrap().ends_with("a_banner.png"));
    assert!(c.get("result").is_none());
    assert!(!dir.path().join("out").exists());
}

/// 組めなかった 1 枚がある項目は失敗に数える。切り抜きの結果は残す。
#[test]
fn a_composition_that_fails_fails_its_item() {
    let layout = r##"{"canvas":{"width":320,"height":160},
        "layers":[
          {"id":"logo","type":"image","role":"decoration","source":"missing.png","rect":[0,0,50,50]},
          {"id":"subject","type":"image","role":"subject","rect":[160,10,150,140]}]}"##;
    let (dir, spec) = setup(&spec_with(TEMPLATE, ITEMS));
    std::fs::write(dir.path().join("banner.json"), layout).unwrap();
    let out = run_batch(&spec, &[]);
    let v = json_stdout(&out);
    assert_eq!(out.status.code(), Some(4), "{v}");
    assert_eq!(v["failed"], 2);
    let r = &v["results"][0];
    assert_eq!(r["status"], "error");
    assert!(
        r["result"]["outputs"].is_array(),
        "切り抜きの結果が消えている"
    );
    assert_eq!(r["compose"][0]["status"], "error");
    assert_eq!(r["error"], r["compose"][0]["error"]);
    assert!(dir.path().join("out/a.png").exists());
}

/// ひな形の `fail_on` に触れた 1 枚は、項目を不合格にする（exit 5）。
#[test]
fn a_composition_that_breaks_its_gate_rejects_its_item() {
    let layout = r##"{"canvas":{"width":320,"height":160},"safe_area":[0,0,100,100],
        "layers":[{"id":"subject","type":"image","role":"subject","rect":[160,10,150,140]}]}"##;
    let template = r#"{"name":"banner","layout":"banner.json","subject":"subject",
                       "output":"out/{stem}_banner.png","fail_on":"outside_safe_area"}"#;
    let (dir, spec) = setup(&spec_with(template, ITEMS));
    std::fs::write(dir.path().join("banner.json"), layout).unwrap();
    let out = run_batch(&spec, &[]);
    let v = json_stdout(&out);
    assert_eq!(out.status.code(), Some(5), "{v}");
    assert_eq!(v["rejected"], 2);
    assert_eq!(v["results"][0]["status"], "rejected");
    assert_eq!(v["results"][0]["compose"][0]["status"], "rejected");
    assert_eq!(
        v["results"][0]["compose"][0]["result"]["compliance"]["passed"],
        false
    );
}

/// `--state` は組んだ 1 枚まで含めて飛ばし、組んだ 1 枚が消えるか layout が
/// 変われば、その項目をやり直す。
#[test]
fn the_state_covers_the_compositions() {
    let (dir, spec) = setup(&spec_with(TEMPLATE, ITEMS));
    let state = dir.path().join("run.state");
    let state_arg = ["--state", state.to_str().unwrap()];

    let first = json_stdout(&run_batch(&spec, &state_arg));
    assert_eq!(first["skipped"], 0, "{first}");

    let second = json_stdout(&run_batch(&spec, &state_arg));
    assert_eq!(second["skipped"], 2, "{second}");
    assert_eq!(
        first["results"][0]["compose"], second["results"][0]["compose"],
        "飛ばした項目が前回の compose を返していない"
    );

    std::fs::remove_file(dir.path().join("out/b_banner.png")).unwrap();
    let third = json_stdout(&run_batch(&spec, &state_arg));
    assert_eq!(third["skipped"], 1, "{third}");
    assert!(dir.path().join("out/b_banner.png").exists());

    std::fs::write(
        dir.path().join("banner.json"),
        LAYOUT.replace("#000000", "#0000ff"),
    )
    .unwrap();
    let fourth = json_stdout(&run_batch(&spec, &state_arg));
    assert_eq!(
        fourth["skipped"], 0,
        "layout を変えたのに飛ばした: {fourth}"
    );
}
