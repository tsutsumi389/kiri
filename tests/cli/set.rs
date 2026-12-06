//! セット内のスケール・余白の統一（batch の `set`）

use super::*;

/// 「同じ商品を距離を変えて撮った」合成シーン。
///
/// `product_image` は商品を**画像に対する固定の割合**で描くので、寸法だけを
/// 変えても占有率が 1 ビットも動かない。距離の違いを作るには、小さく描いた
/// 1 枚を大きな背景の中央へ貼る——背景色は同じで雑音も切ってあるので、
/// 貼り合わせた継ぎ目は 1 画素も見えない。
fn distance_scene(canvas: u32, product: (u32, u32)) -> image::RgbaImage {
    let background = ProductSpec::default().background;
    let mut scene = image::RgbaImage::from_pixel(
        canvas,
        canvas,
        image::Rgba([background[0], background[1], background[2], 255]),
    );
    let shot = product_image(&ProductSpec {
        width: product.0,
        height: product.1,
        noise: false,
        ..Default::default()
    });
    image::imageops::overlay(
        &mut scene,
        &shot,
        i64::from((canvas - product.0) / 2),
        i64::from((canvas - product.1) / 2),
    );
    scene
}

/// 書かれた画像の中で、不透明な画素が縦に占める高さ(px)。
///
/// **報告の数値ではなく成果物そのものを測る。** `canvas.fill_ratio` が
/// 正しくても、`plan()` へ渡す経路がどこかで落ちていれば画像は揃わない。
fn written_subject_height(path: &Path) -> u32 {
    let img = image::open(path).unwrap().to_rgba8();
    let rows: Vec<u32> = (0..img.height())
        .filter(|&y| (0..img.width()).any(|x| img.get_pixel(x, y).0[3] > 0))
        .collect();
    assert!(!rows.is_empty(), "{} が全面透明", path.display());
    rows[rows.len() - 1] - rows[0] + 1
}

/// 受け入れ基準 (a) — 同じ商品を 3 通りの距離で撮ったセットを
/// `align: "height"` に掛けると、**出力上の商品高さが ±1px で揃う。**
///
/// 4 点目に**同じ商品を横に寝かせた 1 枚**を混ぜてある。縦横比が違う点が
/// 無いと、`--fill-ratio` を 1 つ書くだけでも高さは揃ってしまう
/// （正方キャンバスでは縦長の商品の高さは常に `round(CH*f)` になる）ので、
/// **この検査は `set` が何もしなくても通る。** 寝かせた 1 枚は
/// `align: "bbox"`（＝ただの `fill_ratio`）なら別の高さになるので、
/// 4 点が揃ったことが「高さで揃えた」ことの証拠になる。
#[test]
fn a_set_aligns_the_subject_height_across_shooting_distances() {
    let dir = fixture_dir();
    for (name, product) in [
        ("near.png", (280, 280)),
        ("mid.png", (200, 200)),
        ("far.png", (120, 120)),
        ("lying.png", (400, 200)),
    ] {
        write_png(dir.path(), name, &distance_scene(400, product));
    }

    let items = r#"[{"input":"near.png","output":"out/near.png"},
                    {"input":"mid.png","output":"out/mid.png"},
                    {"input":"far.png","output":"out/far.png"},
                    {"input":"lying.png","output":"out/lying.png"}]"#;
    let spec = write_spec(
        dir.path(),
        &format!(
            r#"{{"set":{{"align":"height"}},
                 "defaults":{{"canvas":"500x500","format":"png"}},
                 "items":{items}}}"#
        ),
    );
    let out = run_batch(&spec, &[]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);

    let heights: Vec<u32> = ["near", "mid", "far", "lying"]
        .iter()
        .map(|n| written_subject_height(&dir.path().join(format!("out/{n}.png"))))
        .collect();
    let (lo, hi) = (
        *heights.iter().min().unwrap(),
        *heights.iter().max().unwrap(),
    );
    assert!(hi - lo <= 1, "高さが揃っていない: {heights:?}（{v}）");

    // 目標は T * CH。報告の T からそのまま綴れる
    let target = v["set"]["fill_ratio"].as_f64().expect("set が無い") * 500.0;
    assert!(
        heights
            .iter()
            .all(|h| (f64::from(*h) - target).abs() <= 1.0),
        "目標 {target} と食い違う: {heights:?}"
    );

    // **横に寝かせた 1 枚は `bbox` 揃えなら別の高さになる。** ここが同じなら
    // 上の表明は `set` を通さなくても成り立ってしまう
    let bbox_spec = write_spec(
        dir.path(),
        &format!(
            r#"{{"set":{{"align":"bbox","fill_ratio":{}}},
                 "defaults":{{"canvas":"500x500","format":"png"}},
                 "items":[{{"input":"lying.png","output":"out/bbox.png"}}]}}"#,
            v["set"]["fill_ratio"]
        ),
    );
    let out = run_batch(&bbox_spec, &[]);
    assert_eq!(out.status.code(), Some(0));
    let by_bbox = written_subject_height(&dir.path().join("out/bbox.png"));
    assert!(
        by_bbox.abs_diff(heights[3]) > 1,
        "bbox 揃えと同じ高さになった（検査に意味が無い）: {by_bbox} vs {}",
        heights[3]
    );
}

/// 受け入れ基準 (b) — `set` を書かない実行の結果 JSON に `set` のキーは無い。
///
/// `compliance` / `optimize` と同じ規約である。**渡さない実行の結果 JSON が
/// 1 バイトも変わらない**ことが加算だけの変更の条件で、`null` を置くと
/// 「揃えていない」と「揃えられない（古い版）」が同じ形になる。
///
/// 出力そのものが変わっていないことは**既存のテストを 1 本も書き換えずに
/// 通すこと**が言う。ここはキーの有無だけを固定する。
#[test]
fn a_spec_without_set_carries_no_set_block() {
    let dir = fixture_dir();
    write_png(dir.path(), "p.png", &distance_scene(400, (200, 200)));
    let spec = write_spec(
        dir.path(),
        r#"{"defaults":{"canvas":"500x500","format":"png"},
             "items":[{"input":"p.png","output":"out/a.png"}]}"#,
    );
    let out = run_batch(&spec, &[]);
    assert_eq!(out.status.code(), Some(0));
    let v = json_stdout(&out);
    assert!(v.get("set").is_none(), "set を書いていないのに現れた: {v}");
}

/// 受け入れ基準 (c) — `align: "bbox"` は全点で `f_i = T` になる。
///
/// **`set` 無しで同じ `fill_ratio` を全項目へ書いた実行とバイト一致する。**
/// `f_i = T * min(CW/cw, CH/ch) / min(CW/cw, CH/ch) = T` なので、外接矩形を
/// 揃えるとは「同じ占有率を配る」ことそのものである。ここが食い違うなら、
/// `f_i` を綴る式か渡す経路のどちらかが壊れている。
#[test]
fn a_bbox_aligned_set_writes_the_same_bytes_as_one_fill_ratio() {
    let dir = fixture_dir();
    for (name, product) in [("a.png", (280, 280)), ("b.png", (140, 220))] {
        write_png(dir.path(), name, &distance_scene(400, product));
    }

    let by_set = write_spec(
        dir.path(),
        r#"{"set":{"align":"bbox","fill_ratio":0.7},
             "defaults":{"canvas":"500x500","format":"png"},
             "items":[{"input":"a.png","output":"set/a.png"},
                      {"input":"b.png","output":"set/b.png"}]}"#,
    );
    assert_eq!(run_batch(&by_set, &[]).status.code(), Some(0));

    let plain = dir.path().join("plain.json");
    std::fs::write(
        &plain,
        r#"{"defaults":{"canvas":"500x500","format":"png","fill_ratio":0.7},
             "items":[{"input":"a.png","output":"plain/a.png"},
                      {"input":"b.png","output":"plain/b.png"}]}"#,
    )
    .unwrap();
    assert_eq!(run_batch(&plain, &[]).status.code(), Some(0));

    for name in ["a.png", "b.png"] {
        assert_eq!(
            std::fs::read(dir.path().join("set").join(name)).unwrap(),
            std::fs::read(dir.path().join("plain").join(name)).unwrap(),
            "{name} のバイト列が食い違う"
        );
    }
}

/// 受け入れ基準 (d) — `fill_ratio` を省いた `set` の T は、全点の占有率の
/// **中央値**である。偶数個は中央 2 つの平均を採る。
///
/// 占有率は結果 JSON の `subject.normalized_bbox` から綴り直せる。pass 1 は
/// `see_background` だけを通し、pass 2 の切り抜きも同じ見立てを使うので、
/// **測り方が 2 つある余地が無い**ことをここで確かめる。
#[test]
fn the_set_target_is_the_median_of_the_measured_occupancies() {
    let dir = fixture_dir();
    for (name, product) in [
        ("a.png", (120, 120)),
        ("b.png", (200, 200)),
        ("c.png", (280, 280)),
        ("d.png", (340, 340)),
    ] {
        write_png(dir.path(), name, &distance_scene(400, product));
    }

    // 測った高さの割合を結果から集める
    let heights = |v: &Value| -> Vec<f64> {
        v["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let b = &r["result"]["subject"]["normalized_bbox"];
                b[3].as_f64().unwrap() - b[1].as_f64().unwrap()
            })
            .collect()
    };
    let median = |mut xs: Vec<f64>| -> f64 {
        xs.sort_by(f64::total_cmp);
        let n = xs.len();
        if n % 2 == 1 {
            xs[n / 2]
        } else {
            (xs[n / 2 - 1] + xs[n / 2]) / 2.0
        }
    };

    for (label, items) in [
        (
            "奇数個",
            r#"[{"input":"a.png","output":"out/a.png"},
                {"input":"b.png","output":"out/b.png"},
                {"input":"c.png","output":"out/c.png"}]"#,
        ),
        (
            "偶数個",
            r#"[{"input":"a.png","output":"even/a.png"},
                {"input":"b.png","output":"even/b.png"},
                {"input":"c.png","output":"even/c.png"},
                {"input":"d.png","output":"even/d.png"}]"#,
        ),
    ] {
        let spec = write_spec(
            dir.path(),
            &format!(
                r#"{{"set":{{"align":"height"}},
                     "defaults":{{"canvas":"500x500","format":"png"}},
                     "items":{items}}}"#
            ),
        );
        let out = run_batch(&spec, &[]);
        assert_eq!(out.status.code(), Some(0), "{label}");
        let v = json_stdout(&out);
        let want = median(heights(&v));
        let got = v["set"]["fill_ratio"].as_f64().unwrap();
        assert!(
            (got - want).abs() < 1e-4,
            "{label}: T {got} が中央値 {want} と違う: {v}"
        );
        assert_eq!(v["set"]["source"], "median", "{label}");
        assert_eq!(v["set"]["align"], "height", "{label}");
        assert_eq!(
            v["set"]["measured"].as_u64().unwrap() as usize,
            v["results"].as_array().unwrap().len(),
            "{label}: 測れた件数が合わない"
        );
    }
}

/// 受け入れ基準 (e) — 極端に横長の 1 点は `f_i > 1.0` になり、1.0 で止めて
/// `SET_SCALE_CLAMPED` を出す。**他の点は 1 バイトも影響を受けない。**
///
/// **これは「1 点だけ外れた異常」ではなく物理である。** 正方キャンバスで
/// 高さを `T*CH` にすると、横幅は `T*CH*(cw/ch)` を要求する。縦横比が
/// `1/T` を超える横長では、それがキャンバスの幅を越える。黙って
/// 「高さが揃った」ことにせず、止めたことと目標との差を報せる。
#[test]
fn an_extremely_wide_item_is_clamped_without_touching_the_others() {
    let dir = fixture_dir();
    write_png(dir.path(), "a.png", &distance_scene(400, (200, 200)));
    write_png(dir.path(), "b.png", &distance_scene(400, (280, 280)));
    // 縦横比 1.12/0.68 ≈ 1.65。T=0.85 では f_i ≈ 1.40 になる
    write_png(dir.path(), "wide.png", &distance_scene(400, (400, 160)));

    // **T は書いて固定する。** 中央値のままだと「横長を外した spec」で
    // T が動いてしまい、残りの点のバイト一致を比べる意味が無くなる
    let with_wide = write_spec(
        dir.path(),
        r#"{"set":{"align":"height","fill_ratio":0.85},
             "defaults":{"canvas":"500x500","format":"png"},
             "items":[{"input":"a.png","output":"all/a.png"},
                      {"input":"wide.png","output":"all/wide.png"},
                      {"input":"b.png","output":"all/b.png"}]}"#,
    );
    let out = run_batch(&with_wide, &[]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);

    let clamped = &v["results"][1]["result"]["warnings"];
    let warning = clamped
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "SET_SCALE_CLAMPED")
        .unwrap_or_else(|| panic!("横長で止まっていない: {clamped}"));
    assert_eq!(warning["data"]["used_fill_ratio"], 1.0);
    assert!(
        warning["data"]["requested_fill_ratio"].as_f64().unwrap() > 1.0,
        "{warning}"
    );
    assert!(
        warning["data"]["height_shortfall"].as_i64().unwrap() > 0,
        "目標との差が出ていない: {warning}"
    );
    assert_eq!(v["set"]["clamped"], 1, "{v}");

    // 他の 2 点には 1 件も出ない
    for i in [0, 2] {
        assert!(
            !has_warning(&v["results"][i]["result"], "SET_SCALE_CLAMPED"),
            "{i} 件目に波及した: {v}"
        );
    }

    // 横長を外した実行と、残りの点の出力がバイト一致する
    let without = dir.path().join("without.json");
    std::fs::write(
        &without,
        r#"{"set":{"align":"height","fill_ratio":0.85},
             "defaults":{"canvas":"500x500","format":"png"},
             "items":[{"input":"a.png","output":"rest/a.png"},
                      {"input":"b.png","output":"rest/b.png"}]}"#,
    )
    .unwrap();
    assert_eq!(run_batch(&without, &[]).status.code(), Some(0));
    for name in ["a.png", "b.png"] {
        assert_eq!(
            std::fs::read(dir.path().join("all").join(name)).unwrap(),
            std::fs::read(dir.path().join("rest").join(name)).unwrap(),
            "{name} が横長の有無で変わった"
        );
    }
}

/// 受け入れ基準 (f) — 1 点も測れなければ `set` は効かず `SET_NOT_MEASURED` を
/// 実行全体の警告として出す。
///
/// 各項目は自分で解決した `fill_ratio` をそのまま使う。**本当のエラーは
/// pass 2 が報告する**——pass 1 は測れなかったことしか知らないので、
/// 読めない理由をここで名乗ると同じ失敗が 2 通りの綴りで返る。
#[test]
fn a_set_that_measures_nothing_says_so_and_stands_aside() {
    let dir = fixture_dir();
    let spec = write_spec(
        dir.path(),
        r#"{"set":{"align":"height"},
             "defaults":{"canvas":"500x500","format":"png"},
             "items":[{"input":"missing.png","output":"out/a.png"}]}"#,
    );
    let out = run_batch(&spec, &[]);
    assert_eq!(out.status.code(), Some(4), "pass 2 の失敗で 4 になるはず");
    let v = json_stdout(&out);
    assert!(
        has_warning(&v, "SET_NOT_MEASURED"),
        "実行全体の警告に出ていない: {v}"
    );
    assert!(
        v.get("set").is_none(),
        "効いていないのにブロックがある: {v}"
    );
    assert_eq!(v["results"][0]["status"], "error");
}

/// 受け入れ基準 (g) — 同じ spec を 3 回走らせて、T も全項目の出力バイト列も
/// 同じである。
#[test]
fn the_same_set_spec_is_deterministic() {
    let dir = fixture_dir();
    for (name, product) in [
        ("a.png", (140, 200)),
        ("b.png", (220, 220)),
        ("c.png", (300, 180)),
    ] {
        write_png(dir.path(), name, &distance_scene(400, product));
    }
    let mut seen: Option<(f64, Vec<Vec<u8>>)> = None;
    for round in 0..3 {
        let spec = write_spec(
            dir.path(),
            &format!(
                r#"{{"set":{{"align":"height"}},
                     "defaults":{{"canvas":"500x500","format":"png"}},
                     "items":[{{"input":"a.png","output":"r{round}/a.png"}},
                              {{"input":"b.png","output":"r{round}/b.png"}},
                              {{"input":"c.png","output":"r{round}/c.png"}}]}}"#
            ),
        );
        assert_eq!(run_batch(&spec, &[]).status.code(), Some(0));
        let v = json_stdout(&run_batch(&spec, &["--force"]));
        let target = v["set"]["fill_ratio"].as_f64().unwrap();
        let bytes: Vec<Vec<u8>> = ["a.png", "b.png", "c.png"]
            .iter()
            .map(|n| std::fs::read(dir.path().join(format!("r{round}")).join(n)).unwrap())
            .collect();
        match &seen {
            None => seen = Some((target, bytes)),
            Some((first, first_bytes)) => {
                assert_eq!(*first, target, "{round} 回目で T が動いた");
                assert_eq!(*first_bytes, bytes, "{round} 回目で出力が動いた");
            }
        }
    }
}

/// 受け入れ基準 (i) — `--jobs` を変えても T と全項目の出力は 1 ビットも
/// 動かない。
///
/// pass 1 は並べて回してよいが、**集計は順序に依らない**（並べ替えてから
/// 中央を採る）。ここが崩れると、同じ spec が機械の負荷で違う仕上がりを出す。
#[test]
fn the_number_of_jobs_does_not_move_the_set_target() {
    let dir = fixture_dir();
    for (name, product) in [
        ("a.png", (120, 180)),
        ("b.png", (200, 200)),
        ("c.png", (260, 200)),
        ("d.png", (320, 240)),
    ] {
        write_png(dir.path(), name, &distance_scene(400, product));
    }
    let mut seen: Option<(f64, Vec<Vec<u8>>)> = None;
    for jobs in ["1", "4"] {
        let spec = write_spec(
            dir.path(),
            &format!(
                r#"{{"set":{{"align":"height"}},
                     "defaults":{{"canvas":"500x500","format":"png"}},
                     "items":[{{"input":"a.png","output":"j{jobs}/a.png"}},
                              {{"input":"b.png","output":"j{jobs}/b.png"}},
                              {{"input":"c.png","output":"j{jobs}/c.png"}},
                              {{"input":"d.png","output":"j{jobs}/d.png"}}]}}"#
            ),
        );
        let out = run_batch(&spec, &["--jobs", jobs]);
        assert_eq!(out.status.code(), Some(0));
        let v = json_stdout(&out);
        let target = v["set"]["fill_ratio"].as_f64().unwrap();
        let bytes: Vec<Vec<u8>> = ["a.png", "b.png", "c.png", "d.png"]
            .iter()
            .map(|n| std::fs::read(dir.path().join(format!("j{jobs}")).join(n)).unwrap())
            .collect();
        match &seen {
            None => seen = Some((target, bytes)),
            Some((first, first_bytes)) => {
                assert_eq!(*first, target, "--jobs {jobs} で T が動いた");
                assert_eq!(*first_bytes, bytes, "--jobs {jobs} で出力が動いた");
            }
        }
    }
}

/// 受け入れ基準 (h) — `set` と噛み合わない spec は断る。
///
/// **「指定したのに効かない」を作らない**のが要点である。`fill_ratio` を
/// 書いた人はその値を望んでいるので、`set` が上から別の値を配るなら
/// spec を読んだ時点で断る。`canvas` の無い項目も同じで、`set` は
/// キャンバス上の占有率の話なので canvas 無しでは意味を持たない。
#[test]
fn a_set_that_cannot_take_effect_is_refused() {
    let dir = fixture_dir();
    write_png(dir.path(), "p.png", &distance_scene(400, (200, 200)));

    let refuse = |json: &str| -> (Option<i32>, Value) {
        let spec = write_spec(dir.path(), json);
        let out = run_batch(&spec, &[]);
        (out.status.code(), json_stdout(&out))
    };

    // defaults に fill_ratio がある
    let (code, v) = refuse(
        r#"{"set":{"align":"height"},
             "defaults":{"canvas":"500x500","fill_ratio":0.8},
             "items":[{"input":"p.png","output":"out/a.png"}]}"#,
    );
    assert_eq!(code, Some(2), "{v}");
    assert_eq!(v["error"]["code"], "INVALID_SET", "{v}");

    // 項目に fill_ratio がある
    let (code, v) = refuse(
        r#"{"set":{"align":"height"},
             "defaults":{"canvas":"500x500"},
             "items":[{"input":"p.png","output":"out/a.png","fill_ratio":0.8}]}"#,
    );
    assert_eq!(code, Some(2), "{v}");
    assert_eq!(v["error"]["code"], "INVALID_SET", "{v}");

    // align の綴り違い
    let (code, v) = refuse(
        r#"{"set":{"align":"heigth"},
             "defaults":{"canvas":"500x500"},
             "items":[{"input":"p.png","output":"out/a.png"}]}"#,
    );
    assert_eq!(code, Some(2), "{v}");
    assert_eq!(v["error"]["code"], "INVALID_SET", "{v}");

    // set の中の未知のキーは既存の綴り検査が断る
    let (code, v) = refuse(
        r#"{"set":{"align":"height","fill_ration":0.8},
             "defaults":{"canvas":"500x500"},
             "items":[{"input":"p.png","output":"out/a.png"}]}"#,
    );
    // 綴り違いは仕様ファイルの異常なので exit 3（`SPEC_UNKNOWN_FIELD` は
    // `ErrorKind::Input`）。`set` の中でも他の階層と同じ 1 本を通る
    assert_eq!(code, Some(3), "{v}");
    assert_eq!(v["error"]["code"], "SPEC_UNKNOWN_FIELD", "{v}");
    assert!(
        v["error"]["hint"].as_str().unwrap().contains("fill_ratio"),
        "{v}"
    );

    // canvas がどこからも取れない項目。**その項目だけが落ちる**（batch は
    // 1 件の失敗で全体を止めない規約なので、実行全体は 4 で返る）
    let (code, v) = refuse(
        r#"{"set":{"align":"height"},
             "items":[{"input":"p.png","output":"out/a.png"}]}"#,
    );
    assert_eq!(code, Some(4), "{v}");
    assert_eq!(v["results"][0]["error"]["code"], "INVALID_SET", "{v}");
}

/// profile の `fill_ratio` は `set` が上書きし、`PROFILE_OVERRIDDEN` で報せる。
///
/// 優先順位は **明示指定 > set > profile > 既定**。上書きを黙ると、
/// 「規格の占有率で書いたはず」のセットが別の値で揃ったまま納品される。
#[test]
fn a_set_overrides_the_profile_fill_ratio_and_says_so() {
    let dir = fixture_dir();
    write_png(dir.path(), "p.png", &distance_scene(400, (200, 200)));
    let spec = write_spec(
        dir.path(),
        r#"{"set":{"align":"bbox","fill_ratio":0.6},
             "defaults":{"profile":"amazon"},
             "items":[{"input":"p.png","output":"out/a.jpg"}]}"#,
    );
    let out = run_batch(&spec, &[]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    let warnings = &v["results"][0]["result"]["warnings"];
    let w = warnings
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "PROFILE_OVERRIDDEN" && w["data"]["key"] == "fill_ratio")
        .unwrap_or_else(|| panic!("上書きを報せていない: {warnings}"));
    assert_eq!(w["data"]["by"], "set", "{w}");
    assert_eq!(w["data"]["used"], 0.6, "{w}");
    // **効いた占有率は canvas ブロックが言う。** `align: "bbox"` なので T そのもの
    assert_eq!(
        v["results"][0]["result"]["canvas"]["fill_ratio"], 0.6,
        "{v}"
    );
}

/// **`set` がある実行でも、profile が選ぶ段は拡大しない**（Phase 26）。
///
/// 段の選択は `canvas × fill_ratio ≤ 商品の長辺` を解くが、**`set` がある実行の
/// `--fill-ratio` は CLI の既定 0.85 のままである**——実際に `canvas::plan` へ
/// 行くのは `set.fill_ratio(content, canvas)` のほうで、`align: "height"` と
/// 横長の商品ではそれが 0.85 を超える。超えた分だけ段が拡大側へ外れる
/// （上限は 1/0.85 = 1.18 倍）。
///
/// そこで `set` があるときは段の選択に 1.0 を渡している。**最も安全側で、
/// 拡大は絶対に増えない。** ここで固定するのはその帰結——「拡大しない段が
/// 梯子にあるなら、`set` があっても拡大しない」——であって、1.0 という実装の
/// 綴りそのものではない。
#[test]
fn a_set_does_not_push_the_chosen_rung_into_upscaling() {
    let dir = fixture_dir();
    // 横長の商品。`product_image` は幅 0.56・高さ 0.68 で描くので、
    // 2320x1180 なら外接矩形はおよそ 1299x802 になる。**縦横比 1.6 が要る**
    // ——`align: "height"` の実効占有率は `T × max(1, cw/ch)` なので、
    // 横長でなければ 0.85 を超えない
    write_png(
        dir.path(),
        "wide.png",
        &product_image(&ProductSpec {
            width: 2320,
            height: 1180,
            noise: false,
            ..Default::default()
        }),
    );
    let spec = write_spec(
        dir.path(),
        r#"{"set":{"align":"height","fill_ratio":0.6},
             "defaults":{"profile":"amazon"},
             "items":[{"input":"wide.png","output":"out/a.jpg"}]}"#,
    );
    let out = run_batch(&spec, &[]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    let result = &v["results"][0]["result"];
    let canvas = &result["canvas"];

    // 実効占有率は 0.85 を超えている。**超えていなければこのテストは
    // 何も検査していない**ので、前提のほうを先に固定する
    let effective = canvas["fill_ratio"].as_f64().unwrap();
    assert!(
        effective > 0.85,
        "前提が崩れている（実効占有率が 0.85 を超えていない）: {canvas}"
    );

    let scale = canvas["scale"].as_f64().unwrap();
    assert!(scale <= 1.0, "set のある実行で段が拡大側へ外れた: {canvas}");
    assert!(
        !has_warning(result, "CANVAS_UPSCALED"),
        "拡大しない段が梯子にあるのに拡大した: {result}"
    );
    // 商品の長辺 1299px では、1.0 を通すと 1000 が最大の段になる
    // （1500 は 1500 > 1299 で外れる）。0.85 を通していた頃は 1500 を選び、
    // 倍率 1.125 で拡大していた
    assert_eq!(canvas["width"], 1000, "{canvas}");
    assert_eq!(canvas["height"], 1000, "{canvas}");
}
