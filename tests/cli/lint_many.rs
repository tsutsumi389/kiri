//! `kiri lint` をまとめて回す（Phase 40）

use super::profile::{conforming_side, flat_product, lint, profile_rules, write_conforming};
use super::*;

/// `kiri lint` に引数をそのまま渡し、終了コードと stdout の JSON を返す。
fn lint_args(args: &[&str]) -> (i32, Value) {
    let mut all = vec!["lint"];
    all.extend_from_slice(args);
    all.push("--json");
    let out = kiri().args(&all).output().unwrap();
    (out.status.code().unwrap(), json_stdout(&out))
}

/// 合格 1 枚・不合格 1 枚・壊れた 1 枚・対象外 2 つ・下の階層に 1 枚、のフォルダ。
///
/// 不合格は**占有率だけ**を外す（規格を満たした素材から fill だけ小さくする）。
fn mixed_catalog(dir: &Path) -> PathBuf {
    let rules = profile_rules("amazon");
    let side = conforming_side(&rules);
    let cat = dir.join("catalog");
    std::fs::create_dir_all(cat.join("sub")).unwrap();
    write_conforming(&cat, "a_ok.png", &rules);
    write_srgb_png(
        &cat,
        "b_small.png",
        &flat_product(side, side, 0.3, [255, 255, 255], 255),
    );
    std::fs::write(cat.join("c_broken.jpg"), b"this is not an image").unwrap();
    std::fs::write(cat.join("notes.txt"), b"not an image").unwrap();
    std::fs::write(cat.join(".hidden.png"), b"resource fork").unwrap();
    write_conforming(&cat.join("sub"), "d_deep.png", &rules);
    cat
}

fn statuses(v: &Value) -> Vec<(String, String)> {
    v["results"]
        .as_array()
        .unwrap_or_else(|| panic!("results が配列ではない: {v}"))
        .iter()
        .map(|r| {
            let input = r["input"].as_str().unwrap();
            let name = Path::new(input).file_name().unwrap().to_string_lossy();
            (name.into_owned(), r["status"].as_str().unwrap().to_string())
        })
        .collect()
}

/// フォルダを渡すと、batch と同じ語彙で数えた束が返る。**4 が 5 に優先する。**
#[test]
fn linting_a_folder_counts_like_batch() {
    let dir = fixture_dir();
    let cat = mixed_catalog(dir.path());

    let (exit, v) = lint_args(&[cat.to_str().unwrap(), "--profile", "amazon"]);
    assert_eq!(exit, 4, "読めないファイルがあるのに 4 でない: {v}");
    assert_eq!(
        statuses(&v),
        [
            ("a_ok.png".into(), "ok".into()),
            ("b_small.png".into(), "rejected".into()),
            ("c_broken.jpg".into(), "error".into()),
        ],
        "直下の画像だけを名前順に拾っていない（対象外と隠しファイルを拾った？）"
    );
    assert_eq!(v["total"], 3);
    assert_eq!(v["succeeded"], 2, "不合格も succeeded に数える");
    assert_eq!(v["failed"], 1);
    assert_eq!(v["rejected"], 1);
    assert_eq!(v["profile"]["name"], "amazon");
    assert!(
        v.get("elapsed_ms").is_none(),
        "所要時間を載せると決定的でなくなる"
    );
    assert_eq!(v["results"][2]["error"]["code"], "UNSUPPORTED_FORMAT");
    assert!(v["results"][2].get("result").is_none());

    // 条件ごとの内訳: 読めなかった 1 件はどこにも数えない
    let fill = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "fill_ratio")
        .unwrap_or_else(|| panic!("fill_ratio の内訳が無い: {v}"));
    assert_eq!(fill["pass"], 1, "{fill}");
    assert_eq!(fill["fail"], 1, "{fill}");
    for c in v["checks"].as_array().unwrap() {
        let sum: u64 = ["pass", "fail", "unmeasurable", "skipped"]
            .iter()
            .map(|k| c[k].as_u64().unwrap())
            .sum();
        assert_eq!(sum, 2, "{c}");
    }

    // --recursive で下の階層も拾う。壊れたファイルを名指しから外せば exit は 5
    let ok = cat.join("a_ok.png");
    let small = cat.join("b_small.png");
    let (exit, v) = lint_args(&[
        ok.to_str().unwrap(),
        small.to_str().unwrap(),
        "--profile",
        "amazon",
    ]);
    assert_eq!(exit, 5, "{v}");
    let (_, v) = lint_args(&[cat.to_str().unwrap(), "--recursive", "--profile", "amazon"]);
    assert_eq!(v["total"], 4);
    assert_eq!(statuses(&v)[3], ("d_deep.png".into(), "ok".into()));
}

/// 束の中の 1 件は、同じファイルを 1 枚で lint した結果そのものである。
#[test]
fn each_bundled_result_is_the_single_file_result() {
    let dir = fixture_dir();
    let cat = mixed_catalog(dir.path());
    let (_, many) = lint_args(&[cat.to_str().unwrap(), "--profile", "amazon"]);
    for item in many["results"].as_array().unwrap() {
        let input = Path::new(item["input"].as_str().unwrap());
        let (exit, one) = lint(input, "amazon");
        match item["status"].as_str().unwrap() {
            "error" => {
                assert_eq!(exit, 3);
                assert_eq!(item["error"], one["error"]);
            }
            _ => assert_eq!(item["result"], one, "{}", input.display()),
        }
    }
}

/// 形は引数の書き方で決まる。**中身が 1 枚のフォルダでも束**で、全部合格なら exit 0。
#[test]
fn a_folder_with_one_image_is_still_a_bundle() {
    let dir = fixture_dir();
    let rules = profile_rules("amazon");
    let only = write_conforming(dir.path(), "only.png", &rules);

    let (exit, v) = lint_args(&[dir.path().to_str().unwrap(), "--profile", "amazon"]);
    assert_eq!(exit, 0, "{v}");
    assert_eq!(v["total"], 1);
    assert!(
        v.get("checks").is_some() && v.get("passed").is_none(),
        "{v}"
    );

    // 同じファイルを 2 度並べても 1 度しか検査しない（2 つ以上なので束の形）
    let (_, v) = lint_args(&[
        only.to_str().unwrap(),
        only.to_str().unwrap(),
        "--profile",
        "amazon",
    ]);
    assert_eq!(v["total"], 1, "{v}");
}

/// 何も見つからなければ束を返さずに断る。「0 件、全部合格」と答えない。
#[test]
fn an_empty_folder_is_refused_rather_than_passed() {
    let dir = fixture_dir();
    std::fs::write(dir.path().join("readme.txt"), b"x").unwrap();
    let (exit, v) = lint_args(&[dir.path().to_str().unwrap(), "--profile", "amazon"]);
    assert_eq!(exit, 3, "{v}");
    assert_eq!(v["error"]["code"], "NO_IMAGES_FOUND");
    assert!(v.get("total").is_none(), "{v}");
}

/// `--jobs` は同時に見る枚数で、結果のバイト列は変えない。
#[test]
fn the_number_of_jobs_does_not_change_the_bundle() {
    let dir = fixture_dir();
    let cat = mixed_catalog(dir.path());
    let run = |jobs: &str| {
        kiri()
            .args([
                "lint",
                cat.to_str().unwrap(),
                "--recursive",
                "--profile",
                "amazon",
                "--json",
                "--jobs",
                jobs,
            ])
            .output()
            .unwrap()
            .stdout
    };
    assert_eq!(run("1"), run("4"));
}
