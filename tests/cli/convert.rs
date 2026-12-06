//! convert

use super::resize_rotate::png_chunk_kinds;
use super::webp::webp_chunk_kinds;
use super::*;

#[test]
fn convert_writes_each_supported_format() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 120,
        height: 120,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    for (name, format) in [
        ("out.avif", "avif"),
        ("out.png", "png"),
        ("out.jpg", "jpeg"),
        ("out.webp", "webp"),
    ] {
        let output = dir.path().join(name);
        let out = kiri()
            .args([
                "convert",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        let v = json_stdout(&out);
        assert_eq!(v["outputs"][0]["format"], format);
        assert_eq!(v["outputs"][0]["width"], 120);
        assert!(v["outputs"][0]["bytes"].as_u64().unwrap() > 0);
        assert!(output.exists(), "{name} が作られていない");
    }
}

#[test]
fn convert_refuses_to_overwrite_without_force() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 60,
        height: 60,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");
    std::fs::write(&output, b"existing").unwrap();

    let out = kiri()
        .args([
            "convert",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2));
    let v = json_stdout(&out);
    assert_eq!(v["error"]["code"], "OUTPUT_EXISTS");
    assert!(v["error"]["hint"].as_str().unwrap().contains("--force"));
    // 既存ファイルが壊されていないこと
    assert_eq!(std::fs::read(&output).unwrap(), b"existing");
}

#[test]
fn convert_overwrites_with_force() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 60,
        height: 60,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);
    let output = dir.path().join("out.png");
    std::fs::write(&output, b"existing").unwrap();

    let out = kiri()
        .args([
            "convert",
            input.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--force",
            "--json",
        ])
        .output()
        .unwrap();

    assert!(out.status.success());
    assert_ne!(std::fs::read(&output).unwrap(), b"existing");
}

#[test]
fn converting_transparency_to_jpeg_warns_about_compositing() {
    let dir = fixture_dir();
    let input = write_png(dir.path(), "cut.png", &transparent_product(100, 100));
    let output = dir.path().join("flat.jpg");

    let out = kiri()
        .args([
            "convert",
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
        has_warning(&v, "ALPHA_FLATTENED"),
        "透過が失われる旨の警告がない: {:?}",
        warning_codes(&v)
    );
}

#[test]
fn convert_is_deterministic() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 100,
        height: 100,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let encode = |name: &str| -> Vec<u8> {
        let output = dir.path().join(name);
        let out = kiri()
            .args([
                "convert",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        std::fs::read(&output).unwrap()
    };

    assert_eq!(
        encode("a.avif"),
        encode("b.avif"),
        "同じ入力から同じ AVIF が出ていない"
    );
}

/// JPEG の SOS より前のセグメントを (マーカー, ペイロード) で並べる。
fn jpeg_segments(bytes: &[u8]) -> Vec<(u8, &[u8])> {
    assert_eq!(&bytes[..2], &[0xFF, 0xD8], "JPEG ではない");
    let mut out = Vec::new();
    let mut i = 2;
    loop {
        // 区切りを確かめずに長さで歩くと、1 度読み違えただけで以降のセグメントを
        // 黙って取り違える。数え上げの検査が偽りの緑になる
        assert_eq!(bytes[i], 0xFF, "{i} にマーカーが無い");
        let marker = bytes[i + 1];
        let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        out.push((marker, &bytes[i + 4..i + 2 + len]));
        if marker == 0xDA {
            return out;
        }
        i += 2 + len;
    }
}

/// ICC を運ぶ APP2 の数。
fn jpeg_icc_segments(bytes: &[u8]) -> usize {
    jpeg_segments(bytes)
        .iter()
        .filter(|(m, p)| *m == 0xE2 && p.starts_with(b"ICC_PROFILE\0"))
        .count()
}

/// 歩く途中で区切りが `0xFF` でなければ止まる。長さを信じて進むだけだと、
/// 壊れた並びでも何かしらのセグメント列を返してしまう
#[test]
#[should_panic(expected = "マーカーが無い")]
fn jpeg_segments_refuses_a_misaligned_marker() {
    // SOI の次が 0x00 で始まる。長さどおりに歩けば SOS まで「読めて」しまう
    let bytes = [
        0xFF, 0xD8, 0x00, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xDA, 0x00, 0x02,
    ];
    jpeg_segments(&bytes);
}

/// 書いた出力を kiri 自身に戻すと sRGB と読める。
///
/// `color_space` だけでは足りない——ICC が無くても "sRGB" と答えるので、
/// 名乗りが効いていることは `color_profile` の名前で確かめる。ここが外れると
/// kiri の出力を kiri へ戻すたびに色変換が走る
#[test]
fn a_written_png_and_jpeg_name_srgb_when_read_back() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_jpeg(dir.path(), "product.jpg", &img);

    for ext in ["png", "jpg"] {
        let output = dir.path().join(format!("out.{ext}"));
        let out = kiri()
            .args([
                "convert",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{ext}");
        assert_eq!(json_stdout(&out)["outputs"][0]["icc"], "embedded", "{ext}");

        let out = kiri()
            .args(["info", output.to_str().unwrap(), "--json"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{ext}");
        let v = json_stdout(&out);
        assert_eq!(v["icc_profile"], true, "{ext}");
        assert_eq!(v["color_space"], "sRGB", "{ext}");
        assert_eq!(v["color_profile"], "sRGB IEC61966-2.1", "{ext}");
        assert_eq!(v["color_converted"], false, "{ext}");
        assert_eq!(v["warnings"], Value::Array(vec![]), "{ext}");
    }
}

/// ICC を埋めても決定性は崩れない。JPEG の決定性はこれまで 1 本も見ていなかった
#[test]
fn png_and_jpeg_outputs_are_deterministic_with_icc() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 100,
        height: 100,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    let encode = |name: &str| -> Vec<u8> {
        let output = dir.path().join(name);
        let out = kiri()
            .args([
                "convert",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--json",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{name}");
        std::fs::read(&output).unwrap()
    };

    let png = encode("a.png");
    assert_eq!(png, encode("b.png"), "同じ入力から同じ PNG が出ていない");
    assert_eq!(
        png_chunk_kinds(&png)
            .iter()
            .filter(|k| *k == b"iCCP")
            .count(),
        1
    );

    let jpeg = encode("a.jpg");
    assert_eq!(jpeg, encode("b.jpg"), "同じ入力から同じ JPEG が出ていない");
    assert_eq!(jpeg_icc_segments(&jpeg), 1);
}

/// 形式ごとの名乗りを結果が言う。`--dry-run` でも書いたときと同じ値になる
#[test]
fn outputs_report_how_they_name_the_colour() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 80,
        height: 80,
        ..Default::default()
    });
    let input = write_png(dir.path(), "in.png", &img);

    for (ext, expected) in [("png", "embedded"), ("jpg", "embedded"), ("avif", "nclx")] {
        for dry_run in [false, true] {
            let output = dir.path().join(format!("out-{dry_run}.{ext}"));
            let mut args = vec![
                "convert",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--json",
            ];
            if dry_run {
                args.push("--dry-run");
            }
            let out = kiri().args(&args).output().unwrap();
            assert!(out.status.success(), "{ext} dry_run={dry_run}");
            let v = json_stdout(&out);
            assert_eq!(v["outputs"][0]["icc"], expected, "{ext} dry_run={dry_run}");
            assert!(
                !has_warning(&v, "ICC_NOT_EMBEDDED"),
                "{ext} dry_run={dry_run}: sRGB の画素で鳴ってはいけない"
            );
            assert_eq!(output.exists(), !dry_run, "{ext}");
        }
    }
}

/// sRGB ではない ICC。kiri 自身の sRGB プロファイルの赤と緑の原色を入れ替えて作る。
///
/// 合成プロファイルの組み立て（`color::synthetic`）はライブラリの `cfg(test)` に
/// しか無く、ここからは呼べない。1 本書き起こすより、外部の検証器を通った自前の
/// sRGB をタグ表だけいじるほうが、壊れた ICC として別の分岐（`Unsupported`）へ
/// 落ちる心配が無い
pub(crate) fn swapped_primaries_icc() -> Vec<u8> {
    let mut icc = kiri::color::srgb_profile::srgb_icc().to_vec();
    let count = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    let entry = |icc: &[u8], sig: &[u8; 4]| {
        (0..count)
            .map(|k| 132 + 12 * k)
            .find(|&at| &icc[at..at + 4] == sig)
            .unwrap_or_else(|| panic!("{} のタグが無い", String::from_utf8_lossy(sig)))
    };
    let r = entry(&icc, b"rXYZ");
    let g = entry(&icc, b"gXYZ");
    // 署名はそのままに、指す先（オフセットと長さの 8 バイト）だけを入れ替える
    let r_ptr: [u8; 8] = icc[r + 4..r + 12].try_into().unwrap();
    let g_ptr: [u8; 8] = icc[g + 4..g + 12].try_into().unwrap();
    icc[r + 4..r + 12].copy_from_slice(&g_ptr);
    icc[g + 4..g + 12].copy_from_slice(&r_ptr);

    // 名乗りが sRGB のままだと、警告の文面が「sRGB を sRGB へ変換していない」と読めて
    // 紛らわしい。長さを変えるとタグの長さも直すことになるので、同じ長さで書き換える
    let from = kiri::color::srgb_profile::SRGB_PROFILE_NAME.as_bytes();
    let to = SWAPPED_PROFILE_NAME.as_bytes();
    assert_eq!(from.len(), to.len());
    let at = icc
        .windows(from.len())
        .position(|w| w == from)
        .expect("desc に名前が無い");
    icc[at..at + to.len()].copy_from_slice(to);
    icc
}

pub(crate) const SWAPPED_PROFILE_NAME: &str = "kiri: R/G swapped";

pub(crate) fn write_jpeg_with_icc(
    dir: &Path,
    name: &str,
    img: &image::RgbaImage,
    icc: Vec<u8>,
) -> PathBuf {
    use image::ImageEncoder;

    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    let mut jpeg = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90);
    encoder.set_icc_profile(icc).unwrap();
    encoder
        .write_image(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    let path = dir.join(name);
    std::fs::write(&path, jpeg).unwrap();
    path
}

/// 書いたファイルが ICC を運んでいるか。AVIF は ICC を書かないので問わない
fn file_carries_icc(path: &Path) -> Option<bool> {
    let bytes = std::fs::read(path).unwrap();
    match path.extension().and_then(|e| e.to_str()) {
        Some("png") => Some(png_chunk_kinds(&bytes).contains(b"iCCP")),
        Some("jpg") => Some(jpeg_icc_segments(&bytes) > 0),
        Some("webp") => Some(webp_chunk_kinds(&bytes).contains(b"ICCP")),
        _ => None,
    }
}

/// `--no-color-convert` で変換しなかった画素は、書いたファイルでも sRGB を名乗らない。
///
/// 単体テスト（`output.rs`）は dry-run の報告だけを見ている。報告と中身は同じ
/// `Derivation` から作られるが、**`write_image` が派生を組む段で値を取り違えても
/// 報告の側は合ったまま通る**。だからファイルの中身で確かめる。変換した側を対に
/// 置くのは、入力の ICC がそもそも読めていない（`Unsupported` で埋め込みへ倒れる）
/// 取り違えを、ここで分けるため
#[test]
fn unconverted_pixels_are_written_without_the_srgb_icc() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 80,
        height: 80,
        ..Default::default()
    });
    let input = write_jpeg_with_icc(dir.path(), "wide.jpg", &img, swapped_primaries_icc());

    for (ext, unconverted) in [
        ("png", "none"),
        ("jpg", "none"),
        ("webp", "none"),
        ("avif", "nclx"),
    ] {
        for convert in [true, false] {
            let output = dir.path().join(format!("out-{convert}.{ext}"));
            let mut args = vec![
                "convert",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--json",
            ];
            if !convert {
                args.push("--no-color-convert");
            }
            let out = kiri().args(&args).output().unwrap();
            assert!(
                out.status.success(),
                "{ext} convert={convert}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let v = json_stdout(&out);
            assert_eq!(v["color_converted"], convert, "{ext} convert={convert}");
            let named: Vec<&Value> = v["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|w| w["code"] == "ICC_NOT_EMBEDDED")
                .collect();

            if convert {
                let expected = if ext == "avif" { "nclx" } else { "embedded" };
                assert_eq!(v["outputs"][0]["icc"], expected, "{ext}");
                assert!(named.is_empty(), "{ext}: 変換した画素で鳴っている");
                assert_ne!(file_carries_icc(&output), Some(false), "{ext}");
            } else {
                assert_eq!(v["outputs"][0]["icc"], unconverted, "{ext}");
                assert_eq!(named.len(), 1, "{ext}: {:?}", warning_codes(&v));
                assert_eq!(named[0]["data"]["format"], v["outputs"][0]["format"]);
                assert_eq!(named[0]["data"]["icc"], unconverted, "{ext}");
                assert_eq!(named[0]["data"]["profile"], SWAPPED_PROFILE_NAME);
                assert_ne!(
                    file_carries_icc(&output),
                    Some(true),
                    "{ext}: 変換していない画素に sRGB の ICC を付けた"
                );
            }
        }
    }

    // batch は項目ごとの `color_convert` で同じ分かれ道を通る
    let spec = write_spec(
        dir.path(),
        r#"{"defaults":{"format":"png"},
            "items":[{"input":"wide.jpg","output":"b/kept.png","color_convert":false},
                     {"input":"wide.jpg","output":"b/converted.png"}]}"#,
    );
    let out = run_batch(&spec, &[]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_stdout(&out);
    for (i, name, icc, warned) in [
        (0, "kept.png", "none", true),
        (1, "converted.png", "embedded", false),
    ] {
        let result = &v["results"][i]["result"];
        assert_eq!(result["outputs"][0]["icc"], icc, "{name}");
        assert_eq!(has_warning(result, "ICC_NOT_EMBEDDED"), warned, "{name}");
        assert_eq!(
            file_carries_icc(&dir.path().join("b").join(name)),
            Some(!warned),
            "{name}"
        );
    }
}
