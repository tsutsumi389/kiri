//! cutout

use super::*;

#[test]
fn cutout_makes_the_background_transparent() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_jpeg(dir.path(), "in.jpg", &img);
    let output = dir.path().join("cut.png");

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
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let v = json_stdout(&out);
    let ratio = v["mask"]["foreground_ratio"].as_f64().unwrap();
    assert!((0.05..0.6).contains(&ratio), "前景比率が不自然: {ratio}");
    assert_eq!(v["mask"]["touches_edge"], false);
    assert!(v["mask"]["bbox"].is_array());

    // 出力を読み直して透過が生まれていることを確認
    let check = kiri()
        .args(["info", output.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert_eq!(json_stdout(&check)["has_alpha"], true);
}

#[test]
fn cutout_reports_the_background_it_used() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 150,
        height: 150,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("cut.png");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--tolerance",
            "9",
            "--json",
        ])
        .output()
        .unwrap();

    let v = json_stdout(&out);
    assert_eq!(v["settings"]["tolerance"], 9.0);
    let rgb: Vec<u64> = v["background"]["rgb"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_u64().unwrap())
        .collect();
    for c in rgb {
        assert!((240..=255).contains(&c), "背景色が白付近でない: {c}");
    }
}

/// 設計の核心。淡い商品が背景ごと消えないこと。
///
/// かつては勾配の堤防だけがこれを支えており、`--edge-threshold 0` にすると
/// 商品が消えることをこのテストで固定していた。段差の検査（第2段のフィル）が
/// 入ってからは、堤防を切っても輪郭で止まる。輪郭のコントラストは ΔE 4.9 あり、
/// 1px あたりの色差 2.2 という基準を超えているためである。
/// 「堤防が無いと壊れる」という期待は、堤防以外に守りが無かった時代の仕様なので
/// もう固定しない。代わりに「どちらの設定でも商品が残る」ことを固定する。
#[test]
fn a_light_product_on_a_light_background_survives() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "light.png", &light_product_image(200, 200));

    let ratio = |extra: &[&str]| -> f64 {
        let output = dir.path().join(format!("out{}.png", extra.join("")));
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
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)["mask"]["foreground_ratio"]
            .as_f64()
            .unwrap()
    };

    // 商品は画像の 1/4 〜 3/4 を占めるので、前景比率は 0.25 前後になるはず
    let with_dam = ratio(&[]);
    assert!(
        (0.20..0.32).contains(&with_dam),
        "淡い商品が背景ごと消えている: {with_dam}"
    );

    let without_dam = ratio(&["--edge-threshold", "0"]);
    assert!(
        (0.20..0.32).contains(&without_dam),
        "堤防を切ると段差の検査だけになるが、それでも商品は残るべき: {without_dam}"
    );

    // 段差の検査まで切ると、淡い商品は色だけで判定されて消える。
    // 「連結性と色だけでは解けない」という前提そのものの確認
    let bare = ratio(&["--edge-threshold", "0", "--step-tolerance", "0"]);
    assert!(
        bare < with_dam / 2.0,
        "守りを全部外しても商品が残る＝この画像は難しくない: {bare} vs {with_dam}"
    );
}

/// 堤防が実際に効いていることを CLI から固定する。
///
/// 上のテストは「堤防を切っても結果が変わらない」ことを固定しているので、
/// `edge_ridges` が全ゼロを返すようになっても気づけない。堤防だけが
/// 結論を変える場面を 1 つ押さえておく。
///
/// 幅 1px のスリットがそれにあたる。色も連結性も「外周から届く背景」と
/// 言うが、堤防は 1px の通路の入口で止める。`--seal` は同じ隙間を別の
/// 理由（細すぎる通路）で塞ぐので、堤防だけを見る周では切ってある。
///
/// **既定の経路でも同じ問いを立てる。** 利用者が受け取るのは既定の経路の
/// 出力であり、そこでスリットが透明になるなら「幅 2N px 以下の隙間を前景へ
/// 戻す」という `--seal` の約束は破れている。
#[test]
fn the_edge_dam_alone_stops_a_one_pixel_slit() {
    let dir = fixture_dir();
    // 32x32 の白地に濃色のブロック。上辺から幅 1px のスリットを彫る
    let mut img = image::RgbaImage::from_pixel(32, 32, image::Rgba([250, 250, 250, 255]));
    for y in 8..24 {
        for x in 8..24 {
            img.put_pixel(x, y, image::Rgba([40, 40, 40, 255]));
        }
    }
    for y in 8..20 {
        img.put_pixel(16, y, image::Rgba([250, 250, 250, 255]));
    }
    let input = write_png(dir.path(), "slit.png", &img);

    let slit_is_background = |extra: &[&str]| -> bool {
        let output = dir.path().join(format!("out{}.png", extra.join("")));
        let mask = dir.path().join(format!("mask{}.png", extra.join("")));
        let mut args = vec![
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--debug-mask",
            mask.to_str().unwrap(),
            "--json",
        ];
        args.extend_from_slice(extra);
        let out = kiri().args(&args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let written = image::open(&mask).unwrap().to_luma8();
        written.get_pixel(16, 14)[0] < 128
    };

    assert!(
        slit_is_background(&["--edge-threshold", "0", "--seal", "0"]),
        "守りを外しても 1px のスリットが背景として抜けない＝前提が崩れている"
    );
    // **既定の経路で問う。** 利用者が受け取るのはこれである。
    //
    // 既定では帯の中のアルファを色から解き直すので、背景色そのもので彫られた
    // スリットには (b) が「背景」と答える。それを連結性で前景へ戻すのが
    // `close_new_gaps` で、戻した画素は帯から外すため二値のまま不透明で残る
    // （`refine::close_new_gaps`）。ここが崩れると、`--seal` の「幅 2N px 以下の
    // 隙間を前景へ戻す」（`docs/commands/05-cutout.md` のオプションの表）が
    // 境界処理の中で黙って取り消される
    assert!(
        !slit_is_background(&[]),
        "既定の経路で 1px のスリットが透明になっている（--seal の約束が破れている）"
    );
    // **`--seal 0` は「塞がない」である。** 上が通ったのが seal のおかげだと
    // 言うには、切ったときに通らないことまで見なければならない
    assert!(
        slit_is_background(&["--seal", "0"]),
        "--seal 0 なのにスリットが塞がっている"
    );
    // **堤防だけを見る。** 堤防が守るのはフィルであって境界のアルファでは
    // ないので、色で決め直す 3 段と `--seal` を切ったうえで問う。ここが
    // 二値マスクの上での堤防の働きそのものである
    assert!(
        !slit_is_background(&[
            "--seal",
            "0",
            "--no-reclassify",
            "--smooth-contour",
            "0",
            "--matting",
            "projection",
        ]),
        "堤防が効いていない: 1px のスリットが素通りしている"
    );
}

/// 織り目のある背景では堤防を自動で引き上げ、その旨を結果に書くこと。
///
/// 布・段ボールのような素材は、背景そのものが 1px あたり十数の変化を持つ。
/// 既定の堤防（8）はそれに反応して**背景の中で**壁になり、フィルが商品まで
/// 届かない。`--edge-threshold 0` を知っていれば救えるが、知識を前提にした
/// 道具は AI エージェントには使えない。
///
/// 黙って値を変えるのはもっと悪い。効いた値は `settings` に、変えた理由は
/// `warnings` に出す。
#[test]
fn a_woven_background_raises_the_dam_and_the_report_says_so() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "woven.png", &woven_background_image(240, 240));

    let run = |name: &str, extra: &[&str]| -> Value {
        let output = dir.path().join(format!("{name}.png"));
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
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)
    };
    let adjusted = |v: &Value| -> bool { has_warning(v, "EDGE_THRESHOLD_RAISED") };

    let auto = run("auto", &[]);
    // 商品は画像の 1/4 〜 3/4 を占めるので、前景比率は 0.25 前後になるはず
    let ratio = auto["mask"]["foreground_ratio"].as_f64().unwrap();
    assert!(
        (0.20..0.32).contains(&ratio),
        "織り目が堤防を発火させて背景が残っている: {ratio}"
    );
    let raised = auto["settings"]["edge_threshold"].as_f64().unwrap();
    assert!(raised > 8.0, "堤防が引き上げられていない: {raised}");
    assert!(
        adjusted(&auto),
        "黙って設定を変えている: {}",
        auto["warnings"]
    );
    // 判断の根拠も返す。エージェントが自分で確かめられなければ意味がない
    let p90 = auto["background"]["texture"]["p90"].as_f64().unwrap();
    assert!(p90 > 8.0, "外周の勾配が報告されていない: {p90}");

    // 明示指定には従う。従わないと「指定したのに効かない」になる
    let pinned = run("pinned", &["--edge-threshold", "8"]);
    assert_eq!(pinned["settings"]["edge_threshold"], 8.0);
    assert!(!adjusted(&pinned), "明示指定に割り込んでいる");
    let pinned_ratio = pinned["mask"]["foreground_ratio"].as_f64().unwrap();
    assert!(
        pinned_ratio > ratio + 0.1,
        "対照が成立していない（堤防を明示しても背景が消える）: {pinned_ratio} vs {ratio}"
    );
}

/// `kiri info` でも同じ値を返すこと。
///
/// 切り抜く前に「この背景は堤防を張れる素材か」を知るための値なので、
/// cutout でしか出ないのでは遅い。
#[test]
fn info_reports_the_texture_of_the_border() {
    let dir = fixture_dir();
    let texture = |name: &str, img: &image::RgbaImage| -> (f64, f64) {
        let input = write_png(dir.path(), name, img);
        let out = kiri()
            .args(["info", input.to_str().unwrap(), "--json"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let t = json_stdout(&out)["background"]["texture"].clone();
        (
            t["p50"].as_f64().expect("p50 が無い"),
            t["p90"].as_f64().expect("p90 が無い"),
        )
    };

    let studio = product_image(&ProductSpec {
        width: 240,
        height: 240,
        ..Default::default()
    });
    let (_, studio_p90) = texture("studio.png", &studio);
    assert!(
        studio_p90 < 5.0,
        "スタジオ背景でテクスチャが立っている: {studio_p90}"
    );

    let (_, woven_p90) = texture("woven_info.png", &woven_background_image(240, 240));
    assert!(
        woven_p90 > 8.0,
        "織り目を検出できていない: {woven_p90}（スタジオ背景は {studio_p90}）"
    );
}

#[test]
fn cutout_restricts_the_result_to_the_given_bbox() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("cut.png");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--bbox",
            "60,60,120,120",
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
    assert_eq!(v["applied_bbox"], serde_json::json!([60, 60, 120, 120]));

    let bbox: Vec<u64> = v["mask"]["bbox"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_u64().unwrap())
        .collect();
    assert!(
        bbox[0] >= 60 && bbox[1] >= 60,
        "bbox の外が残っている: {bbox:?}"
    );
    assert!(
        bbox[2] <= 120 && bbox[3] <= 120,
        "bbox の外が残っている: {bbox:?}"
    );
}

#[test]
fn cutout_accepts_normalized_coordinates() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 400,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("cut.png");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--bbox",
            "0.25,0.25,0.75,0.75",
            "--normalized",
            "--json",
        ])
        .output()
        .unwrap();

    assert!(out.status.success());
    assert_eq!(
        json_stdout(&out)["applied_bbox"],
        serde_json::json!([50, 100, 150, 300])
    );
}

#[test]
fn pixel_coordinates_passed_as_normalized_are_rejected() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("cut.png");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--bbox",
            "20,20,180,180",
            "--normalized",
            "--json",
        ])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json_stdout(&out)["error"]["code"], "INVALID_BBOX");
}
