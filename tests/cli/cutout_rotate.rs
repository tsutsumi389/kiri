//! cutout --rotate と --rotate auto（Phase 23）

use super::*;

/// 切り抜きと回転を 1 本の実行に畳む。
///
/// **順序は 切り抜き → 回転 → キャンバス → 影 で固定である。** `kiri rotate` で
/// 先に回してから `cutout` へ流すと、回転が四隅に作った透過の余白が外周に乗り、
/// 背景推定がそれを背景色の標本として数える。
#[test]
fn cutout_rotates_after_it_cuts_and_reports_the_angle() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 240,
        height: 160,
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
            "--rotate",
            "90",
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
    assert_eq!(v["rotate"]["angle"], 90.0);
    assert_eq!(v["rotate"]["resampled"], false, "90 度単位は補間し直さない");
    // 出力の縦横が入れ替わっている
    assert_eq!(v["outputs"][0]["width"], 160);
    assert_eq!(v["outputs"][0]["height"], 240);
    // 入力の寸法は回す前のまま
    assert_eq!(v["source"]["width"], 240);
    assert_eq!(v["source"]["height"], 160);
}

/// 負値は反時計回り。`kiri rotate` と同じく `[0, 360)` へ正規化して返す。
#[test]
fn cutout_normalizes_a_negative_rotation() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 160,
        height: 120,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let out = kiri()
        .args([
            "cutout",
            input.to_str().unwrap(),
            "-o",
            dir.path().join("cut.png").to_str().unwrap(),
            "--rotate",
            "-90",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(json_stdout(&out)["rotate"]["angle"], 270.0);
}

/// 回さなかった実行は `rotate` ブロックを持たない。
///
/// `canvas` / `shadow` と同じ規約で、「回さなかった」と「回せない（古い版）」を
/// `null` で混ぜない。`--rotate 360` は恒等変換なので回した側に数えない。
#[test]
fn cutout_without_a_rotation_has_no_rotate_block() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    for extra in [vec![], vec!["--rotate", "360"]] {
        let output = dir.path().join(format!("cut{}.png", extra.len()));
        let mut args = vec![
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--json",
        ];
        args.extend_from_slice(&extra);
        let out = kiri().args(&args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            json_stdout(&out).get("rotate").is_none(),
            "回していない実行に rotate ブロックが出ている: {extra:?}"
        );
    }
}

/// 回してからキャンバスへ載せる。**キャンバスの寸法は指定どおりに収まる。**
///
/// 逆順（載せてから回す）だと外接矩形が広がって指定の寸法を割る。
#[test]
fn cutout_places_the_rotated_subject_on_the_canvas() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 140,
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
            "--rotate",
            "30",
            "--canvas",
            "400x400",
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
    assert_eq!(v["rotate"]["angle"], 30.0);
    assert_eq!(
        v["rotate"]["resampled"], true,
        "90 度単位でなければ補間する"
    );
    assert_eq!(v["outputs"][0]["width"], 400);
    assert_eq!(v["outputs"][0]["height"], 400);
    assert_eq!(v["canvas"]["width"], 400);

    // 四隅は余白のまま。回した外接矩形が中央へ載っている
    let placed = image::open(&output).unwrap().to_rgba8();
    assert_eq!(placed.get_pixel(0, 0)[3], 0);
    assert_eq!(placed.get_pixel(399, 399)[3], 0);
}

// --- cutout --rotate auto（Phase 23）---

/// `deg` だけ時計回りに倒した濃色の矩形を、白に近い背景へ 1 枚だけ置く。
///
/// **矩形にするのは `level_rotation` が測れる形だからである。** 丸いものでは
/// どの角度でも外接矩形の面積が変わらず、測れないほうの枝へ落ちる
/// （そちらは `disc_scene` が用意する）。
/// `the_reported_level_rotation_actually_levels_the_subject` と同じ作りで、
/// あちらは `info` → `rotate` の 2 本で閉じた往復を、ここでは `cutout` 1 本で閉じる
fn tilted_scene(deg: f64) -> image::RgbaImage {
    let (w, h) = (400u32, 400u32);
    let mut scene = image::RgbaImage::from_pixel(w, h, image::Rgba([250, 250, 249, 255]));
    let (sin, cos) = deg.to_radians().sin_cos();
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (f64::from(x) - 200.0, f64::from(y) - 200.0);
            let (u, v) = (dx * cos + dy * sin, -dx * sin + dy * cos);
            if u.abs() <= 130.0 && v.abs() <= 55.0 {
                scene.put_pixel(x, y, image::Rgba([40, 40, 45, 255]));
            }
        }
    }
    scene
}

/// 円盤 1 枚。**`confidence` は high だが `level_rotation` は測れない。**
///
/// `subject.rs` の `a_disc_has_no_level_rotation` と同じ形を画像にしたもので、
/// 「信用はできるが角度が無い」という 3 つ目の枝をここだけが踏む
fn disc_scene() -> image::RgbaImage {
    let (w, h) = (400u32, 400u32);
    image::RgbaImage::from_fn(w, h, |x, y| {
        let d = (f64::from(x) - 200.0).hypot(f64::from(y) - 200.0);
        if d <= 130.0 {
            image::Rgba([40, 40, 45, 255])
        } else {
            image::Rgba([250, 250, 249, 255])
        }
    })
}

/// 半径 70px の円盤。**`level_rotation` は `45.0` 度を `high` で返す。**
///
/// `disc_scene`（半径 130px）と同じただの円なのに、こちらは `None` へ落ちない。
/// ラスタライズした輪郭には量子化の凹凸が残り、その凹凸が作る外接矩形面積の
/// 振れ幅が `TILT_AMBIGUOUS`（2%）を抜けてしまう。半径を 60 から 170 まで 5px
/// 刻みで振ると、`Some` を返したのは 60 / 65 / 70（いずれも **45.0 度**）と
/// 85（0.0 度）の 4 つだった。
///
/// **「丸いものは必ず `None` になる」は成り立たない。** 円を止めているのは
/// 面積の曖昧さではなく、量子化の運である。形の門がここを引き受ける
/// （充填率は 0.798 で、円の上限 π/4≈0.785 のすぐ上）
fn measurable_disc_scene() -> image::RgbaImage {
    let (w, h) = (400u32, 400u32);
    image::RgbaImage::from_fn(w, h, |x, y| {
        let d = (f64::from(x) - 200.0).hypot(f64::from(y) - 200.0);
        if d <= 70.0 {
            image::Rgba([40, 40, 45, 255])
        } else {
            image::Rgba([250, 250, 249, 255])
        }
    })
}

/// `deg` だけ倒した「取っ手つきの円」（フライパン）。円 1 枚＋右へ伸びる細い帯。
///
/// **`level_rotation` が測れてしまうのに、その値が物の向きを語らない形である。**
/// 円だけなら `TILT_AMBIGUOUS` が止めるが、取っ手が 1 本生えるだけで面積に
/// 振れ幅が生まれて門を抜ける。それでいて最小外接矩形の位置は取っ手と円の
/// 接し方——つまり輪郭の量子化——で決まるので、答えは形の向きと無関係に跳ぶ。
/// 実測では真値 0 度に対して **-21.8 度**、10 度に対して **-31.8 度**を
/// どちらも `confidence: high` で返す。
///
/// 帯の長さを円の半径より大きく取ってあるのは、取っ手を短くすると凸包が円に
/// 呑まれて `TILT_AMBIGUOUS` 側へ落ち、**この欠陥を踏まなくなる**ためである
fn handled_disc_scene(deg: f64) -> image::RgbaImage {
    let (w, h) = (400u32, 400u32);
    let (sin, cos) = deg.to_radians().sin_cos();
    image::RgbaImage::from_fn(w, h, |x, y| {
        let (dx, dy) = (f64::from(x) - 200.0, f64::from(y) - 200.0);
        // 形の重心ではなく外接矩形の中心を画面中央へ置く（+64 がそのずらし）
        let (u, v) = (dx * cos + dy * sin + 64.0, -dx * sin + dy * cos);
        let disc = u.hypot(v) <= 90.0;
        let handle = (86.0..=218.0).contains(&u) && v.abs() <= 11.0;
        if disc || handle {
            image::Rgba([40, 40, 45, 255])
        } else {
            image::Rgba([250, 250, 249, 255])
        }
    })
}

/// `deg` だけ倒した角丸長方形。`tilted_scene` と同じ寸法で四隅だけを落とす。
///
/// **角を丸めても矩形は矩形である**ことを言うためにある。形の門は「凸包が
/// 最小外接矩形をどれだけ埋めるか」で測るので、四隅を半径 24px で落とすと
/// 充填率はその面積ぶんだけ下がる（1.000 → 0.98 付近）。門がそこで止まると、
/// 携帯・本・箱という EC でいちばんありふれた主体が回らなくなる
fn rounded_tilted_scene(deg: f64) -> image::RgbaImage {
    let (w, h) = (400u32, 400u32);
    let (sin, cos) = deg.to_radians().sin_cos();
    let (half_w, half_h, radius) = (130.0f64, 55.0f64, 24.0f64);
    image::RgbaImage::from_fn(w, h, |x, y| {
        let (dx, dy) = (f64::from(x) - 200.0, f64::from(y) - 200.0);
        let (u, v) = (dx * cos + dy * sin, -dx * sin + dy * cos);
        let qx = (u.abs() - (half_w - radius)).max(0.0);
        let qy = (v.abs() - (half_h - radius)).max(0.0);
        if u.abs() <= half_w && v.abs() <= half_h && qx.hypot(qy) <= radius {
            image::Rgba([40, 40, 45, 255])
        } else {
            image::Rgba([250, 250, 249, 255])
        }
    })
}

/// まとまった塊 1 つと、その周りに散った雑音。**`confidence` が low になる。**
///
/// `subject.rs` の `scattered_noise_is_reported_with_low_confidence` と同じく
/// **捕捉率で落とす**（`not_one_blob`）。点だけを撒くと最大の塊が 1 点まで
/// 痩せて「塊がそもそも小さい」が先に立ち、切り抜きの結果も全面透過という
/// 縮退した絵になる——それでは「回さなかったこと」をバイト列で確かめる意味が薄い。
/// 塊を 1 つ置いてあるのは、**切り抜きに中身がある状態**で門を通すためである
fn scattered_noise_scene() -> image::RgbaImage {
    let mut img = image::RgbaImage::from_pixel(200, 200, image::Rgba([250, 250, 248, 255]));
    for y in 20..84u32 {
        for x in 20..84u32 {
            img.put_pixel(x, y, image::Rgba([30, 30, 30, 255]));
        }
    }
    // 塊から離して 8px 角を撒く。間隔 12px なので互いに繋がらない
    for gy in 0..9u32 {
        for gx in 0..5u32 {
            let (bx, by) = (96 + gx * 20, 16 + gy * 20);
            for y in by..by + 8 {
                for x in bx..bx + 8 {
                    img.put_pixel(x, y, image::Rgba([30, 30, 30, 255]));
                }
            }
        }
    }
    img
}

/// `cutout` を 1 本走らせて結果 JSON を返す。失敗したら stderr ごと落とす。
fn cutout_json(input: &Path, output: &Path, extra: &[&str]) -> Value {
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
        "{extra:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    json_stdout(&out)
}

/// 結果 JSON から `ROTATE_AUTO_SKIPPED` だけを抜く。
fn rotate_auto_skips(v: &Value) -> Vec<Value> {
    v["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|w| w["code"] == "ROTATE_AUTO_SKIPPED")
        .collect()
}

/// 受け入れ基準 (a)。`--rotate auto` が実際に水平を出す。
///
/// **書いた画像へもう一度 `info` を掛けて測り直す。** 角度を返しただけでは
/// 「符号が逆でも値はある」を捕まえられない——`--rotate` にそのまま渡せる値を
/// そのまま渡す実装なので、符号を取り違えれば傾きは倍になって現れる。
/// 許容は 0.5 度で、これは `level_rotation` の分解能そのものである
/// （§7.5 の Phase 23 が定める基準）。
///
/// `--flatten` を付けるのは、測り直す側が**背景を持った画像**を要るためである。
/// 透過のまま書くと外周は RGB が 0 の黒になり、濃色の主体との色差が消える
#[test]
fn cutout_rotate_auto_levels_the_subject() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "tilted.png", &tilted_scene(5.0));
    let output = dir.path().join("level.png");

    let v = cutout_json(&input, &output, &["--rotate", "auto", "--flatten"]);
    assert!(
        rotate_auto_skips(&v).is_empty(),
        "測れているのに飛ばしている: {v}"
    );
    assert!(
        v.get("rotate").is_some(),
        "回した実行なのに rotate ブロックが無い: {v}"
    );
    // 受け入れ基準 (f)。指定値は `"auto"` を名乗る。効いた角度は rotate ブロック
    assert_eq!(v["settings"]["rotate"], "auto", "{v}");

    let after = json_stdout(
        &kiri()
            .args(["info", output.to_str().unwrap(), "--json"])
            .output()
            .unwrap(),
    );
    let left = after["subject"]["level_rotation"]
        .as_f64()
        .unwrap_or_else(|| panic!("水平出しした画像の傾きが測れない: {after}"));
    assert!(
        left.abs() <= 0.5,
        "--rotate auto の後もまだ {left} 度傾いていると言う（許容 0.5）"
    );
}

/// 受け入れ基準 (b)。**信用できない見立てでは 1 画素も動かさない。**
///
/// `--rotate 0` の出力とバイト列が一致することまで見る。「角度 0 を適用した」と
/// 「回していない」が同じ結果になるのは当然だが、auto の門が黙って別の角度を
/// 選んでいれば 1 バイトも一致しない。`reason` を機械可読にしてあるのは、
/// **どの条件で落ちたかで次の一手が変わる**ためである（low なら `--bbox`、
/// 測れないなら角度を自分で決めるしかない）
#[test]
fn cutout_rotate_auto_does_not_turn_what_it_cannot_trust() {
    let dir = fixture_dir();
    for (name, scene, reason) in [
        ("noise", scattered_noise_scene(), "low_confidence"),
        ("disc", disc_scene(), "not_measurable"),
    ] {
        let input = write_png(dir.path(), &format!("{name}.png"), &scene);
        let auto = dir.path().join(format!("{name}_auto.png"));
        let zero = dir.path().join(format!("{name}_zero.png"));

        let a = cutout_json(&input, &auto, &["--rotate", "auto"]);
        let z = cutout_json(&input, &zero, &["--rotate", "0"]);
        assert_eq!(
            std::fs::read(&auto).unwrap(),
            std::fs::read(&zero).unwrap(),
            "{name}: 適用しないと言いながら画素が動いている"
        );
        assert!(
            a.get("rotate").is_none(),
            "{name}: 回していないのに rotate ブロックが出ている: {a}"
        );

        let skipped = rotate_auto_skips(&a);
        assert_eq!(skipped.len(), 1, "{name}: 警告がちょうど 1 回でない: {a}");
        assert_eq!(skipped[0]["data"]["reason"], reason, "{name}: {a}");
        if reason == "low_confidence" {
            // 低い理由も一緒に渡す。`info` の助言と同じ分岐を書けるようにする
            assert_eq!(skipped[0]["data"]["low_reason"], "not_one_blob", "{a}");
        }
        assert!(
            rotate_auto_skips(&z).is_empty(),
            "{name}: auto を頼んでいない実行で門の警告が出ている: {z}"
        );
    }
}

/// 受け入れ基準 (b) の拡張。**取っ手が 1 本生えた円は回さない。**
///
/// **これが Phase 23 前半で見つかった欠陥の回帰テストである。** 水平に置いた
/// フライパン（真値 0 度）に対して `level_rotation` は `-21.8` 度を
/// `confidence: high` で返す。最小面積外接矩形が「物の向き」を意味するのは、
/// **その物が実際に矩形に近いときだけ**だからで、円に取っ手が付いた形では
/// 最小の位置が取っ手と円の接し方——輪郭の量子化——で決まる。形の門が無ければ
/// auto はこれを適用し、正しく置かれた商品を 21.8 度回したうえで画素を
/// 補間し直していた。
///
/// `--rotate 0` とのバイト一致まで見るのは `cutout_rotate_auto_does_not_turn_
/// what_it_cannot_trust` と同じ理由で、**門が黙って別の角度を選んでいれば
/// 1 バイトも一致しない**ためである
#[test]
fn cutout_rotate_auto_leaves_a_handled_shape_alone() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "pan.png", &handled_disc_scene(0.0));
    let auto = dir.path().join("pan_auto.png");
    let zero = dir.path().join("pan_zero.png");

    let a = cutout_json(&input, &auto, &["--rotate", "auto"]);
    let z = cutout_json(&input, &zero, &["--rotate", "0"]);
    assert_eq!(
        std::fs::read(&auto).unwrap(),
        std::fs::read(&zero).unwrap(),
        "取っ手つきの円を回している（真値は 0 度）"
    );
    assert!(
        a.get("rotate").is_none(),
        "回していないのに rotate ブロックが出ている: {a}"
    );
    assert!(
        rotate_auto_skips(&z).is_empty(),
        "auto を頼んでいない実行で門の警告が出ている: {z}"
    );

    let skipped = rotate_auto_skips(&a);
    assert_eq!(skipped.len(), 1, "警告がちょうど 1 回でない: {a}");
    let data = &skipped[0]["data"];
    assert_eq!(data["reason"], "not_rectangular", "{a}");

    // **測った値としきい値の両方を渡す。** 「あと少しだった」と「全く違う」を
    // 受け手が分けられなければ、次の一手（--bbox で主体を教え直すのか、
    // 角度を自分で決めるのか）を選べない
    let fill = data["level_fill_ratio"]
        .as_f64()
        .unwrap_or_else(|| panic!("充填率を渡していない: {a}"));
    let min = data["min_fill_ratio"]
        .as_f64()
        .unwrap_or_else(|| panic!("しきい値を渡していない: {a}"));
    assert!(
        fill < min,
        "充填率 {fill} がしきい値 {min} を下回っていない"
    );
    assert!(
        fill < 0.85,
        "取っ手つきの円の充填率が {fill}（0.85 未満のはず）"
    );
}

/// 受け入れ基準 (b) の拡張。**形の門が効きすぎていないこと。**
///
/// 長方形と角丸長方形を 7.5 度倒す。どちらも今までどおり門を通り、水平が出る
/// ——`cutout_rotate_auto_levels_the_subject` と同じ往復（書いた画像へもう一度
/// `info` を掛けて測り直す）で見る。**角丸を並べてあるのが要点で**、四隅を
/// 落とすと充填率はその面積ぶん下がる（1.000 → 0.98 付近）。門をそこまで
/// 上げると携帯・本・箱が回らなくなるので、0.85 がその上側にどれだけ
/// 余裕を持っているかをここで固定する
#[test]
fn cutout_rotate_auto_still_levels_a_boxy_product() {
    let dir = fixture_dir();
    for (name, scene) in [
        ("sharp", tilted_scene(7.5)),
        ("rounded", rounded_tilted_scene(7.5)),
    ] {
        let input = write_png(dir.path(), &format!("{name}.png"), &scene);
        let output = dir.path().join(format!("{name}_level.png"));

        let v = cutout_json(&input, &output, &["--rotate", "auto", "--flatten"]);
        assert!(
            rotate_auto_skips(&v).is_empty(),
            "{name}: 矩形に近い形なのに形の門で止めている: {v}"
        );
        assert!(
            v.get("rotate").is_some(),
            "{name}: 回した実行なのに rotate ブロックが無い: {v}"
        );

        let after = json_stdout(
            &kiri()
                .args(["info", output.to_str().unwrap(), "--json"])
                .output()
                .unwrap(),
        );
        let left = after["subject"]["level_rotation"]
            .as_f64()
            .unwrap_or_else(|| panic!("{name}: 水平出しした画像の傾きが測れない: {after}"));
        assert!(
            left.abs() <= 0.5,
            "{name}: --rotate auto の後もまだ {left} 度傾いていると言う（許容 0.5）"
        );
    }
}

/// 受け入れ基準 (b) の拡張。**門の値そのものを `kiri info` で見る。**
///
/// 警告の `data` 越しではなく `subject` の項目として読めることを固定する。
/// `level_rotation` を採るかどうかの判断は `cutout` の外でも要る——`info` を
/// 見て `kiri rotate --angle` を叩く経路には auto が無いので、**そちらの
/// 受け手は自分でこの値を見るしかない。**
///
/// 並べる 3 枚は較正の谷の両側である。矩形は 0.9 以上、円と取っ手つきは
/// 0.85 未満。円に `measurable_disc_scene`（半径 70px）を使うのは、
/// `disc_scene`（半径 130px）だと `level_rotation` が `None` になって
/// **充填率も `null` になる**ためで、それでは「丸いものを止めた」ことの証拠に
/// ならない。ここで要るのは**角度を答えてしまう円**——半径 70px の円は
/// `45.0` 度を `high` で名乗る——である
#[test]
fn the_shape_gate_separates_what_the_rectangle_describes() {
    let dir = fixture_dir();
    let fill_of = |name: &str, scene: &image::RgbaImage| -> f64 {
        let input = write_png(dir.path(), &format!("{name}.png"), scene);
        let v = json_stdout(
            &kiri()
                .args(["info", input.to_str().unwrap(), "--json"])
                .output()
                .unwrap(),
        );
        assert_eq!(v["subject"]["confidence"], "high", "{name}: {v}");
        assert!(
            !v["subject"]["level_rotation"].is_null(),
            "{name}: 角度が測れていない標本では形の門を語れない: {v}"
        );
        v["subject"]["level_fill_ratio"]
            .as_f64()
            .unwrap_or_else(|| panic!("{name}: level_fill_ratio が無い: {v}"))
    };

    let boxy = fill_of("gate_rect", &tilted_scene(7.5));
    let round = fill_of("gate_disc", &measurable_disc_scene());
    let handled = fill_of("gate_pan", &handled_disc_scene(0.0));

    assert!(boxy >= 0.9, "矩形の充填率が {boxy}（0.9 以上のはず）");
    // 円の上限は π/4≈0.785 である。量子化の凹凸で数 % 上下しうるので 0.85 と
    // 比べる——**谷の中央であって、円の実測値への当てはめではない**
    assert!(round < 0.85, "円の充填率が {round}（0.85 未満のはず）");
    assert!(
        handled < 0.85,
        "取っ手つきの充填率が {handled}（0.85 未満のはず）"
    );
    assert!(
        handled < round,
        "取っ手つき {handled} は円 {round} より低いはず（四隅が空く）"
    );
}

/// 受け入れ基準 (c)。**`--rotate` を渡さない実行は auto の門を 1 度も通らない。**
///
/// バイト列も結果 JSON も `--rotate 0` と同じところへ着く。既存の決定性 /
/// md5 のテストを 1 本も書き換えずに通すことが第一の証拠で、この 1 本は
/// 「`settings.rotate` が数値のままであること」——union にしたせいで
/// 指定しなかった実行の JSON が動いていないこと——まで固定する
#[test]
fn a_run_without_a_rotation_never_mentions_the_auto_gate() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "tilted.png", &tilted_scene(5.0));
    let silent = dir.path().join("silent.png");
    let zero = dir.path().join("zero.png");

    let a = cutout_json(&input, &silent, &[]);
    let z = cutout_json(&input, &zero, &["--rotate", "0"]);

    assert_eq!(
        std::fs::read(&silent).unwrap(),
        std::fs::read(&zero).unwrap(),
        "--rotate を渡さない実行のバイト列が動いた"
    );
    assert_eq!(a["settings"]["rotate"], 0.0, "{a}");
    assert_eq!(z["settings"]["rotate"], 0.0, "{z}");
    assert!(a.get("rotate").is_none(), "{a}");
    assert!(rotate_auto_skips(&a).is_empty(), "{a}");
}

/// 受け入れ基準 (d)。同じ入力からは毎回同じ角度が出る。
///
/// 測る側（`level_rotation`）は凸包の辺を舐めて最小を採る——**ほぼ同じ面積の
/// 最小が 2 つある形では入力の微差で答えが跳ぶ**ことを `subject.rs` が明記して
/// いるので、同じ入力に対して跳ばないことはここで固定しておく
#[test]
fn cutout_rotate_auto_is_deterministic() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "tilted.png", &tilted_scene(12.0));

    let angles: Vec<Value> = (0..3)
        .map(|i| {
            let output = dir.path().join(format!("out{i}.png"));
            cutout_json(&input, &output, &["--rotate", "auto"])["rotate"]["angle"].clone()
        })
        .collect();
    assert_eq!(angles[0], angles[1], "{angles:?}");
    assert_eq!(angles[1], angles[2], "{angles:?}");
    assert!(!angles[0].is_null(), "12 度傾けた主体が回っていない");
}

/// 受け入れ基準 (f)。**`auto` の綴りは契約として配られる。**
///
/// `--rotate` は自由な数値も取るので `PossibleValuesParser` では作れないが、
/// `accepts` が空のままだと**綴りを外したときに code 無しの exit 2 で落ちる
/// 項目の候補を、呼ぶ前に知る手段が無くなる**（`profile_parser` のコメントが
/// 明記している事情）。ヘルプと `kiri schema` の両方に載ることをここで固定する
#[test]
fn the_rotate_option_publishes_auto_as_a_choice() {
    let v = schema_json();
    let rotate = v["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "cutout")
        .expect("cutout が schema に無い")["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == "--rotate")
        .expect("--rotate が schema に無い")
        .clone();

    let accepts: Vec<&str> = rotate["accepts"]
        .as_array()
        .unwrap_or_else(|| panic!("--rotate が accepts を持たない: {rotate}"))
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert!(accepts.contains(&"auto"), "{rotate}");

    let detail = rotate["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("auto"),
        "長いヘルプが auto を語らない: {detail}"
    );
    // 分解能と適用条件は**指定の前に知っていないと選びようがない**
    assert!(detail.contains("0.5"), "分解能の注意が無い: {detail}");
    assert!(detail.contains("high"), "適用条件が無い: {detail}");

    let help =
        String::from_utf8(kiri().args(["cutout", "--help"]).output().unwrap().stdout).unwrap();
    assert!(help.contains("auto"), "--help が auto を配っていない");
}

/// 読めない `--rotate` は clap が断る。**code は伴わない**（`--max-bytes` と同じ）。
#[test]
fn a_malformed_rotation_on_the_command_line_is_refused_by_the_parser() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "a.png", &disc_scene());
    for written in ["ななめ", "AUTO", "nan", "inf"] {
        let out = kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                dir.path().join("x.png").to_str().unwrap(),
                "--rotate",
                written,
                "--json",
            ])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "--rotate {written}");
        assert!(out.stdout.is_empty(), "--rotate {written} で stdout が出た");
    }
}

/// spec からも同じ角度を書ける。**CLI と同じ 1 本の経路を通る。**
#[test]
fn the_batch_spec_accepts_a_rotation() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 140,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    let spec = write_spec(
        dir.path(),
        r#"{"defaults":{"format":"png"},
            "items":[{"input":"a.png","output":"out/a.png","rotate":90},
                     {"input":"a.png","output":"out/b.png","rotate":-90}]}"#,
    );

    let out = run_batch(&spec, &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    assert_eq!(v["succeeded"], 2);
    assert_eq!(v["results"][0]["result"]["rotate"]["angle"], 90.0);
    // 負値は反時計回り。CLI と同じ正規化を通る
    assert_eq!(v["results"][1]["result"]["rotate"]["angle"], 270.0);
    assert_eq!(v["results"][0]["result"]["outputs"][0]["width"], 140);
}

/// 有限でない角度は spec へ書けない。**CLI の `finite` と同じ関門である。**
///
/// JSON に nan は書けず、桁が溢れた指数は JSON の段で断られる。`angle` の
/// `is_finite` は（`offset` と同じく）そこを抜けてきた場合の受け皿として
/// 残してある——spec を組み立てる経路が増えたときに黙って通らないように。
#[test]
fn the_batch_spec_rejects_an_angle_that_is_not_finite() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    let spec = write_spec(
        dir.path(),
        r#"{"items":[{"input":"a.png","output":"out.png","rotate":1e999}]}"#,
    );

    let out = run_batch(&spec, &[]);
    assert!(!out.status.success());
    assert_eq!(json_stdout(&out)["error"]["code"], "SPEC_INVALID_JSON");
}

/// 文字列で書いた角度も CLI と同じに読む。
///
/// **`max_bytes` とまったく同じ事情である。** エージェントが書く JSON には
/// `90` と `"90"` の両方が現れ、片方を断ると CLI では通る書き方が spec でだけ
/// 通らない道具になる。`auto` を受けるために型を `Value` へ広げた以上、
/// 数値の綴りも CLI と同じ `finite` が読む（Phase 23 で挙動を変えた点）
#[test]
fn the_batch_spec_reads_an_angle_written_as_a_string() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 140,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    let spec = write_spec(
        dir.path(),
        r#"{"items":[{"input":"a.png","output":"out.png","rotate":"90"}]}"#,
    );

    let out = run_batch(&spec, &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        json_stdout(&out)["results"][0]["result"]["rotate"]["angle"],
        90.0
    );
}

/// 受け入れ基準 (e)。spec でも `"auto"` と数値の両方が通る。
///
/// **CLI と同じパーサ（`cli::parse_rotate`）を通す。** 別に書くと、`auto` の
/// 綴りが片方でだけ通る／通らないが起きる
#[test]
fn the_batch_spec_accepts_auto_and_a_number_for_the_rotation() {
    let dir = fixture_dir();
    write_png(dir.path(), "tilted.png", &tilted_scene(5.0));
    let spec = write_spec(
        dir.path(),
        r#"{"defaults":{"format":"png"},
            "items":[{"input":"tilted.png","output":"out/a.png","rotate":"auto"},
                     {"input":"tilted.png","output":"out/b.png","rotate":12.5}]}"#,
    );

    let out = run_batch(&spec, &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    assert_eq!(v["succeeded"], 2, "{v}");
    assert_eq!(
        v["results"][0]["result"]["settings"]["rotate"], "auto",
        "{v}"
    );
    // 5 度傾けた主体なので、auto は 355 付近（時計回りへ -5）を選ぶ
    let auto = v["results"][0]["result"]["rotate"]["angle"]
        .as_f64()
        .unwrap_or_else(|| panic!("auto が何も回していない: {v}"));
    assert!((auto - 355.0).abs() < 1.5, "auto が {auto} 度を選んだ: {v}");
    assert_eq!(v["results"][1]["result"]["settings"]["rotate"], 12.5, "{v}");
    assert_eq!(v["results"][1]["result"]["rotate"]["angle"], 12.5, "{v}");
}

/// 受け入れ基準 (e)。読めない角度は `INVALID_ROTATE` でその項目だけを落とす。
///
/// **黙って 0 度へ落とさない。** 水平出しを頼んだつもりの項目が回らないまま
/// 数百点に混ざると、気づけるのは目で見たときになる。`INVALID_MAX_BYTES` /
/// `INVALID_FAIL_ON` と同じ扱いで、batch は 1 件の失敗で全体を止めないので
/// 終了コードは処理失敗の 4 になる
#[test]
fn a_malformed_rotation_in_a_spec_is_refused_with_a_code() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 140,
        ..Default::default()
    });
    write_png(dir.path(), "a.png", &img);
    let spec = write_spec(
        dir.path(),
        r#"{"defaults":{"format":"png"},
            "items":[{"input":"a.png","output":"out/a.png","rotate":90},
                     {"input":"a.png","output":"out/b.png","rotate":"ななめ"},
                     {"input":"a.png","output":"out/c.png","rotate":"auto"}]}"#,
    );

    let out = run_batch(&spec, &[]);
    assert_eq!(out.status.code(), Some(4));
    let v = json_stdout(&out);
    assert_eq!(v["failed"], 1, "{v}");
    assert_eq!(v["succeeded"], 2, "落ちた項目が伝播している: {v}");
    assert_eq!(v["results"][1]["error"]["code"], "INVALID_ROTATE", "{v}");
    assert_eq!(v["results"][0]["result"]["rotate"]["angle"], 90.0, "{v}");
}

/// 読めない角度は他の綴りでも同じ code で落ちる。
#[test]
fn every_unreadable_rotation_in_a_spec_lands_on_the_same_code() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 60,
        height: 60,
        ..Default::default()
    });
    write_jpeg(dir.path(), "p.jpg", &img);

    for written in [
        "\"\"",
        "\"AUTO\"",
        "\"auto \"",
        "\"nan\"",
        "\"inf\"",
        "true",
        "[90]",
    ] {
        let spec = write_spec(
            dir.path(),
            &format!(
                r#"{{"items":[{{"input":"p.jpg","output":"out/x.png","rotate":{written}}}]}}"#
            ),
        );
        let out = run_batch(&spec, &[]);
        assert_eq!(out.status.code(), Some(4), "rotate:{written}");
        let v = json_stdout(&out);
        assert_eq!(
            v["results"][0]["error"]["code"], "INVALID_ROTATE",
            "rotate:{written}"
        );
    }
}

/// 影の換算基準は**回した後の長辺**である。
///
/// 任意角で回すと外接矩形は必ず元より大きくなる（45 度なら約 1.41 倍）。
/// そこを元画像の長辺で換算すると、回した実行でだけ影が小さく出る。
#[test]
fn the_shadow_scales_against_the_rotated_long_side() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 240,
        height: 160,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let dy = |extra: &[&str], name: &str| -> f64 {
        let output = dir.path().join(name);
        let mut args = vec![
            "cutout",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--shadow",
            "synth",
            "--shadow-offset",
            "0,400",
            "--json",
        ];
        args.extend_from_slice(extra);
        let out = kiri().args(&args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)["shadow"]["offset"][1].as_f64().unwrap()
    };

    // 回さなければ元画像の長辺 240 が基準（400 * 0.240 = 96）
    let flat = dy(&[], "flat.png");
    assert_eq!(flat, 96.0);

    // 45 度回すと外接矩形は 283x283 になり、基準もそちらへ移る
    let turned = dy(&["--rotate", "45"], "turned.png");
    assert!(
        turned > flat,
        "回した後の長辺で換算していない: {turned} vs {flat}"
    );
}

/// キャンバスへ載せる範囲の定義は**回転の有無で変わらない**。
///
/// 透過つき PNG を入力にすると、マスクは立っているのに画素は透明という
/// 画素が出る（`apply_alpha` は元画像の透過と小さいほうを採る）。マスクと
/// アルファで定義を分けていると、同じ画像が `--rotate 0` と `--rotate 90` で
/// 違う切り詰め方をされる。
#[test]
fn the_canvas_trims_by_the_same_rule_with_and_without_a_rotation() {
    let dir = fixture_dir();
    // 外周を透明にした入力。マスクは立ちうるが、見えない余白である
    let mut img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        ..Default::default()
    });
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        if x < 20 || y < 20 || x >= 180 || y >= 180 {
            pixel[3] = 0;
        }
    }
    let input = write_png(dir.path(), "in.png", &img);

    let content = |angle: &str, name: &str| -> (u64, u64) {
        let output = dir.path().join(name);
        let out = kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--canvas",
                "400x400",
                "--rotate",
                angle,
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
        (
            v["canvas"]["content"][0].as_u64().unwrap(),
            v["canvas"]["content"][1].as_u64().unwrap(),
        )
    };

    let (w, h) = content("0", "flat.png");
    let (rw, rh) = content("90", "turned.png");
    assert_eq!(
        (rw, rh),
        (h, w),
        "90 度回しただけで、載せた中身の縦横が入れ替わる以上の差が出ている"
    );
}

/// **主体の判定は `--border` に依らない。**
///
/// `--border` は背景色の推定範囲を決める値であって、主体の較正のための値では
/// ない。しかし帯が変われば外周 ΔE の分布——`far` のしきい値そのもの——も
/// 変わるので、放っておくと較正が `--border` にぶら下がる。実際、上限を置く
/// 前は合成の「画面外へ抜ける大きな物体」と実写 IMG_0238 が `--border 110`
/// で low → high（どちらも誤り）へ裏返っていた。
///
/// 較正の 11 点すべてで、帯を 2 から 400 まで振っても判定が動かないことを
/// 固定する。**数値ではなく判定を見る**——`area_ratio` などは帯とともに
/// 多少動いてよく、動いてはいけないのは「この矩形に従ってよいか」の答えである。
#[test]
fn the_subject_verdict_does_not_follow_the_border() {
    for (name, image, want_high) in common::subject_scenes() {
        let dir = fixture_dir();
        let input = write_png(dir.path(), "s.png", &image);
        for border in ["2", "8", "32", "110", "400"] {
            let v = json_stdout(
                &kiri()
                    .args([
                        "info",
                        input.to_str().unwrap(),
                        "--border",
                        border,
                        "--json",
                    ])
                    .output()
                    .unwrap(),
            );
            let got = v["subject"]["confidence"].as_str().unwrap_or("null");
            assert_eq!(
                got,
                if want_high { "high" } else { "low" },
                "{name}: --border {border} で判定が裏返った（{v}）"
            );
        }
    }
}

/// 上限が効いたときは、測った帯を `subject.border` が名乗ること。
///
/// **黙って別の帯で測らない。** `settings.border` と食い違う理由が JSON から
/// 読めなければ、エージェントには「指定が効いていない」としか見えない。
#[test]
fn the_subject_reports_the_band_it_measured() {
    let dir = fixture_dir();
    let (_, image, _) = common::subject_scenes()
        .into_iter()
        .next()
        .expect("較正シーンがある");
    let (w, h) = (image.width(), image.height());
    let input = write_png(dir.path(), "s.png", &image);
    let cap = ((f64::from(w.min(h)) * 0.03).round() as u32).max(2);

    for (given, want) in [(2u32, 2u32), (cap, cap), (cap * 4, cap)] {
        let v = json_stdout(
            &kiri()
                .args([
                    "info",
                    input.to_str().unwrap(),
                    "--border",
                    &given.to_string(),
                    "--json",
                ])
                .output()
                .unwrap(),
        );
        assert_eq!(
            v["subject"]["border"].as_u64().unwrap(),
            u64::from(want),
            "--border {given} で subject.border が {want} でない: {v}"
        );
        // `info` の JSON には `settings` が無い（切り抜きの設定を持たない）ので、
        // 食い違いは `subject.border` と渡した値を並べて読む
    }
}
