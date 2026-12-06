//! 空間的な指示（トライマップ / マスク画像 / ポリゴン）

use super::batch::batch_fixture;
use super::*;

/// 指示つきの実験に使う素材。200x200 の中央に角丸の商品が載っている。
///
/// 商品はおおよそ x 44-156 / y 32-168 を占める。指示の座標はこれを基準に置く。
pub(crate) fn constraint_fixture(dir: &Path) -> PathBuf {
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    write_png(dir, "in.png", &img)
}

/// グレー画像を書き出す。トライマップとマスクはこれで作る。
fn write_gray(dir: &Path, name: &str, width: u32, height: u32, value: u8) -> PathBuf {
    let img = image::RgbaImage::from_pixel(width, height, image::Rgba([value, value, value, 255]));
    write_png(dir, name, &img)
}

/// Orientation ただ 1 つを持つ EXIF（TIFF 構造そのもの）。
///
/// JPEG は APP1 に `Exif\0\0` を前置して、WebP は EXIF チャンクにそのまま入れる
pub(crate) fn orientation_tiff(orientation: u16) -> Vec<u8> {
    // TIFF ヘッダ（リトルエンディアン）+ IFD0 に Orientation ただ 1 つ
    let [lo, hi] = orientation.to_le_bytes();
    let mut tiff: Vec<u8> = vec![0x49, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00];
    tiff.extend_from_slice(&[0x01, 0x00]); // エントリ数
    tiff.extend_from_slice(&[0x12, 0x01]); // タグ 0x0112 = Orientation
    tiff.extend_from_slice(&[0x03, 0x00]); // 型 3 = SHORT
    tiff.extend_from_slice(&[0x01, 0x00, 0x00, 0x00]); // 個数 1
    tiff.extend_from_slice(&[lo, hi, 0x00, 0x00]); // 値（4 バイト枠の先頭 2 バイト）
    tiff.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // 次の IFD は無し
    tiff
}

/// EXIF Orientation を持つ JPEG を書く。
///
/// APP1 セグメントを SOI の直後へ差し込むだけ。**画素は回さない**ので、
/// 「向きの申告だけがある画像」になる——`--trimap` / `--fg-mask` が寸法の
/// 検査を素通りしてしまう状況そのものである。
fn write_jpeg_with_orientation(
    dir: &Path,
    name: &str,
    img: &image::RgbaImage,
    orientation: u16,
) -> PathBuf {
    use image::ImageEncoder;

    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .write_image(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();

    let tiff = orientation_tiff(orientation);
    let mut app1: Vec<u8> = vec![0xFF, 0xE1];
    let length = u16::try_from(tiff.len() + 8).unwrap();
    app1.extend_from_slice(&length.to_be_bytes());
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);

    let mut out = Vec::with_capacity(jpeg.len() + app1.len());
    out.extend_from_slice(&jpeg[..2]); // SOI
    out.extend_from_slice(&app1);
    out.extend_from_slice(&jpeg[2..]);

    let path = dir.join(name);
    std::fs::write(&path, out).unwrap();
    path
}

pub(crate) fn paint(img: &mut image::RgbaImage, rect: (u32, u32, u32, u32), value: u8) {
    let (x1, y1, x2, y2) = rect;
    for y in y1..=y2 {
        for x in x1..=x2 {
            img.put_pixel(x, y, image::Rgba([value, value, value, 255]));
        }
    }
}

pub(crate) fn run_cutout(args: &[&str]) -> std::process::Output {
    let mut full = vec!["cutout"];
    full.extend_from_slice(args);
    full.push("--json");
    kiri().args(&full).output().unwrap()
}

/// トライマップで切り抜けること。
///
/// 確定前景は不透明のまま残り、確定背景は透明になる。**その 2 つが同時に
/// 成り立たなければ、指示は届いていない。** 片方だけなら、たまたま色で
/// そうなっただけということがありうる。
#[test]
fn a_trimap_decides_both_sides() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");

    // 中央の 60x60 を確定前景、外周 20px を確定背景、あいだは不明
    let mut trimap = image::RgbaImage::from_pixel(200, 200, image::Rgba([128, 128, 128, 255]));
    paint(&mut trimap, (0, 0, 199, 19), 0);
    paint(&mut trimap, (0, 180, 199, 199), 0);
    paint(&mut trimap, (70, 70, 129, 129), 255);
    let path = write_png(dir.path(), "trimap.png", &trimap);

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--trimap",
        path.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    assert_eq!(v["constraints"]["sources"][0], "trimap");
    assert!(v["constraints"]["fg_ratio"].as_f64().unwrap() > 0.0);
    assert!(v["constraints"]["bg_ratio"].as_f64().unwrap() > 0.0);
    assert!(
        v["constraints"]["unknown_ratio"].as_f64().unwrap() > 0.0,
        "不明の帯が消えている: {v}"
    );

    let cut = image::open(&output).unwrap().to_rgba8();
    assert_eq!(cut.get_pixel(100, 100)[3], 255, "確定前景が透けている");
    assert_eq!(cut.get_pixel(5, 5)[3], 0, "確定背景が残っている");
}

/// 切り抜き済みのアルファを指示として読めること（`--alpha-trimap`）。
///
/// **`--trimap` と同じ約束を、輝度ではなくアルファで確かめる。** 不透明は
/// 確定前景、透明は確定背景、半透明は不明の 3 つが同時に成り立たなければ、
/// 入口は届いていない。
#[test]
fn an_alpha_trimap_decides_both_sides() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");

    // 中央の 60x60 を不透明（確定前景）、外周 20px を透明（確定背景）、
    // あいだは半透明（不明）。**色はすべて同じにする**——輝度で読まれていたら
    // 1 画素も塗られず、`CONSTRAINT_EMPTY` が出て落ちる
    let mut alpha = image::RgbaImage::from_pixel(200, 200, image::Rgba([90, 90, 90, 128]));
    for (rect, a) in [
        ((0u32, 0u32, 199u32, 19u32), 0u8),
        ((0, 180, 199, 199), 0),
        ((70, 70, 129, 129), 255),
    ] {
        for y in rect.1..=rect.3 {
            for x in rect.0..=rect.2 {
                alpha.get_pixel_mut(x, y).0[3] = a;
            }
        }
    }
    let path = write_png(dir.path(), "cutout.png", &alpha);

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--alpha-trimap",
        path.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    assert_eq!(v["constraints"]["sources"][0], "alpha_trimap");
    assert!(v["constraints"]["fg_ratio"].as_f64().unwrap() > 0.0);
    assert!(v["constraints"]["bg_ratio"].as_f64().unwrap() > 0.0);
    assert!(
        v["constraints"]["unknown_ratio"].as_f64().unwrap() > 0.0,
        "不明の帯が消えている: {v}"
    );

    let cut = image::open(&output).unwrap().to_rgba8();
    assert_eq!(cut.get_pixel(100, 100)[3], 255, "確定前景が透けている");
    assert_eq!(cut.get_pixel(5, 5)[3], 0, "確定背景が残っている");
}

/// **全画素が不透明な画像は断る。** アルファを持たない JPEG を
/// `--alpha-trimap` へ渡すと、そのまま読めば画像全体が確定前景になる。
/// 「指示が効かない」ではなく「何も切り抜かれない」が起きるので黙って進めない。
#[test]
fn an_opaque_image_is_refused_as_an_alpha_trimap() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");
    let opaque = image::RgbaImage::from_pixel(200, 200, image::Rgba([10, 200, 10, 255]));
    let path = write_png(dir.path(), "opaque.png", &opaque);

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--alpha-trimap",
        path.to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    let v = json_stdout(&out);
    assert_eq!(v["error"]["code"], "CONSTRAINT_ALL_OPAQUE");
    assert!(
        v["error"]["hint"].as_str().unwrap().contains("--trimap"),
        "輝度で読む入口への案内が無い: {v}"
    );
    assert!(!output.exists(), "断ったのに書き出している");
}

/// **同じファイルを 2 通りに読まない。** 切り抜き済み PNG を `--trimap` へ
/// 渡すと輝度で読まれ、黒い商品が確定背景になって指示が裏返る。入口が
/// 分かれていること自体を、出力の違いとして固定する。
#[test]
fn the_two_trimap_entries_read_the_same_file_differently() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());

    // 中央 60x60 だけが不透明な「暗い商品の切り抜き」。輝度で読めば全面が
    // 確定背景（30 <= 63）、アルファで読めば中央だけが確定前景になる
    let mut cut = image::RgbaImage::from_pixel(200, 200, image::Rgba([30, 30, 30, 0]));
    for y in 70..=129 {
        for x in 70..=129 {
            cut.get_pixel_mut(x, y).0[3] = 255;
        }
    }
    let path = write_png(dir.path(), "dark_cut.png", &cut);

    let by_alpha = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        dir.path().join("a.png").to_str().unwrap(),
        "--alpha-trimap",
        path.to_str().unwrap(),
    ]);
    let by_luma = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        dir.path().join("b.png").to_str().unwrap(),
        "--trimap",
        path.to_str().unwrap(),
    ]);
    assert!(by_alpha.status.success() && by_luma.status.success());
    let a = json_stdout(&by_alpha);
    let b = json_stdout(&by_luma);
    assert_eq!(a["constraints"]["sources"][0], "alpha_trimap");
    assert_eq!(b["constraints"]["sources"][0], "trimap");
    // アルファで読めば中央が確定前景、輝度で読めば確定前景は 1 画素も無い
    assert!(a["constraints"]["fg_ratio"].as_f64().unwrap() > 0.0);
    assert_eq!(b["constraints"]["fg_ratio"].as_f64().unwrap(), 0.0);
    assert!(b["constraints"]["bg_ratio"].as_f64().unwrap() > 0.99);
}

/// **一度切ったものを戻しても、確定した画素は動かない。**
///
/// `--alpha-trimap` の用途は「別の道具（あるいは前回の kiri）が出した切り抜きを、
/// 境界だけ解き直す」である。戻したときに不透明だった画素が透けたり、透明だった
/// 画素が戻ったりすれば、その用途は成り立たない。
#[test]
fn a_cutout_fed_back_as_an_alpha_trimap_keeps_what_it_decided() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let first = dir.path().join("first.png");
    let second = dir.path().join("second.png");

    let out = run_cutout(&[input.to_str().unwrap(), "-o", first.to_str().unwrap()]);
    assert!(out.status.success());

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        second.to_str().unwrap(),
        "--alpha-trimap",
        first.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        json_stdout(&out)["constraints"]["sources"][0],
        "alpha_trimap"
    );

    let a = image::open(&first).unwrap().to_rgba8();
    let b = image::open(&second).unwrap().to_rgba8();
    assert_eq!(a.dimensions(), b.dimensions());
    let (mut kept_fg, mut kept_bg) = (0u32, 0u32);
    for (p, q) in a.pixels().zip(b.pixels()) {
        if p.0[3] >= 250 {
            assert_eq!(q.0[3], 255, "確定前景が透けた");
            kept_fg += 1;
        } else if p.0[3] <= 5 {
            assert_eq!(q.0[3], 0, "確定背景が戻った");
            kept_bg += 1;
        }
    }
    assert!(kept_fg > 0 && kept_bg > 0, "確定領域が両側とも無い");
}

/// 商品の色をした画素でも、確定背景と言われれば消えること。
///
/// **色では区別できないものを空間で教えるのが、この入口の存在理由である。**
/// 商品と同じ色の小道具を指しても、そこから商品へは色の規則で進めないので
/// 商品は残る。
#[test]
fn a_background_mask_removes_a_prop_that_matches_the_product() {
    let dir = fixture_dir();
    let mut img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    // 商品と同じ色の小道具を左上に置く（商品からは離れている）
    let product = img.get_pixel(100, 100).0;
    for y in 10..30 {
        for x in 10..30 {
            img.put_pixel(x, y, image::Rgba(product));
        }
    }
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("cut.png");

    let plain = run_cutout(&[input.to_str().unwrap(), "-o", output.to_str().unwrap()]);
    assert!(plain.status.success());
    let kept = image::open(&output).unwrap().to_rgba8();
    assert_eq!(kept.get_pixel(20, 20)[3], 255, "対照：小道具は前景で残る");

    let mut mask = image::RgbaImage::from_pixel(200, 200, image::Rgba([0, 0, 0, 255]));
    paint(&mut mask, (5, 5, 35, 35), 255);
    let path = write_png(dir.path(), "bg.png", &mask);

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--force",
        "--bg-mask",
        path.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    assert_eq!(v["constraints"]["sources"][0], "bg_mask");

    let cut = image::open(&output).unwrap().to_rgba8();
    assert_eq!(cut.get_pixel(20, 20)[3], 0, "指した小道具が消えていない");
    assert_eq!(cut.get_pixel(100, 100)[3], 255, "商品まで巻き込んでいる");
}

/// 多角形を正規化座標で受けること。ビジョンモデルは 0.0-1.0 で返す。
#[test]
fn a_polygon_is_accepted_in_normalized_coordinates() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");

    // 画像の左上 1/4 を確定前景にする（商品の外なので、色では前景にならない）
    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--normalized",
        "--fg-polygon",
        "0.05,0.05,0.25,0.05,0.25,0.25,0.05,0.25",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    assert_eq!(v["constraints"]["sources"][0], "fg_polygon");
    // 0.2 x 0.2 = 全体の 4%
    let fg = v["constraints"]["fg_ratio"].as_f64().unwrap();
    assert!((fg - 0.04).abs() < 0.005, "面の大きさが合わない: {fg}");

    let cut = image::open(&output).unwrap().to_rgba8();
    assert_eq!(cut.get_pixel(30, 30)[3], 255, "指した面が守られていない");
    assert_eq!(cut.get_pixel(60, 10)[3], 0, "面の外まで守っている");
}

/// **小さい確定前景が面積フィルタに黙って消えないこと。**
///
/// `--cleanup` の下限は解像度に比例するので、高解像度ほど大きな指示が消える
/// （5712x4284 では 20x20 の `--fg-polygon` が丸ごと落ちた）。しかも
/// `constraints.sources` には入口の名前が出たままなので、結果の JSON からは
/// 「指示は効いた」としか読めない。ここでは 200x200 と `--cleanup 12`
/// （下限 625px²）で同じ大きさ関係を作る。
///
/// **同じ実行の中に対照を置く。** 指示の無い 20x20 の塊は消えるので、
/// しきい値が本当に指示より大きいことがその場で確かめられる。対照を商品から
/// 離して置くのは、堤防が残す 1px の縁どうしが 8 近傍でつながると、
/// 成分が商品と合体して面積フィルタに掛からなくなるためである。
#[test]
fn a_small_forced_foreground_survives_the_speck_filter() {
    let dir = fixture_dir();
    let mut img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    // 対照：指示を伴わない 20x20 の濃い塊（商品は x 44-156 / y 32-168）
    paint(&mut img, (10, 160, 29, 179), 30);
    let input = write_png(dir.path(), "speck.png", &img);
    let output = dir.path().join("cut.png");

    // 20x20 = 400px² は下限 625px² を下回る
    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--cleanup",
        "12",
        "--fg-polygon",
        "10,10,30,10,30,30,10,30",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(json_stdout(&out)["constraints"]["sources"][0], "fg_polygon");

    let cut = image::open(&output).unwrap().to_rgba8();
    assert_eq!(
        cut.get_pixel(20, 170)[3],
        0,
        "対照が消えていない。--cleanup 12 の下限が 400px² を超えていない"
    );
    assert_eq!(
        cut.get_pixel(20, 20)[3],
        255,
        "確定前景が面積フィルタに消された"
    );

    // 種の円（半径 5px = 81px²）も同じ約束の下にある
    let seeded = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--force",
        "--cleanup",
        "12",
        "--fg-seed",
        "20,20",
    ]);
    assert!(
        seeded.status.success(),
        "{}",
        String::from_utf8_lossy(&seeded.stderr)
    );
    let cut = image::open(&output).unwrap().to_rgba8();
    assert_eq!(
        cut.get_pixel(20, 20)[3],
        255,
        "--fg-seed の円が面積フィルタに消された"
    );
}

/// 指示が決めた境界しか無ければ `separability` は `null` になること。
///
/// **契約が禁じているのは 0.0 のほうである。** `null_means` は「測れる境界が
/// 無かった。0（色差が無い）ではない」と言っている。確定前景と確定背景を
/// 隙間なく接して置けば、そこに色の判断は 1 つも入っていないので、
/// 返すべきものは「測れなかった」でしかない。
///
/// 除外を「前景側が確定前景 **かつ** 背景側が確定背景」の厳密一致で問うと、
/// 境界が 1px でもずれた瞬間に素通りして 0.0 が出る。refine と feather が
/// 動かす場合もあれば、ここのように**不明の帯を挟んだだけ**でもそうなる
/// （フィルが指示にぶつかって止まった線は、やはり色の判断ではない）。
#[test]
fn a_boundary_drawn_entirely_by_the_instructions_is_not_measurable() {
    let dir = fixture_dir();
    // 一様な背景。色の手がかりはどこにも無い
    let img = image::RgbaImage::from_pixel(200, 200, image::Rgba([248, 248, 247, 255]));
    let input = write_png(dir.path(), "flat.png", &img);
    let output = dir.path().join("cut.png");

    // 中央の 40x40 を確定前景、その外側を 4 枚の帯で確定背景にする
    // （多角形 1 つでは「矩形の外」を表せない）。帯と確定前景の隙間 `gap` を
    // 広げて、隙間なく接する場合と 2px の不明帯を挟む場合の両方を見る
    let run = |name: &str, gap: u32| -> Value {
        let (a, b) = (80 - gap, 120 + gap);
        let out = run_cutout(&[
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--force",
            "--fg-polygon",
            "80,80,120,80,120,120,80,120",
            &format!("--bg-polygon=40,40,160,40,160,{a},40,{a}"),
            &format!("--bg-polygon=40,{b},160,{b},160,160,40,160"),
            &format!("--bg-polygon=40,{a},{a},{a},{a},{b},40,{b}"),
            &format!("--bg-polygon={b},{a},160,{a},160,{b},{b},{b}"),
        ]);
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)
    };

    for (name, gap) in [("隙間なく接する", 0), ("2px の不明帯を挟む", 2)] {
        let v = run(name, gap);
        assert!(
            v["constraints"]["fg_ratio"].as_f64().unwrap() > 0.0
                && v["constraints"]["bg_ratio"].as_f64().unwrap() > 0.0,
            "{name}: 指示が置かれていない: {v}"
        );
        assert!(
            v["mask"]["separability"].is_null(),
            "{name}: 指示が引いた線を色の境界として数えている: {}",
            v["mask"]["separability"]
        );
    }
}

/// 画素座標を `--normalized` で渡す取り違えを断ること。
#[test]
fn a_pixel_polygon_passed_as_normalized_is_rejected() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--normalized",
        "--fg-polygon",
        "10,10,50,10,50,50",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json_stdout(&out)["error"]["code"], "INVALID_POLYGON");
}

/// 点数が足りない多角形は clap が断る。**code を伴わない exit 2 になる。**
#[test]
fn a_two_point_polygon_never_reaches_the_command() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--fg-polygon",
        "10,10,50,50",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty(), "パーサの失敗で JSON が出ている");
    assert!(String::from_utf8_lossy(&out.stderr).contains("3"));
}

/// 寸法の違うマスクは拡縮せずに断ること。
///
/// **黙って伸ばすと、指示した境界が商品の輪郭から半画素ずつずれたまま、
/// 結果だけがそれらしく返る。**
#[test]
fn a_mask_of_the_wrong_size_is_refused() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");
    let mask = write_gray(dir.path(), "mask.png", 100, 200, 255);

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--fg-mask",
        mask.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(2));
    let v = json_stdout(&out);
    assert_eq!(v["error"]["code"], "MASK_SIZE_MISMATCH");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("100x200") && message.contains("200x200"),
        "両方の寸法を出すべき: {message}"
    );
    assert!(
        v["error"]["hint"].as_str().unwrap().contains("kiri info"),
        "合わせ方を言うべき: {v}"
    );
}

/// 読めないマスクは、どの指示のどのファイルかまで言うこと。
#[test]
fn an_unreadable_mask_names_the_flag_and_the_path() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");
    let missing = dir.path().join("nope.png");

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--trimap",
        missing.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(3), "入力の失敗と同じ分類になる");
    let v = json_stdout(&out);
    assert_eq!(v["error"]["code"], "INPUT_UNREADABLE");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("--trimap"),
        "どの指示かが分からない: {message}"
    );
    assert!(
        message.contains("nope.png"),
        "どのファイルかが分からない: {message}"
    );
}

/// JPEG で渡したマスクでも、指示された面積が膨らまないこと。
///
/// **「輝度が 0 でない」ではリンギングを拾う。** 黒く塗ったはずの周囲に
/// 1 桁の値が散り、実測で指示面積が 2.4 倍になっていた。中点（128）で
/// 切れば、可逆でない形式を経由しても指示は動かない。
#[test]
fn a_lossy_mask_does_not_inflate_the_instructed_area() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");

    // 黒地に 60x60 の白い矩形。境目の周りに JPEG のリンギングが出る
    let mut mask = image::RgbaImage::from_pixel(200, 200, image::Rgba([0, 0, 0, 255]));
    paint(&mut mask, (70, 70, 129, 129), 255);
    let path = write_jpeg(dir.path(), "mask.jpg", &mask);

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--bg-mask",
        path.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    let pixels = v["constraints"]["bg_pixels"].as_u64().unwrap();
    assert!(
        (3400..=3800).contains(&pixels),
        "指示された面積が 60x60=3600 から離れている: {pixels}"
    );
}

/// EXIF Orientation を持つ指示画像は、黙って向き違いのまま使わないこと。
///
/// **180 度（3）や鏡像（2/4）は寸法が変わらない。** `MASK_SIZE_MISMATCH` を
/// 素通りして、上下逆さまの指示がそのまま効く。結果の数値からは
/// 「切り抜きが下手」としか読めない失敗である。
#[test]
fn a_mask_carrying_an_exif_orientation_is_reported() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");

    let mut mask = image::RgbaImage::from_pixel(200, 200, image::Rgba([0, 0, 0, 255]));
    paint(&mut mask, (10, 10, 60, 60), 255);
    let path = write_jpeg_with_orientation(dir.path(), "rotated.jpg", &mask, 3);

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--bg-mask",
        path.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    assert!(
        has_warning(&v, "MASK_ORIENTATION_IGNORED"),
        "向きを無視したことを報せていない: {:?}",
        warning_codes(&v)
    );
    let w = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "MASK_ORIENTATION_IGNORED")
        .unwrap();
    assert_eq!(w["data"]["orientation"], 3);
    assert!(
        w["message"].as_str().unwrap().contains("rotated.jpg"),
        "どのファイルかが分からない: {w}"
    );
    assert!(w["hint"].as_str().unwrap().contains("向き"), "{w}");
}

/// 渡したのに 1 画素も塗らなかった指示は、黙って無かったことにしないこと。
///
/// **`sources` に無いことを「空だった」と読ませるのは無理がある。**
/// 渡し忘れと空振りは打つ手が違うので、code で分ける。ブロックそのものは
/// 出す（比率 0、`sources` は空配列）。
#[test]
fn an_instruction_that_marked_nothing_is_reported() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--fg-polygon",
        "500,500,600,500,600,600",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    assert!(
        has_warning(&v, "CONSTRAINT_EMPTY"),
        "空振りを報せていない: {:?}",
        warning_codes(&v)
    );
    let w = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "CONSTRAINT_EMPTY")
        .unwrap();
    assert_eq!(w["data"]["source"], "fg_polygon");

    let c = &v["constraints"];
    assert!(!c.is_null(), "constraints ごと消えている: {v}");
    assert_eq!(c["sources"].as_array().unwrap().len(), 0);
    assert_eq!(c["fg_ratio"], 0.0);
    assert_eq!(c["fg_pixels"], 0);
}

/// 確定前景と確定背景が重なったら断ること。
///
/// **黙ってどちらかを選ぶと「指定が効いていない」という最も追いにくい失敗に
/// なる。** 重なった画素数と外接矩形まで返して、どこを直せばよいかを示す。
#[test]
fn overlapping_instructions_are_refused() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--fg-polygon",
        "10,10,60,10,60,60,10,60",
        "--bg-polygon",
        "50,50,120,50,120,120,50,120",
    ]);
    assert_eq!(out.status.code(), Some(2));
    let v = json_stdout(&out);
    assert_eq!(v["error"]["code"], "CONSTRAINT_CONFLICT");
    let message = v["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("100") && message.contains("50,50"),
        "重なりの量と場所を言うべき: {message}"
    );
    assert!(
        v["error"]["hint"].as_str().unwrap().contains("片方"),
        "直し方を言うべき: {v}"
    );
    assert!(!output.exists(), "断ったのに書き出している");
}

/// 指示を渡さなければ `constraints` はキーごと現れないこと。
///
/// **`null` も出さない。** 「指示していない」と「指示したが空だった」を
/// 同じ形にすると、読み手は自分の指示が届いたかを判断できない。
#[test]
fn the_constraints_block_appears_only_when_something_was_given() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");

    let plain = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
    ]);
    assert!(plain.status.success());
    assert!(
        json_stdout(&plain).get("constraints").is_none(),
        "指示が無いのに constraints が出ている"
    );

    // --fg-seed も空間的な指示の 1 つ。半径 5px の円が確定前景になる
    let seeded = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--fg-seed",
        "100,100",
    ]);
    assert!(seeded.status.success());
    let v = json_stdout(&seeded);
    assert_eq!(v["constraints"]["sources"][0], "fg_seed");
    assert!(v["constraints"]["fg_ratio"].as_f64().unwrap() > 0.0);
    assert_eq!(v["constraints"]["bg_ratio"], 0.0);
}

/// 指示を重ねると、効いた入口が並ぶこと。
#[test]
fn every_source_that_marked_a_pixel_is_listed() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");
    let mask = write_gray(dir.path(), "empty.png", 200, 200, 0);

    let out = run_cutout(&[
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--fg-polygon",
        "80,80,120,80,120,120,80,120",
        "--bg-polygon",
        "0,0,20,0,20,20,0,20",
        // 1 画素も塗らないマスク。**渡しても sources には出ない**
        "--fg-mask",
        mask.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let sources = json_stdout(&out)["constraints"]["sources"].clone();
    assert_eq!(sources[0], "fg_polygon");
    assert_eq!(sources[1], "bg_polygon");
    assert_eq!(
        sources.as_array().unwrap().len(),
        2,
        "空の入口が出ている: {sources}"
    );
}

/// プレビューの重ね描きは、指示があるときにだけ現れること。
///
/// **指示が無い実行のバイト列は 1 バイトも動かない。** 重ね描きは指示の
/// 置き場所を確かめるためのもので、既存の検証画像を変える理由が無い。
#[test]
fn the_preview_overlay_appears_only_with_instructions() {
    let dir = fixture_dir();
    let input = constraint_fixture(dir.path());
    let output = dir.path().join("cut.png");

    let preview = |name: &str, extra: &[&str]| -> Vec<u8> {
        let path = dir.path().join(name);
        let mut args = vec![
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--force",
            "--preview",
            path.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        let out = run_cutout(&args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        std::fs::read(&path).unwrap()
    };

    let plain = preview("a.png", &[]);
    let again = preview("b.png", &[]);
    assert_eq!(plain, again, "指示なしのプレビューが決定的でない");

    let marked = preview("c.png", &["--fg-polygon", "80,80,120,80,120,120,80,120"]);
    assert_ne!(plain, marked, "指示が重ね描きされていない");
}

/// spec からも同じ指示を渡せること。**相対パスは spec の場所を基準に解く。**
#[test]
fn the_batch_spec_accepts_spatial_instructions() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    write_png(dir.path(), "p0.png", &img);
    let mut mask = image::RgbaImage::from_pixel(200, 200, image::Rgba([0, 0, 0, 255]));
    paint(&mut mask, (10, 10, 40, 40), 255);
    write_png(dir.path(), "fg.png", &mask);

    let spec = write_spec(
        dir.path(),
        r#"{"defaults":{"format":"png"},
            "items":[{"input":"p0.png","output":"out/a.png",
                      "fg_mask":"fg.png",
                      "bg_polygons":[[100,10,140,10,140,40,100,40]]}]}"#,
    );
    let out = run_batch(&spec, &[]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    let constraints = &v["results"][0]["result"]["constraints"];
    assert_eq!(constraints["sources"][0], "fg_mask");
    assert_eq!(constraints["sources"][1], "bg_polygon");
    assert!(constraints["fg_ratio"].as_f64().unwrap() > 0.0);

    let cut = image::open(dir.path().join("out/a.png"))
        .unwrap()
        .to_rgba8();
    assert_eq!(cut.get_pixel(25, 25)[3], 255, "マスクが効いていない");
}

/// 新しいキーの綴り違いも候補を示して断ること。
#[test]
fn a_misspelled_spatial_key_suggests_the_right_one() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 1);
    let spec = write_spec(
        dir.path(),
        r#"{"items":[{"input":"p0.png","output":"a.png","fg_polygon":[[0,0,1,0,1,1]]}]}"#,
    );

    let out = run_batch(&spec, &[]);
    assert_eq!(out.status.code(), Some(3));
    let v = json_stdout(&out);
    assert_eq!(v["error"]["code"], "SPEC_UNKNOWN_FIELD");
    assert!(
        v["error"]["hint"].as_str().unwrap().contains("fg_polygons"),
        "綴り違いの候補を示すべき: {v}"
    );
}

/// spec の多角形も CLI と同じ関門を通ること。
#[test]
fn a_two_point_polygon_in_a_spec_is_rejected() {
    let dir = fixture_dir();
    batch_fixture(dir.path(), 1);
    let spec = write_spec(
        dir.path(),
        r#"{"items":[{"input":"p0.png","output":"a.png","fg_polygons":[[0,0,1,1]]}]}"#,
    );

    let out = run_batch(&spec, &[]);
    // 項目の失敗は全体を止めない。exit 4 で results[] に理由が入る
    assert_eq!(out.status.code(), Some(4));
    let v = json_stdout(&out);
    assert_eq!(v["results"][0]["error"]["code"], "INVALID_POLYGON");
}

#[test]
fn debug_mask_is_written_and_reported() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 150,
        height: 150,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("cut.png");
    let mask = dir.path().join("mask.png");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--debug-mask",
            mask.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert!(out.status.success());
    assert!(mask.exists(), "マスクが書き出されていない");
    assert_eq!(
        json_stdout(&out)["mask"]["debug_mask"],
        mask.to_str().unwrap()
    );
}

#[test]
fn cutout_warns_when_almost_nothing_is_removed() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 150,
        height: 150,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("cut.png");

    // 許容量 0 なら背景がほぼ残る。AI がこれを検出できること
    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--tolerance",
            "0",
            "--json",
        ])
        .output()
        .unwrap();

    assert!(out.status.success());
    let v = json_stdout(&out);
    assert!(
        has_warning(&v, "FOREGROUND_TOO_LARGE"),
        "失敗が検出できていない: {:?}",
        warning_codes(&v)
    );
}

/// 商品が画面外へ抜けて外周を汚染したら、主体の数値を信用してはいけない。
///
/// **縮小が走る 600px で回すこと。** 主体は長辺 250px へ縮小してから測るので、
/// 200px の画像ではこの経路を踏まず、下の `cutout_flags_a_product_running_off_the_frame`
/// では検出できない。縮小が入ると、閾値から追い出された商品の輪郭に
/// Lanczos3 のリンギングが 1px の帯として残り、それが `far` のほぼ全部になる。
/// `capture_ratio` が 1.0 近くへ張り付き、**誤検出を弾くはずの捕捉率が誤検出を
/// 後押しする向きに反転する。**
///
/// 返る矩形は画面の 3 分の 1 を占める物体を完全に外している。従えばそれが
/// 丸ごと消える。**誤った助言は助言が無いより悪い。**
#[test]
fn a_frame_filling_object_never_earns_high_confidence() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "bleed.png", &bleeding_product_scene(600, 600));
    let output = dir.path().join("cut.png");

    // **1 色モデルで固定する。** この構図が危ないのは「外周 ΔE の p90 が
    // 汚染されて、面積も捕捉率も通ってしまう」からで、その状態を作れるのは
    // 1 色で測ったときだけである。照明場は外周に掛かった灰色を背景として
    // 吸うので、同じ穴がそもそも開かない
    let out = kiri()
        .args([
            "info",
            input.to_str().unwrap(),
            "--background-model",
            "flat",
            "--json",
        ])
        .output()
        .unwrap();
    let v = json_stdout(&out);

    // 前提：面積も捕捉率もこの構図を通してしまう。**弾けるのは
    // 「矩形の外に何が残ったか」だけである**
    let s = &v["subject"];
    assert!(
        s["capture_ratio"].as_f64().unwrap() > 0.70,
        "前提が崩れている: {s}"
    );
    assert!(
        s["leftover_ratio"].as_f64().unwrap() >= 0.15,
        "矩形の外に残った塊を見落としている: {s}"
    );

    // 数値は返してよい。信用してよいかだけが問題である。
    // **`assert_ne!` では `subject` が null でも通ってしまう**ので、
    // 「low が出ている」ことを直接押さえる
    assert_eq!(
        s["confidence"], "low",
        "主体を取りこぼした矩形を信用している: {s}"
    );

    // 既定（照明場）でも信用しない。**弾く仕組みは変わってよいが、
    // 結論が裏返ってはいけない**——ここでは捕捉率が落ちて Low になる
    let auto = json_stdout(
        &kiri()
            .args(["info", input.to_str().unwrap(), "--json"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        auto["subject"]["confidence"], "low",
        "照明場で信頼度が裏返っている: {}",
        auto["subject"]
    );

    // 信頼度が high でない以上、bbox を勧めてはならない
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
    assert!(out.status.success());
    let v = json_stdout(&out);
    assert!(
        !has_warning(&v, "BBOX_RECOMMENDED"),
        "誤った矩形へ誘導している: {:?}",
        warning_codes(&v)
    );
    // **「助言が出ない」だけでは、最悪の結果で通ってしまう。** 場が外周の
    // 灰色を背景として学べば物体はまるごと消え、消えた結果として
    // `BBOX_RECOMMENDED` も出なくなる。物体が残っていることまで言う
    // （灰色 35% + 右下の四角で正解は 0.45 前後）
    assert!(
        v["mask"]["foreground_ratio"].as_f64().unwrap() > 0.40,
        "物体が消えた結果として警告が消えている: {}",
        v["mask"]
    );
}

/// **同じ汚染構図を、リポジトリ自身の織り目テクスチャの上で固定する。**
///
/// 外周統計から汚染を当てる規則は、無地の背景でしか成立しなかった。織り目が
/// あるだけで外周 ΔE の p50 が 6.3 まで上がり、判定は素通しして、画面の 35% を
/// 占める物体を丸ごと外した矩形を `confidence: high` で勧めた。
/// **上の無地版だけを押さえていても、この穴は開いたままになる。**
#[test]
fn the_same_poison_on_the_repositorys_own_texture_is_caught_too() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "woven.png", &woven_poisoned_scene(600, 600));
    let output = dir.path().join("cut.png");

    // 上と同じ理由で 1 色モデルで固定する（この穴は 1 色でしか開かない）
    let v = json_stdout(
        &kiri()
            .args([
                "info",
                input.to_str().unwrap(),
                "--background-model",
                "flat",
                "--json",
            ])
            .output()
            .unwrap(),
    );

    // 前提：**旧規則の指紋（p50 < 5）が出ない。** 織り目そのものが p50 を押し上げる
    let d = &v["background"]["perimeter_delta_e"];
    assert!(
        d["p50"].as_f64().unwrap() > 5.0,
        "織り目が効いていない。この回帰テストの意味が失われている: {d}"
    );
    // 前提：面積も捕捉率も通ってしまう
    let s = &v["subject"];
    assert!(
        s["area_ratio"].as_f64().unwrap() > 0.05 && s["capture_ratio"].as_f64().unwrap() > 0.70,
        "前提が崩れている: {s}"
    );

    assert_eq!(
        s["confidence"], "low",
        "織り目の上では汚染を見逃している: {s}"
    );

    // 既定（照明場）でも結論は裏返らない
    let auto = json_stdout(
        &kiri()
            .args(["info", input.to_str().unwrap(), "--json"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        auto["subject"]["confidence"], "low",
        "照明場で信頼度が裏返っている: {}",
        auto["subject"]
    );

    let v = json_stdout(
        &kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap(),
    );
    assert!(
        !has_warning(&v, "BBOX_RECOMMENDED"),
        "誤った矩形へ誘導している: {:?}",
        warning_codes(&v)
    );
    // 上と同じ理由で、物体が残っていることまで言う。**物体が消えれば
    // 警告も消えるので、警告の不在だけを見ていると最悪の結果で通る**
    assert!(
        v["mask"]["foreground_ratio"].as_f64().unwrap() > 0.40,
        "物体が消えた結果として警告が消えている: {}",
        v["mask"]
    );
}

/// 対照：外周に帯が掛かっていても、主体を捉えられていれば `high` のまま。
///
/// **上の 2 本と対で意味を持つ。** 疑わしきを片端から Low に落とせば汚染の
/// テストは通り続けるが、機能そのものが死ぬ。旧規則はまさにこれを踏んで、
/// 主体を完璧に検出（area 14.1% / capture 98.1%）している画像を Low へ落とし、
/// `cutout` の警告を `SUBJECT_TOUCHES_EDGE`——C-1 で誤診として潰したもの——へ
/// 戻していた。
#[test]
fn a_band_on_the_edge_does_not_cost_the_subject_its_confidence() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "band.png", &shadow_band_scene(800, 800, 200));
    let output = dir.path().join("cut.png");

    let v = json_stdout(
        &kiri()
            .args(["info", input.to_str().unwrap(), "--json"])
            .output()
            .unwrap(),
    );
    let s = &v["subject"];
    // 前提：帯は外周 ΔE を跳ね上げている（旧規則ならここで Low に落ちた）
    let d = &v["background"]["perimeter_delta_e"];
    assert!(
        d["p90"].as_f64().unwrap() > 15.0,
        "帯が効いていない。対照の意味が失われている: {d}"
    );
    assert_eq!(s["confidence"], "high", "帯を汚染と読んでいる: {s}");
    assert!(
        s["leftover_ratio"].as_f64().unwrap() < 0.15,
        "帯だけが残っているはず: {s}"
    );

    // **`SUBJECT_TOUCHES_EDGE` へ戻っていないこと。** 商品は中央にあり、
    // 見切れてはいない。
    //
    // 1 色モデルで問う。帯は背景色から離れているので 1 色では前景として残り、
    // それが端に達する——「外周接触をどう読むか」の分岐が働くのはこの状態で
    // ある。照明場は帯ごと背景として吸ってしまい、分岐そのものに届かない
    let v = json_stdout(
        &kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--background-model",
                "flat",
                "--json",
            ])
            .output()
            .unwrap(),
    );
    assert_eq!(v["mask"]["touches_edge"], true, "前提が崩れている: {v}");
    assert!(
        !has_warning(&v, "SUBJECT_TOUCHES_EDGE"),
        "見切れの誤診が復活している: {:?}",
        warning_codes(&v)
    );
    assert!(
        has_warning(&v, "BBOX_RECOMMENDED"),
        "解ける画像で助言が出ていない: {:?}",
        warning_codes(&v)
    );

    // **既定（照明場）でも同じ答えになる。帯は場の材料から外れる。**
    //
    // 場の材料には 1 色の中央値からの色の門が掛かっており、この帯（ΔE 17.67）は
    // 門（既定 15）の外側にある。吸わせようと門を広げると、**同じ ΔE の物体まで
    // 背景として学ぶ**——`woven_poisoned_scene` の灰色の物体は ΔE 17.74 で、
    // この帯と 0.07 しか違わない。色差だけでは「背景に落ちた影」と「背景に
    // 置かれた物体」を分けられないので、**物体を消さない側へ倒してある**
    // （門を 18 まで広げると、この帯は吸われる代わりに画面の 35% を占める
    // 灰色の物体が消え、前景比率は 0.4461 → 0.1068 になる）。
    //
    // 残るのは 1 色モデルと同じ「bbox を勧める」で、これは**実行できる助言**
    // である。帯が前景に残ること自体は矩形ひとつで解ける
    let auto = json_stdout(
        &kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                dir.path().join("auto.png").to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap(),
    );
    assert_eq!(
        auto["settings"]["background_model"], "field",
        "既定で照明場が効いていない: {auto}"
    );
    let codes = warning_codes(&auto);
    assert!(
        codes.contains(&"BBOX_RECOMMENDED".to_string()),
        "解ける画像で助言が出ていない: {codes:?}"
    );
    assert!(
        !codes.contains(&"SUBJECT_TOUCHES_EDGE".to_string()),
        "見切れの誤診が復活している: {codes:?}"
    );
    // **1 色と同じ画素になっていること。** 場が効いていながら帯を吸わない以上、
    // 結果は 1 色モデルと変わらないはずで、そこがずれていたら場が別の何かを
    // 学んでいる
    assert!(
        (auto["mask"]["foreground_ratio"].as_f64().unwrap()
            - v["mask"]["foreground_ratio"].as_f64().unwrap())
        .abs()
            < 0.01,
        "1 色と場で結果が食い違っている: {} と {}",
        auto["mask"],
        v["mask"]
    );
}

#[test]
fn cutout_flags_a_product_running_off_the_frame() {
    let dir = fixture_dir();
    // 商品が下端まで伸びて見切れている状態を作る。
    // 全面を商品にすると外周サンプルまで商品色になり、背景推定自体が成立しない
    let mut img = image::RgbaImage::from_pixel(120, 120, image::Rgba([250, 250, 249, 255]));
    for y in 70..120 {
        for x in 40..80 {
            img.put_pixel(x, y, image::Rgba([40, 40, 40, 255]));
        }
    }
    let input = write_png(dir.path(), "cropped.png", &img);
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

    assert!(out.status.success());
    let v = json_stdout(&out);
    assert_eq!(v["mask"]["touches_edge"], true);
    assert!(
        has_warning(&v, "SUBJECT_TOUCHES_EDGE"),
        "{:?}",
        warning_codes(&v)
    );
    // 対照。均一な背景での外周接触は正真正銘の見切れなので、bbox を勧めては
    // ならない（bbox は見切れを直さない）。
    // `a_non_uniform_background_recommends_a_bbox_instead_of_crying_crop` と対
    assert!(
        !has_warning(&v, "BBOX_RECOMMENDED"),
        "見切れに bbox を勧めている: {:?}",
        warning_codes(&v)
    );
}

/// **「外周に接している」を「見切れている」と読むのは、bbox が無く背景が
/// 不均一なときには誤診である。**
///
/// その状態で外周に接しているのは商品ではなく、前景として取り残された背景側で
/// ある。実写（不織布の上のリモコン）では bbox を与えれば `touches_edge` が
/// false になり、商品は見切れていなかった。見切れは撮り直すしかないが、
/// こちらは bbox 一つで解ける。同じ文言で報せると、エージェントは解ける問題を
/// 諦めてしまう。
///
/// **対照として `cutout_flags_a_product_running_off_the_frame`（均一背景で
/// 本当に見切れているシーン）を必ず併せて見ること。** 片側だけを固定すると、
/// 仕組みが死んで全件が同じ警告になっても、どちらか一方は通り続ける。
#[test]
fn a_non_uniform_background_recommends_a_bbox_instead_of_crying_crop() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "split.png", &split_background_scene(300, 300));
    let output = dir.path().join("cut.png");

    // **1 色モデルで問う。** 「背景側が前景として残って端に達する」状態を
    // 作れるのは 1 色で測ったときだけで、照明場は上下 2 色の段差ごと吸って
    // しまう（吸えることは下で対にして押さえる）。分岐そのものを測るには、
    // 分岐が働く状態を作らなければならない
    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--background-model",
            "flat",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let v = json_stdout(&out);

    // 前提：背景が不均一で、背景側が前景として残り、それが端に達している
    assert!(v["background"]["uniformity"].as_f64().unwrap() < 0.9, "{v}");
    assert_eq!(v["mask"]["touches_edge"], true, "前提が崩れている: {v}");

    let codes = warning_codes(&v);
    assert!(codes.contains(&"BBOX_RECOMMENDED".to_string()), "{codes:?}");
    assert!(
        !codes.contains(&"SUBJECT_TOUCHES_EDGE".to_string()),
        "誤診が残っている: {codes:?}"
    );

    // 勧めた bbox がそのまま実行でき、しかも効くこと。**実行できない助言は
    // 助言ではない。** hint の文字列をそのまま引数へ割って渡す
    let hint = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "BBOX_RECOMMENDED")
        .unwrap()["hint"]
        .as_str()
        .unwrap()
        .to_string();
    let bbox = hint
        .split_whitespace()
        .nth(1)
        .expect("hint が --bbox <値> の形になっていない");

    let fixed = dir.path().join("fixed.png");
    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            fixed.to_str().unwrap(),
            "--background-model",
            "flat",
            "--bbox",
            bbox,
            "--normalized",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "勧めた bbox が通らない: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let fixed = json_stdout(&out);
    let before = v["mask"]["foreground_ratio"].as_f64().unwrap();
    let after = fixed["mask"]["foreground_ratio"].as_f64().unwrap();
    assert!(
        after < before / 2.0,
        "勧めた bbox が効いていない: {before} -> {after}"
    );
    assert!(
        !warning_codes(&fixed).contains(&"BBOX_RECOMMENDED".to_string()),
        "bbox を指定したのに勧め続けている: {:?}",
        warning_codes(&fixed)
    );

    // **既定（照明場）は bbox なしでここを解く。** 上下 2 色の背景は
    // 照明場が持てる形そのもので、1 色で測ったときに残っていた背景側が
    // 丸ごと消える。助言が要らなくなることまでを対で押さえる
    let auto = json_stdout(
        &kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                dir.path().join("auto.png").to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap(),
    );
    assert_eq!(
        auto["settings"]["background_model"], "field",
        "既定で照明場が効いていない: {auto}"
    );
    assert_eq!(
        auto["mask"]["touches_edge"], false,
        "背景側が前景として残っている: {auto}"
    );
    let after = auto["mask"]["foreground_ratio"].as_f64().unwrap();
    assert!(
        (0.15..0.25).contains(&after),
        "商品だけが残っていない: {after}"
    );
    let codes = warning_codes(&auto);
    assert!(
        !codes.contains(&"BBOX_RECOMMENDED".to_string())
            && !codes.contains(&"SUBJECT_TOUCHES_EDGE".to_string()),
        "何も残っていないのに残っていると言っている: {codes:?}"
    );
    assert!(
        codes.contains(&"BACKGROUND_FIELD_USED".to_string()),
        "場を使ったことを黙っている: {codes:?}"
    );
}

#[test]
fn cutout_respects_the_overwrite_guard() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 100,
        height: 100,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("cut.png");
    std::fs::write(&output, b"existing").unwrap();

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

    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json_stdout(&out)["error"]["code"], "OUTPUT_EXISTS");
}

#[test]
fn cutout_to_jpeg_composites_onto_the_given_background() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("flat.jpg");

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--background",
            "#FFFFFF",
            "--json",
        ])
        .output()
        .unwrap();

    assert!(out.status.success());
    let v = json_stdout(&out);
    assert_eq!(v["outputs"][0]["format"], "jpeg");
    assert!(
        has_warning(&v, "ALPHA_FLATTENED"),
        "{:?}",
        warning_codes(&v)
    );
}
