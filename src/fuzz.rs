//! 自前のパーサを壊れた入力で叩く試験（ファジングに近いもの）。
//!
//! kiri は入力のメタデータのうち 2 つを自前で読む。埋め込み ICC（`color::icc`）と、
//! lint が読む AVIF の箱（`image_io::avif_meta`）である。どちらも外から来た
//! バイト列の長さやオフセットを信じて切り出すので、境界の扱いを 1 か所でも
//! 誤れば、壊れたファイル 1 枚で panic する。
//!
//! # 何を確かめるか
//!
//! **panic しないこと**だけを見る。壊れた入力を「解釈できない」と返すか、
//! たまたま読める形として返すかは問わない——どちらも契約の内側である。
//!
//! # どう壊すか
//!
//! 正しいバイト列（kiri 自身が組んだもの）を種にして、決まった手順で壊す。
//! 乱数は種を固定した xorshift なので、**落ちた試験は何度回しても同じ入力で
//! 落ちる。** 落ちたときは何番目の入力かと、その先頭を表明の文に出す。
//!
//! - 切り詰め（あらゆる長さ。短い種では全長を舐める）
//! - 1〜8 バイトをでたらめな値に変える
//! - 4 バイト / 2 バイトの欄を「効く値」（0、1、最大、長さ ±1 など）に変える。
//!   長さとオフセットの欄を狙う——でたらめな値は大半が範囲外で、境界の
//!   1 つ手前を踏まない
//! - 区間を消す / 写して差し込む
//!
//! 件数は既定で 1 種あたり数千件にしてある。長く回すときは環境変数
//! [`KIRI_FUZZ_CASES`] で 1 種あたりの件数を上書きする。

use std::panic::{self, AssertUnwindSafe};

/// 1 種あたりの件数を上書きする環境変数（既定は各試験が決める）。
pub const KIRI_FUZZ_CASES: &str = "KIRI_FUZZ_CASES";

/// 件数。環境変数があればそちらを採る。
pub(crate) fn cases(default: usize) -> usize {
    std::env::var(KIRI_FUZZ_CASES)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// 種を固定した xorshift64*。
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Rng(seed.max(1))
    }

    pub(crate) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// `0..n`。`n == 0` なら 0。
    pub(crate) fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

/// 種 `seed` を 1 回壊した入力を返す。
pub(crate) fn mutate(seed: &[u8], rng: &mut Rng) -> Vec<u8> {
    let mut data = seed.to_vec();
    // 1〜3 回重ねる。1 回だけだと、ヘッダの検査で弾かれて奥へ届かない
    for _ in 0..1 + rng.below(3) {
        let len = data.len();
        match rng.below(6) {
            0 => data.truncate(rng.below(len + 1)),
            1 => {
                for _ in 0..1 + rng.below(8) {
                    if len > 0 {
                        let at = rng.below(len);
                        data[at] = rng.next() as u8;
                    }
                }
            }
            2 if len >= 4 => {
                let at = rng.below(len - 3);
                let value = interesting_u32(len, rng);
                data[at..at + 4].copy_from_slice(&value.to_be_bytes());
            }
            3 if len >= 2 => {
                let at = rng.below(len - 1);
                let value = interesting_u32(len, rng) as u16;
                data[at..at + 2].copy_from_slice(&value.to_be_bytes());
            }
            4 if len > 0 => {
                let at = rng.below(len);
                let end = (at + 1 + rng.below(64)).min(len);
                data.drain(at..end);
            }
            5 if len > 0 => {
                let at = rng.below(len);
                let end = (at + 1 + rng.below(64)).min(len);
                let chunk = data[at..end].to_vec();
                let to = rng.below(len + 1);
                data.splice(to..to, chunk);
            }
            _ => data.push(rng.next() as u8),
        }
    }
    data
}

/// 長さやオフセットの欄に入れると効く値。
fn interesting_u32(len: usize, rng: &mut Rng) -> u32 {
    let len = len as u32;
    let table = [
        0,
        1,
        2,
        7,
        8,
        12,
        16,
        0x7F,
        0xFF,
        0xFFFF,
        0x7FFF_FFFF,
        0x8000_0000,
        0xFFFF_FFFF,
        0xFFFF_FFFE,
        len,
        len.wrapping_sub(1),
        len.wrapping_add(1),
        len.wrapping_mul(2),
    ];
    table[rng.below(table.len())]
}

/// `check` を種ごとに `n` 件（＋短い種は全ての切り詰め）で回し、panic を集める。
///
/// **1 件目で止めない。** 落ちる入力が複数の場所にあるとき、1 つずつ直して
/// 回し直すのは遅い。最初の数件を表明の文にまとめて出す。
pub(crate) fn run(name: &str, seeds: &[Vec<u8>], n: usize, check: impl Fn(&[u8])) {
    let mut failures = Vec::new();
    let mut tried = 0usize;
    let mut attempt = |input: &[u8], label: String| {
        tried += 1;
        if panic::catch_unwind(AssertUnwindSafe(|| check(input))).is_err() {
            failures.push(format!(
                "{label}（{} バイト、先頭 {:02x?}）",
                input.len(),
                &input[..input.len().min(48)]
            ));
        }
    };
    for (s, seed) in seeds.iter().enumerate() {
        // 短い種は全ての長さで切る。境界の 1 つ手前は乱数ではまず踏まない
        if seed.len() <= 4096 {
            for cut in 0..seed.len() {
                attempt(&seed[..cut], format!("種 {s} を {cut} バイトで切ったもの"));
            }
        }
        let mut rng = Rng::new(0x6b69_7269 ^ (s as u64 + 1).wrapping_mul(0x9E37_79B9));
        for i in 0..n {
            let input = mutate(seed, &mut rng);
            attempt(&input, format!("種 {s} の {i} 件目"));
        }
    }
    assert!(
        failures.is_empty(),
        "{name}: {tried} 件中 {} 件で panic した。最初の数件: {:#?}",
        failures.len(),
        &failures[..failures.len().min(5)]
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::icc::{self, Interpretation};
    use crate::color::srgb_profile::srgb_icc;
    use crate::color::synthetic::{adobe_rgb, build, dci_p3, display_p3, romm_rgb, srgb_v2};
    use crate::image_io::save::{OutputFormat, SaveOptions, encode};
    use crate::image_io::{avif_meta, heif};
    use image::RgbaImage;

    /// 同じ手順は同じ入力を作る。落ちた入力を後から再現できることの前提。
    #[test]
    fn the_mutations_are_reproducible() {
        let seed = (0..200u8).collect::<Vec<_>>();
        let a: Vec<Vec<u8>> = {
            let mut rng = Rng::new(9);
            (0..50).map(|_| mutate(&seed, &mut rng)).collect()
        };
        let b: Vec<Vec<u8>> = {
            let mut rng = Rng::new(9);
            (0..50).map(|_| mutate(&seed, &mut rng)).collect()
        };
        assert_eq!(a, b);
        assert!(a.iter().any(|m| m != &seed), "1 件も壊れていない");
    }

    /// 埋め込み ICC の解釈。名前の読み取り・TRC・行列の全部を通す。
    ///
    /// **変換まで回す。** 解釈が通った壊れた ICC は、その後で全画素に
    /// 効かされる。曲線の表引きで panic すれば、そこで落ちる
    #[test]
    fn a_broken_icc_profile_never_panics() {
        let seeds = vec![
            srgb_icc().to_vec(),
            build(&display_p3()),
            build(&srgb_v2()),
            build(&adobe_rgb()),
            build(&dci_p3()),
            build(&romm_rgb()),
        ];
        run("icc::interpret", &seeds, cases(20_000), |bytes| {
            let icc = icc::interpret(bytes);
            if let Interpretation::Convertible(t) = icc.interpretation {
                for rgb in [[0, 0, 0], [255, 255, 255], [12, 200, 77], [255, 0, 128]] {
                    let _ = t.convert_pixel(rgb);
                }
            }
        });
    }

    fn avif(translucent: bool, w: u32, h: u32) -> Vec<u8> {
        let img = RgbaImage::from_fn(w, h, |x, y| {
            let a = if translucent && x >= w / 2 {
                (y * 9) as u8
            } else {
                255
            };
            image::Rgba([(x * 8) as u8, (y * 10) as u8, 128, a])
        });
        let opts = SaveOptions {
            format: OutputFormat::Avif,
            effort: 10,
            ..Default::default()
        };
        encode(&img, &opts).unwrap().0
    }

    /// lint が読む AVIF の箱。ftyp → meta → iinf / iloc / iprp / iref と、
    /// 主画像の AV1 のシーケンスヘッダまで降りる。
    #[test]
    fn a_broken_avif_container_never_panics() {
        let seeds = vec![avif(false, 16, 12), avif(true, 16, 12)];
        run("avif_meta::probe", &seeds, cases(20_000), |bytes| {
            let _ = avif_meta::probe(bytes);
        });
    }

    fn encoded(format: OutputFormat) -> Vec<u8> {
        let img = RgbaImage::from_fn(12, 10, |x, y| {
            image::Rgba([(x * 20) as u8, (y * 25) as u8, 90, 255])
        });
        let opts = SaveOptions {
            format,
            ..Default::default()
        };
        encode(&img, &opts).unwrap().0
    }

    /// 読み込みの入口を丸ごと通す。形式の判別・デコード・EXIF・ICC・回転まで。
    ///
    /// **自前でないデコーダ（`image` / `kamadak-exif`）も通る。** ここで落ちても
    /// kiri の外の不具合だが、利用者から見れば kiri が落ちたのと同じなので、
    /// 種を固定して見張る。落ちたときは `panic_guard` が `INTERNAL_ERROR` に
    /// 変えるので、契約（stdout は JSON）は守られる——この試験は「守られる」の
    /// 手前の「そもそも落ちない」を見る
    #[test]
    fn a_broken_input_file_never_panics_the_loader() {
        let dir = tempfile::tempdir().unwrap();
        let mut jpeg = encoded(OutputFormat::Jpeg);
        jpeg = crate::color::synthetic::embed_in_jpeg(&jpeg, &build(&display_p3()));
        let seeds = vec![
            jpeg,
            encoded(OutputFormat::Png),
            encoded(OutputFormat::WebP),
        ];
        let path = dir.path().join("input");
        run("load::load_with", &seeds, cases(1000), |bytes| {
            std::fs::write(&path, bytes).unwrap();
            let _ = crate::image_io::load::load(&path);
        });
    }

    /// HEIF 系の見分け（`ftyp` のブランド）。全ての入力の読み込みが最初に通る。
    #[test]
    fn heif_detection_never_panics_on_short_or_odd_input() {
        let seeds = vec![
            avif(false, 8, 8)[..64].to_vec(),
            b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec(),
        ];
        run("heif::detect", &seeds, cases(20_000), |bytes| {
            let _ = heif::detect(bytes);
        });
    }
}
