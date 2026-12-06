//! 探索を kiri に任せる（--optimize, Phase 15）

use super::constraints::{constraint_fixture, paint};
use super::*;

/// 探索の記録が結果 JSON に載り、**選ばれた候補と `settings` が一致する**こと。
///
/// 一致していなければ、エージェントは「表の 1 位」と「実際に書き出された絵」を
/// 別のものとして読む。`settings` は効いた値を出す規約なので、`chosen` の側が
/// 記録として意味を持つには両者が同じでなければならない。
#[test]
fn optimize_reports_every_candidate_and_agrees_with_the_settings() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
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
            "--optimize",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);

    let optimize = &v["optimize"];
    let candidates = optimize["candidates"]
        .as_array()
        .unwrap_or_else(|| panic!("candidates が配列ではない: {optimize}"));
    assert!(!candidates.is_empty(), "候補が 1 つも無い: {optimize}");
    assert_eq!(
        candidates.iter().filter(|c| c["chosen"] == true).count(),
        1,
        "選ばれた候補がちょうど 1 つでない: {optimize}"
    );
    let chosen = &optimize["chosen"];
    assert_eq!(chosen["stage"], "final", "選ばれた候補は原寸で回すべき");
    assert_eq!(chosen["tolerance"], v["settings"]["tolerance"]);
    assert_eq!(v["settings"]["optimize"], true);
    // 矩形を使わない候補が選ばれたなら applied_bbox ごと無い、という対応も見る
    assert_eq!(
        chosen["bbox"].is_null(),
        v.get("applied_bbox").is_none(),
        "chosen.bbox と applied_bbox が食い違う: {v}"
    );
    assert!(optimize["searched_at"].as_u64().unwrap() > 0, "{optimize}");
}

/// `--optimize` を渡さない実行では `optimize` ブロックごと現れない。
///
/// `null` を出すと「探索したが何も出なかった」と読める。走ったかどうかは
/// `settings.optimize` が真偽で言う（`segment` と同じ規約）。
#[test]
fn a_plain_cutout_has_no_optimize_block() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    let v = json_stdout(&out);
    assert!(v.get("optimize").is_none(), "{v}");
    assert_eq!(v["settings"]["optimize"], false);
}

/// **明示した値は探索しない。** `--tolerance 30 --optimize` は
/// 「30 に固定して残りの軸を探す」の意味になる。
///
/// 既定値と同じ 12 を明示した場合も同じでなければならない。`--tolerance` は
/// `default_value_t` を持つので、解いた後の値では区別が付かない——ここが
/// 落ちるなら `ValueSource` を見る経路が切れている。
#[test]
fn an_explicit_tolerance_is_not_searched() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");

    let tolerances = |value: &str| -> Vec<f64> {
        let out = kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--tolerance",
                value,
                "--optimize",
                "--json",
                "--force",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)["optimize"]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["tolerance"].as_f64().unwrap())
            .collect()
    };

    for value in ["30", "12"] {
        let got = tolerances(value);
        let want: f64 = value.parse().unwrap();
        assert!(
            got.iter().all(|t| *t == want),
            "--tolerance {value} を明示したのに他の値を試した: {got:?}"
        );
    }
}

/// `--dry-run` と併用できる。成果物は 1 バイトも書かれない。
#[test]
fn optimize_writes_nothing_under_dry_run() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--optimize",
            "--dry-run",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    assert_eq!(v["dry_run"], true);
    assert!(v["optimize"]["candidates"].as_array().unwrap().len() > 1);
    assert!(!output.exists(), "dry-run なのに成果物が書かれている");
}

/// spec の `optimize: true` が効き、そこに書いた値は探索の軸から外れる。
///
/// CLI 側は clap の `ValueSource` を見て「明示した」を判断するが、spec では
/// `Some` がそのまま明示である。**同じ問いに 2 つの経路で答えている**ので、
/// 片方だけが効いていないことがありうる。
#[test]
fn batch_accepts_the_optimize_key() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    write_png(dir.path(), "b.png", &img);
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"defaults":{"optimize":true},
             "items":[{"input":"a.png","output":"a.out.png"},
                      {"input":"b.png","output":"b.out.png","tolerance":30}]}"#,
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
    let v = json_stdout(&out);
    assert_eq!(v["succeeded"], 2, "{v}");
    let results = v["results"].as_array().unwrap();

    let free = &results[0]["result"];
    assert_eq!(free["settings"]["optimize"], true);
    assert!(
        free["optimize"]["candidates"].as_array().unwrap().len() > 1,
        "spec の optimize が効いていない: {}",
        free["optimize"]
    );

    let fixed = &results[1]["result"];
    let tolerances: Vec<f64> = fixed["optimize"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["tolerance"].as_f64().unwrap())
        .collect();
    assert!(
        tolerances.iter().all(|t| *t == 30.0),
        "spec に書いた tolerance が探索されている: {tolerances:?}"
    );
}

/// 色では分けられない素材では、全候補を試しても致命的な警告が残る。
///
/// **その事実そのものが報告である。** 20 通り試して駄目だったなら、残る手は
/// 素材を変えるか、色ではない手がかり（モデル）を足すかしかない。
/// 実写のキーボード（暗い机の上の黒いキーボード）がこの形で、合成では
/// 「背景と色がほとんど同じ商品が下端で見切れている」場面が同じ code を返す。
#[test]
fn an_inseparable_scene_says_that_no_candidate_was_clean() {
    let dir = fixture_dir();
    let mut img = image::RgbaImage::from_pixel(200, 200, image::Rgba([120, 118, 112, 255]));
    for y in 90..200 {
        for x in 50..150 {
            img.put_pixel(x, y, image::Rgba([126, 124, 118, 255]));
        }
    }
    let input = write_png(dir.path(), "flat.png", &img);
    let output = dir.path().join("out.png");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--optimize",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    assert!(
        has_warning(&v, "OPTIMIZE_NO_CLEAN_CANDIDATE"),
        "{:?}",
        warning_codes(&v)
    );
    assert!(
        v["optimize"]["chosen"]["score"]["fatal"].as_u64().unwrap() > 0,
        "警告は出ているのに fatal が 0: {}",
        v["optimize"]["chosen"]
    );
    let warning = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "OPTIMIZE_NO_CLEAN_CANDIDATE")
        .unwrap();
    let remaining = warning["data"]["remaining"].as_array().unwrap();
    assert!(
        !remaining.is_empty(),
        "残った code を載せていない: {warning}"
    );
    // **矩形の勧めは「手詰まり」に数えない。** BBOX_RECOMMENDED は矩形つきで
    // 次の一手を言っているので、ここに混ぜると「その矩形を渡せ」と
    // 「撮り直せ」が同じ結果に並ぶ
    assert!(
        !remaining.iter().any(|c| c == "BBOX_RECOMMENDED"),
        "矩形の勧めを手詰まりの理由に混ぜている: {warning}"
    );
}

/// `kiri schema` が `--optimize` と新しい code を配る。
///
/// **エージェントはまず schema を読む。** 載っていない code が飛んでくると、
/// 受け手は分岐を書きようがない。
#[test]
fn schema_publishes_the_optimize_option_and_its_warning() {
    let v = schema_json();
    let cutout = v["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "cutout")
        .expect("cutout がある");
    let option = cutout["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == "--optimize")
        .unwrap_or_else(|| panic!("--optimize が schema に無い: {cutout}"));
    assert_eq!(option["takes_value"], false, "フラグである");
    assert!(
        option["detail"]
            .as_str()
            .unwrap_or("")
            .contains("OPTIMIZE_NO_CLEAN_CANDIDATE"),
        "長いヘルプが code を案内していない: {option}"
    );
    assert!(
        v["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["code"] == "OPTIMIZE_NO_CLEAN_CANDIDATE"),
        "警告の一覧に code が無い"
    );
}

/// 明示した `--bbox` と `--background-model` も探索の軸から外れる。
///
/// **3 つの軸は別々の id で `ValueSource` を引いている。** 綴りを 1 つ外しても
/// clap は `None` を返すだけなので（未知の id で panic しない）、経路が切れても
/// 「明示した値が黙って探索される」という形でしか現れない。`--tolerance` は
/// `an_explicit_tolerance_is_not_searched` が見ているので、残る 2 つをここで見る。
#[test]
fn an_explicit_bbox_and_background_model_are_not_searched() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");

    let candidates = |extra: &[&str]| -> Vec<Value> {
        let mut args = vec![
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--optimize",
            "--json",
            "--force",
        ];
        args.extend_from_slice(extra);
        let out = kiri().args(&args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)["optimize"]["candidates"]
            .as_array()
            .unwrap()
            .clone()
    };

    let boxed = candidates(&["--bbox", "10,10,180,180"]);
    assert!(
        boxed
            .iter()
            .all(|c| c["bbox"] == serde_json::json!([10, 10, 180, 180])),
        "--bbox を明示したのに別の矩形を試した: {boxed:?}"
    );

    // **既定値と同じ `auto` を明示した場合も外れる。** `--background-model` は
    // `default_value_t` を持つので、値だけでは明示と既定を区別できない
    for model in ["flat", "auto"] {
        let got = candidates(&["--background-model", model]);
        assert!(
            got.iter().all(|c| c["background_model"] == model),
            "--background-model {model} を明示したのに別のモデルを試した: {got:?}"
        );
    }
}

/// 順位の第 1 項は「出た警告の数」ではなく「それ + 前景比率の崩れ」である。
///
/// **`score.fatal` は警告の数だけを出す。** `OPTIMIZE_NO_CLEAN_CANDIDATE` が
/// 数える対象と同じものでなければ、`fatal > 0` なのに警告が出ない状態が生まれ、
/// schema の notes（0 でなければ同時に出る）がそのまま嘘になる。
#[test]
fn the_collapse_flag_is_reported_apart_from_the_warning_count() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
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
            "--optimize",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);

    let fatal_codes: Vec<&str> = kiri::cutout::optimize::FATAL_CODES
        .iter()
        .map(|c| c.as_str())
        .collect();
    for c in v["optimize"]["candidates"].as_array().unwrap() {
        assert!(c["collapsed"].is_boolean(), "collapsed が真偽ではない: {c}");
        let counted = c["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|w| fatal_codes.contains(&w.as_str().unwrap()))
            .count();
        assert_eq!(
            c["score"]["fatal"].as_u64().unwrap() as usize,
            counted,
            "score.fatal が出た警告の数と食い違う: {c}"
        );
    }
    // 契約の側（schema）が数える code の一覧と実装が揃っていること
    let notes = fields_of(&schema_json())
        .into_iter()
        .find(|f| f["path"] == "optimize.chosen.score.fatal")
        .expect("optimize.chosen.score.fatal がある")["notes"]
        .as_str()
        .unwrap()
        .to_string();
    for code in &fatal_codes {
        assert!(
            notes.contains(code),
            "schema が数える code に {code} が載っていない: {notes}"
        );
    }
    // **順位の致命と警告の致命は別である。** 0 でなくても
    // OPTIMIZE_NO_CLEAN_CANDIDATE が出るとは限らないことを notes が言うこと
    assert!(
        notes.contains("OPTIMIZE_NO_CLEAN_CANDIDATE が出るとは限らない"),
        "fatal と警告の関係が誤って読める notes: {notes}"
    );
}

/// **綺麗な候補に当たったら原寸で 1 回しか回さない。**
///
/// 原寸 1 回が 24.5MP で数秒あるので、早期打ち切りが所要時間の要である。
/// `stage` が `final` の候補の数がそのまま「原寸で回した回数」なので、
/// そこを固定すれば打ち切りが効いているかを結果 JSON だけで読める。
#[test]
fn a_clean_scene_only_runs_one_candidate_at_full_size() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        noise: false,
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
            "--optimize",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    let candidates = v["optimize"]["candidates"].as_array().unwrap();
    let finals = candidates.iter().filter(|c| c["stage"] == "final").count();
    assert_eq!(
        finals, 1,
        "綺麗な素材なのに原寸で 2 回回している: {}",
        v["optimize"]
    );
    assert_eq!(v["optimize"]["chosen"]["stage"], "final");
    // 打ち切ったのだから、選ばれた候補には致命も品質の警告も無いはず
    assert_eq!(v["optimize"]["chosen"]["score"]["fatal"], 0);
    assert_eq!(v["optimize"]["chosen"]["collapsed"], false);
}

/// **1 位が原寸で商品を飲んだら打ち切らず、2 位まで回す。**
///
/// 商品を飲んだ結果は警告を 1 つも出さずに指標だけ良くなるので、`warnings`
/// だけを見ていると 1 つ目で止まってしまう。崩れは「同じ候補の探索段の
/// 前景比率」と比べて初めて分かる。
///
/// 背景と商品の色差を小さく取ると、許容量を上げた候補が商品ごと飲む。
/// 原寸でだけ飲むかどうかは素材次第なので、ここで問うのは
/// **「綺麗でない候補が 1 位なら 2 つ目も回す」**という打ち切りの条件そのもの。
#[test]
fn a_finalist_that_is_not_clean_does_not_stop_the_final_stage() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        background: [200, 198, 196],
        product: [168, 166, 164],
        noise: true,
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
            "--optimize",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    let candidates = v["optimize"]["candidates"].as_array().unwrap();
    let finals: Vec<&Value> = candidates
        .iter()
        .filter(|c| c["stage"] == "final")
        .collect();
    assert_eq!(
        finals.len(),
        2,
        "綺麗でない 1 位で打ち切っている: {}",
        v["optimize"]
    );
    // 上限は `FINALISTS`。ここが増えると 24.5MP で所要時間が目標を超える
    assert_eq!(finals.len(), kiri::cutout::optimize::FINALISTS);
    assert!(
        candidates[0]["stage"] == "final" && candidates[1]["stage"] == "final",
        "原寸で回すのは探索段の上位から順のはず: {}",
        v["optimize"]
    );
}

/// `--trimap` と `--optimize` を同時に渡せること。
///
/// **探索段は縮小版で回るので、画素ごとの指示も縮めて渡さなければならない**
/// （`Constraints::resampled`）。そこが切れていれば、指示を渡した実行で
/// 探索だけが指示の無い世界を見ることになる。寸法の食い違いは
/// `foreground_mask` の規約で黙って無視されるので、**落ちずに静かに間違う。**
#[test]
fn a_trimap_survives_the_optimize_search() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");

    let mut trimap = image::RgbaImage::from_pixel(200, 200, image::Rgba([128, 128, 128, 255]));
    paint(&mut trimap, (0, 0, 199, 19), 0);
    paint(&mut trimap, (0, 180, 199, 199), 0);
    paint(&mut trimap, (70, 70, 129, 129), 255);
    let path = write_png(dir.path(), "trimap.png", &trimap);

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--trimap",
            path.to_str().unwrap(),
            "--optimize",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    // 指示は原寸のまま報告される（最終段は原寸の指示そのままで回る）
    assert_eq!(v["constraints"]["sources"][0], "trimap");
    assert!(v["constraints"]["fg_ratio"].as_f64().unwrap() > 0.0);
    assert!(v["constraints"]["bg_ratio"].as_f64().unwrap() > 0.0);
    // 探索も走っている。指示と探索は排他ではない
    assert!(v["optimize"]["candidates"].as_array().unwrap().len() > 1);
    assert_eq!(v["settings"]["optimize"], true);
    // 確定前景は不透明のまま、確定背景は透明
    let cut = image::open(&output).unwrap().to_rgba8();
    assert_eq!(cut.get_pixel(100, 100)[3], 255, "確定前景が削られている");
    assert_eq!(cut.get_pixel(5, 5)[3], 0, "確定背景が残っている");
}
