//! JPEG の 8x8 格子の段差。
//!
//! 格子の境（`x % 8 == r` の列と次の列のあいだ）の段差を、格子の中の段差と比べる。
//! **平らなところだけで数える**——段差の両隣の段差がどちらも `FLAT` 以下の位置に
//! 限る。織り目や商品の模様の中では境の段差も中の段差も大きく、比が 1 へ薄まる。
//! ブロックが見えるのは平らなところなので、そこだけを見る。
//!
//! **格子の位置は決め打ちしない。** EXIF の向きを当てた画像や切り詰めた画像では、
//! 格子は 8 の倍数からずれうる——横と縦で別々に。向きごとに、8 通りの余りの
//! うち段差の平均が最も大きいものを境とみなす。JPEG でない画像（どの余りも同じ）
//! では比は 1 に近くなる。
//!
//! 形式では分岐しない。PNG で渡された素材も、途中で JPEG を経ていれば格子を持つ。

use image::RgbaImage;

use super::luma::luma_of;

/// 格子の一辺。
pub const BLOCK: usize = 8;
/// 平らとみなす隣の段差の上限（輝度）。
pub const FLAT: u32 = 2;
/// 1 つの段差として数える上限（輝度）。本物のエッジに比を支配させない。
pub const DIFF_CAP: u32 = 12;
/// 比の分母（格子の中の段差の平均）の下限（輝度）。実写では 0.3 を割らない
/// （ぼかした素材で 0.29〜0.32）ので、効くのは格子の中が潰れた素材だけである。
pub const OFF_FLOOR: f64 = 0.05;

/// 1 つの向きの、余りごとの段差の和と数。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Line {
    pub sum: [u64; BLOCK],
    pub count: [u64; BLOCK],
}

impl Line {
    fn add(&mut self, o: &Line) {
        for r in 0..BLOCK {
            self.sum[r] += o.sum[r];
            self.count[r] += o.count[r];
        }
    }

    /// 段差の平均が最も大きい余り（同じなら若いほう）。標本が無ければ None。
    fn boundary(&self) -> Option<usize> {
        let mut best: Option<(usize, f64)> = None;
        for r in 0..BLOCK {
            if self.count[r] == 0 {
                continue;
            }
            let mean = self.sum[r] as f64 / self.count[r] as f64;
            if best.is_none_or(|(_, m)| mean > m) {
                best = Some((r, mean));
            }
        }
        best.map(|(r, _)| r)
    }
}

/// 横方向（列の境）と縦方向（行の境）の段差。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Residues {
    pub horizontal: Line,
    pub vertical: Line,
}

impl Residues {
    pub fn add(&mut self, o: &Residues) {
        self.horizontal.add(&o.horizontal);
        self.vertical.add(&o.vertical);
    }

    /// 境での段差の平均と、境以外での段差の平均（輝度）。
    ///
    /// 向きごとに境の余りを決め、両方の向きの和をまとめて平均する。標本の無い
    /// 余りは数えない（強いブロックでは、境の隣の位置は「隣の段差が平らでない」
    /// ので丸ごと外れる）。境も境以外も 1 つずつは標本が要る。
    pub fn means(&self) -> Option<(f64, f64)> {
        let (mut on, mut on_n, mut off, mut off_n) = (0u64, 0u64, 0u64, 0u64);
        for line in [&self.horizontal, &self.vertical] {
            let Some(b) = line.boundary() else { continue };
            for r in 0..BLOCK {
                if r == b {
                    on += line.sum[r];
                    on_n += line.count[r];
                } else {
                    off += line.sum[r];
                    off_n += line.count[r];
                }
            }
        }
        if on_n == 0 || off_n == 0 {
            return None;
        }
        Some((on as f64 / on_n as f64, off as f64 / off_n as f64))
    }

    /// 境の段差の平均 / 境以外の段差の平均。どちらも 0（完全に平らな画像）なら None。
    ///
    /// **分母には下限 `OFF_FLOOR` を置く。** 強く圧縮した滑らかな面では、格子の
    /// 中が 1 色に潰れて段差が 0 になる。そこで比を「測れない」にすると、
    /// いちばん潰れた素材ほど警告が出なくなる。
    pub fn ratio(&self) -> Option<f64> {
        self.means()
            .filter(|&(on, off)| on > 0.0 || off > 0.0)
            .map(|(on, off)| on / off.max(OFF_FLOOR))
    }

    /// 境の段差の平均 − 境以外の段差の平均（輝度）。
    ///
    /// **比だけでは足りない。** 背景が完全に平らな合成画像では境以外の段差が
    /// ほぼ 0 になり、輝度 0.2 の段差でも比は 10 を超える。人の目に見えるのは
    /// 段差そのものなので、絶対の大きさも併せて見る。
    pub fn step(&self) -> Option<f64> {
        self.means().map(|(on, off)| on - off)
    }
}

/// 輝度の行の塊から、横方向と縦方向の段差を余りごとに足す。
///
/// `rows` は画像の `first` 行目からの輝度の行（幅 `w`）で、`c0..c1` 行目を
/// 受け持つ。縦の段差は上下 1〜2 行を読むので、`rows` は `c0 - 1 .. c1 + 2`
/// （画像の中に限る）を含んでいなければならない。
///
/// 横は偶数の行だけを見る（半分で足りる）。縦はすべての行・列を見る。整数で
/// 足すので、塊の分け方で答えは動かない。
///
/// **分岐を書かない。** 「平らか」を 0 / 1 の掛け算にして、余りごとの和を
/// 8 本の箱へ足す。分岐で書くと 24.5MP で 7ms かかり、`info` の壁時計の予算
/// （+5%）を 1 つで超えた。
pub fn add_rows(rows: &[u8], first: usize, w: usize, h: usize, c0: usize, c1: usize) -> Residues {
    let mut r = Residues::default();
    if w < 2 * BLOCK || h < 2 * BLOCK {
        return r;
    }
    let row = |y: usize| &rows[(y - first) * w..(y - first + 1) * w];
    // 隣どうしの段差（横）。位置 x は「x 列と x + 1 列のあいだ」
    let n = w - 1;
    let mut d = vec![0u8; n];
    // 位置ごとの「数える段差」と「数えるか」。数えない位置は 0 のまま
    let mut vals = vec![0u32; n];
    let mut keeps = vec![0u32; n];
    for y in c0..c1 {
        if y % 2 == 0 {
            let line = row(y);
            for (o, pair) in d.iter_mut().zip(line.windows(2)) {
                *o = pair[0].abs_diff(pair[1]);
            }
            // 位置 x は 1..n-1（両隣 x-1 と x+1 の段差を読む）
            let lanes = vals[1..n - 1].iter_mut().zip(keeps[1..n - 1].iter_mut());
            let around = d[..n - 2].iter().zip(&d[1..n - 1]).zip(&d[2..]);
            for ((v, k), ((&left, &mid), &right)) in lanes.zip(around) {
                let keep = u32::from(u32::from(left) <= FLAT && u32::from(right) <= FLAT);
                *v = keep * u32::from(mid).min(DIFF_CAP);
                *k = keep;
            }
            // 余り j の位置は 8i + j。8 本ずつ束ねて足す
            let mut sum = [0u32; BLOCK];
            let mut count = [0u32; BLOCK];
            for (cv, ck) in vals.chunks(BLOCK).zip(keeps.chunks(BLOCK)) {
                for j in 0..cv.len() {
                    sum[j] += cv[j];
                    count[j] += ck[j];
                }
            }
            for k in 0..BLOCK {
                r.horizontal.sum[k] += u64::from(sum[k]);
                r.horizontal.count[k] += u64::from(count[k]);
            }
        }
        if y >= 1 && y + 2 < h {
            let (above, here, below, after) = (row(y - 1), row(y), row(y + 1), row(y + 2));
            let (mut sum, mut count) = (0u32, 0u32);
            let columns = above.iter().zip(here).zip(below).zip(after);
            for (((&a, &m), &b), &f) in columns {
                let keep =
                    u32::from(u32::from(m.abs_diff(a)) <= FLAT && u32::from(f.abs_diff(b)) <= FLAT);
                sum += keep * u32::from(m.abs_diff(b)).min(DIFF_CAP);
                count += keep;
            }
            r.vertical.sum[y % BLOCK] += u64::from(sum);
            r.vertical.count[y % BLOCK] += u64::from(count);
        }
    }
    r
}

/// 画像全体の段差（`add_rows` を 1 つの塊で回す。試験と道具のため）。
pub fn residues(image: &RgbaImage) -> Residues {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let rows: Vec<u8> = image
        .as_raw()
        .chunks_exact(4)
        .map(|p| luma_of(p) as u8)
        .collect();
    add_rows(&rows, 0, w, h, 0, h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// 8x8 ごとに明るさを変えた画像（ブロックそのもの）。格子の中には 0〜1 の
    /// 揺らぎを足す（中の段差が 0 だと比が定義できない）。
    fn blocky(w: u32, h: u32, step: u8) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let v = 120 + ((x / 8 + y / 8) % 2) as u8 * step + ((x + y) % 2) as u8;
            Rgba([v, v, v, 255])
        })
    }

    #[test]
    fn steps_on_the_grid_make_a_high_ratio() {
        let r = residues(&blocky(64, 64, 4)).ratio().unwrap();
        assert!(r > 2.5, "{r}");
    }

    /// 横と縦で違う量だけずれた格子も見つける。
    #[test]
    fn a_shifted_grid_is_still_found() {
        let img = blocky(70, 70, 4);
        let shifted = image::imageops::crop_imm(&img, 3, 5, 64, 64).to_image();
        let r = residues(&shifted).ratio().unwrap();
        assert!(r > 2.5, "{r}");
    }

    #[test]
    fn a_flat_image_is_not_measurable() {
        let flat = RgbaImage::from_pixel(64, 64, Rgba([200, 200, 200, 255]));
        assert_eq!(residues(&flat).ratio(), None);
    }

    #[test]
    fn a_gradient_without_a_grid_stays_near_one() {
        // 横に 1 段ずつ、縦に 1 段ずつ（どの余りも同じ段差。96 + 96 は 256 に届かない）
        let img = RgbaImage::from_fn(96, 96, |x, y| {
            let v = (x + y) as u8;
            Rgba([v, v, v, 255])
        });
        let r = residues(&img).ratio().unwrap();
        assert!((r - 1.0).abs() < 0.05, "{r}");
    }
}
