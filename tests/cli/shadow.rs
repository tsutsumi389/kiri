//! 落ち影の合成（Phase 15）

use super::*;

/// 影の合成を頼まない実行では、結果に `shadow` ブロックが現れない。
///
/// `null` も出さない（`constraints` と同じ規約）。走らなかった処理の
/// 痕跡が残ると、エージェントは「合成したが影が出なかった」と読む。
#[test]
fn a_run_without_a_shadow_reports_no_shadow_block() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 160,
        height: 160,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let v = cutout_on_canvas(dir.path(), &input, "out.png", &[]);
    assert!(
        v.get("shadow").is_none(),
        "影を頼んでいないのに shadow が出た"
    );
    assert_eq!(
        v["settings"]["shadow"], "off",
        "settings.shadow は常に出すべき"
    );
}

/// `--shadow off` は、`--shadow` を渡さない実行と 1 バイトも変わらない。
#[test]
fn an_explicit_shadow_off_writes_the_same_bytes_as_no_shadow_at_all() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    cutout_on_canvas(dir.path(), &input, "plain.png", &["--canvas", "400"]);
    cutout_on_canvas(
        dir.path(),
        &input,
        "off.png",
        &["--canvas", "400", "--shadow", "off"],
    );
    assert_eq!(
        std::fs::read(dir.path().join("plain.png")).unwrap(),
        std::fs::read(dir.path().join("off.png")).unwrap(),
        "--shadow off が成果物を変えている"
    );
}

/// 効いた値は px@1000 から実寸へ掛け戻したものが出る。
///
/// 指定値をそのまま返すと、長辺が違う素材のあいだで同じ数字が違う見た目を
/// 指すことになる。`settings.smooth_radius_px` と同じ理由で実寸を出す。
#[test]
fn a_synthetic_shadow_reports_the_pixels_that_actually_took_effect() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 400,
        height: 400,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let v = cutout_on_canvas(dir.path(), &input, "out.png", &["--shadow", "synth"]);
    assert_eq!(v["settings"]["shadow"], "synth");

    let shadow = &v["shadow"];
    // 長辺 400px なので、px@1000 の既定値 0,12 と σ 10 は 0.4 倍で効く
    assert_eq!(
        shadow["offset"],
        serde_json::json!([0, 5]),
        "オフセットが実寸に換算されていない: {shadow}"
    );
    // **報告される σ は箱型の幅が実現する値**で、要求値そのものではない。
    // 幅は奇数の整数しか取れないので、4.0 を頼むと 3.83 になる
    assert_eq!(
        shadow["blur"].as_f64().unwrap(),
        round4(kiri::transform::shadow::effective_sigma(4.0)),
        "σ が実寸に換算されていないか、要求値をそのまま返している: {shadow}"
    );
    assert!(
        (shadow["blur"].as_f64().unwrap() - 4.0).abs() < 0.2,
        "実現した σ が要求から離れすぎている: {shadow}"
    );
    assert_eq!(shadow["opacity"], 0.25);
    assert_eq!(shadow["color"], "#000000");
    assert!(
        shadow["bounds"].as_array().is_some_and(|b| b.len() == 4),
        "影の矩形が出ていない: {shadow}"
    );
    assert!(
        shadow["clipped"].is_boolean(),
        "clipped が真偽で出ていない: {shadow}"
    );
}

/// キャンバスの長辺が px@1000 の基準になる。
#[test]
fn the_canvas_long_side_is_what_px_at_1000_is_measured_against() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let v = cutout_on_canvas(
        dir.path(),
        &input,
        "out.png",
        &["--canvas", "2000", "--shadow", "synth"],
    );
    assert_eq!(
        v["shadow"]["offset"],
        serde_json::json!([0, 24]),
        "元画像 200px ではなくキャンバス 2000px を基準にすべき"
    );
    assert_eq!(
        v["shadow"]["blur"].as_f64().unwrap(),
        round4(kiri::transform::shadow::effective_sigma(20.0))
    );
}

/// ぼかしが小さすぎて箱型が恒等に落ちるときは、σ を名乗らない。
///
/// **要求値をそのまま返すと嘘になる。** 幅が 3 回とも 1 なら画素は 1 つも
/// 動いておらず、縁は 0→255 の段差のままである。schema の「0 ならぼかして
/// いない」という注記もそのときだけ成り立つ。
#[test]
fn a_blur_too_small_to_take_effect_is_reported_as_zero() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    // 長辺 200px なので px@1000 の 2 は実寸 0.4 にしかならない
    let v = cutout_on_canvas(
        dir.path(),
        &input,
        "out.png",
        &["--shadow", "synth", "--shadow-blur", "2"],
    );
    assert_eq!(
        v["shadow"]["blur"], 0.0,
        "ぼかしていないのに σ を名乗った: {}",
        v["shadow"]
    );
}

/// 影を足しても商品の配置は動かず、切り抜きの診断値も動かない。
///
/// `fill_ratio` は商品だけで決める。影のぶん商品を小さくすると、同じ設定を
/// 通した素材群で占有率が影の有無によって変わってしまう。
#[test]
fn a_shadow_moves_neither_the_product_nor_the_mask_statistics() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 300,
        height: 300,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let off = cutout_on_canvas(dir.path(), &input, "off.png", &["--canvas", "1000"]);
    let on = cutout_on_canvas(
        dir.path(),
        &input,
        "on.png",
        &["--canvas", "1000", "--shadow", "synth"],
    );

    assert_eq!(off["canvas"], on["canvas"], "影で配置が変わっている");
    assert_eq!(
        off["mask"], on["mask"],
        "影が切り抜きの診断値を動かしている（影は測る前に足してはいけない）"
    );
    assert_eq!(off["outputs"][0]["width"], on["outputs"][0]["width"]);
    assert_eq!(off["outputs"][0]["height"], on["outputs"][0]["height"]);
}

/// 下地を塗るときの順序は「下地 → 影 → 商品」になる。
#[test]
fn a_flattened_canvas_shows_the_shadow_under_the_product_but_not_in_the_far_corner() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 300,
        height: 300,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let v = cutout_on_canvas(
        dir.path(),
        &input,
        "out.png",
        &[
            "--canvas",
            "1000",
            "--fill-ratio",
            "0.6",
            "--flatten",
            "--background",
            "#FFFFFF",
            "--shadow",
            "synth",
            "--shadow-offset",
            "0,40",
            "--shadow-blur",
            "8",
            "--shadow-opacity",
            "0.5",
        ],
    );
    let out = image::open(dir.path().join("out.png")).unwrap().to_rgba8();

    let offset = v["canvas"]["offset"].as_array().unwrap();
    let content = v["canvas"]["content"].as_array().unwrap();
    let cx = (offset[0].as_u64().unwrap() + content[0].as_u64().unwrap() / 2) as u32;
    let below = (offset[1].as_u64().unwrap() + content[1].as_u64().unwrap() + 10) as u32;

    let under = out.get_pixel(cx, below).0;
    assert_eq!(under[3], 255, "--flatten なのに透過が残っている");
    assert!(
        under[0] < 250,
        "商品の下の余白が白のまま（影が落ちていない）: {under:?}"
    );
    assert_eq!(
        out.get_pixel(3, 3).0,
        [255, 255, 255, 255],
        "商品から遠い角が純白でない"
    );
}

/// 透過を保てる形式では、影は半透明のアルファとして残る。
#[test]
fn a_shadow_stays_translucent_when_the_format_keeps_alpha() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 300,
        height: 300,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let v = cutout_on_canvas(
        dir.path(),
        &input,
        "out.png",
        &[
            "--canvas",
            "1000",
            "--fill-ratio",
            "0.6",
            "--shadow",
            "synth",
            "--shadow-offset",
            "0,40",
            "--shadow-blur",
            "8",
        ],
    );
    let out = image::open(dir.path().join("out.png")).unwrap().to_rgba8();

    let offset = v["canvas"]["offset"].as_array().unwrap();
    let content = v["canvas"]["content"].as_array().unwrap();
    let cx = (offset[0].as_u64().unwrap() + content[0].as_u64().unwrap() / 2) as u32;
    let below = (offset[1].as_u64().unwrap() + content[1].as_u64().unwrap() + 10) as u32;

    let a = out.get_pixel(cx, below).0[3];
    assert!(
        a > 0 && a < 255,
        "影が半透明のアルファとして残っていない: alpha={a}"
    );
    assert_eq!(out.get_pixel(3, 3).0[3], 0, "遠い角の余白が透明でない");
}

/// 影がキャンバスからはみ出しても寸法は変わらず、切れたことが報告される。
#[test]
fn a_shadow_running_off_the_canvas_is_clipped_and_says_so() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let v = cutout_on_canvas(
        dir.path(),
        &input,
        "out.png",
        &[
            "--canvas",
            "500",
            "--shadow",
            "synth",
            "--shadow-offset",
            "0,900",
        ],
    );
    assert_eq!(v["outputs"][0]["height"], 500, "寸法が変わっている");
    assert_eq!(v["shadow"]["clipped"], true);
    assert_eq!(v["canvas"]["content"], {
        let plain = cutout_on_canvas(dir.path(), &input, "plain.png", &["--canvas", "500"]);
        plain["canvas"]["content"].clone()
    });
}

/// 負のオフセットで影を上・左へ出せる。
#[test]
fn a_negative_offset_throws_the_shadow_the_other_way() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 500,
        height: 500,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let v = cutout_on_canvas(
        dir.path(),
        &input,
        "out.png",
        &["--shadow", "synth", "--shadow-offset", "-20,-30"],
    );
    assert_eq!(v["shadow"]["offset"], serde_json::json!([-10, -15]));
}

/// 範囲外の指定は code を伴わない exit 2 で断る（clap の関門）。
#[test]
fn shadow_settings_outside_their_range_are_refused() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");

    for bad in [
        vec!["--shadow-opacity", "1.5"],
        vec!["--shadow-opacity", "-0.2"],
        vec!["--shadow-blur", "-1"],
        // **上限が無いと箱型の幅が u32 を溢れる。** release では panic せず、
        // ぼかしていないのに σ を報告する嘘の結果になっていた
        vec!["--shadow-blur", "1001"],
        vec!["--shadow-blur", "8e9"],
        vec!["--shadow-blur", "1e30"],
        vec!["--shadow-color", "chartreuse"],
        vec!["--shadow-offset", "1,2,3"],
        vec!["--shadow", "drop"],
    ] {
        let mut args = vec![
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--json",
            "--force",
        ];
        args.extend_from_slice(&bad);
        let out = kiri().args(&args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "{bad:?} が exit 2 で断られていない"
        );
    }
}

/// 上限ちょうどは通る。
///
/// 上限を置いた側の検査で、`1000` まで断ってしまうと「σ を上げる」という
/// 正当な指定が使えない幅で切られる。
#[test]
fn a_blur_at_exactly_the_limit_is_accepted() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let limit = kiri::cli::SHADOW_BLUR_MAX.to_string();
    let v = cutout_on_canvas(
        dir.path(),
        &input,
        "out.png",
        &["--shadow", "synth", "--shadow-blur", &limit],
    );
    // σ が画像より広いので影は丸めで消える。**落ちないこと**がここの主題
    assert_eq!(v["settings"]["shadow"], "synth");
    assert!(v["shadow"]["clipped"].is_boolean());
}

/// 上限は spec 経由でも効く。**spec は clap を通らない。**
#[test]
fn an_out_of_range_shadow_blur_is_refused_in_a_spec_too() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    let spec = dir.path().join("spec.json");
    std::fs::write(
        &spec,
        r#"{"items":[{"input":"a.png","output":"out.png","shadow":"synth","shadow_blur":8e9}]}"#,
    )
    .unwrap();

    let out = kiri()
        .args(["batch", spec.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let json = json_stdout(&out);
    assert_eq!(json["results"][0]["error"]["code"], "INVALID_SETTING");
}

/// `--shadow-opacity 0` は、ずらし量が大きくても切れたとは言わない。
///
/// `bounds` が null になる 2 つの理由——影を置かなかった／全部はみ出した——を
/// `clipped` が分ける、という契約そのものの検査である。
#[test]
fn a_zero_opacity_is_never_reported_as_clipped() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let empty = cutout_on_canvas(
        dir.path(),
        &input,
        "empty.png",
        &[
            "--canvas",
            "500",
            "--shadow",
            "synth",
            "--shadow-offset",
            "0,2000",
            "--shadow-opacity",
            "0",
        ],
    );
    assert!(empty["shadow"]["bounds"].is_null());
    assert_eq!(
        empty["shadow"]["clipped"], false,
        "影を置いていないのに切れたと報告した: {}",
        empty["shadow"]
    );

    // 同じずらし量でも、影を置いたなら切れたと言う
    let pushed = cutout_on_canvas(
        dir.path(),
        &input,
        "pushed.png",
        &[
            "--canvas",
            "500",
            "--shadow",
            "synth",
            "--shadow-offset",
            "0,2000",
        ],
    );
    assert!(pushed["shadow"]["bounds"].is_null());
    assert_eq!(pushed["shadow"]["clipped"], true);
}

/// 既定値で影がキャンバスに収まっていれば `clipped` は偽。
///
/// **箱型の台（約 3σ）が縁を跨いだかどうかで決めていた頃は、既定値でも
/// 真になっていた。** 偽陽性が既定で出る旗は、読む側が無視するようになる。
#[test]
fn a_default_shadow_that_fits_the_canvas_is_not_reported_as_clipped() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 300,
        height: 300,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let v = cutout_on_canvas(
        dir.path(),
        &input,
        "out.png",
        &[
            "--canvas",
            "1000",
            "--fill-ratio",
            "0.7",
            "--shadow",
            "synth",
        ],
    );
    let shadow = &v["shadow"];
    assert_eq!(
        shadow["clipped"], false,
        "余白に収まっている影が切れたと報告された: {shadow}"
    );
    let bounds = shadow["bounds"].as_array().expect("影があるはず");
    assert!(
        bounds[0].as_u64().unwrap() > 0 && bounds[3].as_u64().unwrap() < 999,
        "矩形が縁に接していないのに clipped の判定が縁を見ている: {shadow}"
    );
}
