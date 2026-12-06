//! 統合テスト用の合成フィクスチャ。
//!
//! 実写素材をリポジトリに置かずに済むよう、EC商品画像に似た性質（単色背景、
//! 中央の被写体、センサーノイズ、落ち影）を持つ画像を生成する。

#![allow(dead_code)]

use std::path::{Path, PathBuf};

use image::{Rgba, RgbaImage};

/// 決定的な擬似乱数。テストの再現性のため固定シードで回す。
pub struct Rng(u64);

impl Rng {
    pub fn new() -> Self {
        Rng(0x2545_F491_4F6C_DD1D)
    }
    fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        (x >> 32) as u32
    }
    fn jitter(&mut self, amp: f32) -> f32 {
        (self.next() % 1000) as f32 / 1000.0 * amp * 2.0 - amp
    }
}

pub struct ProductSpec {
    pub width: u32,
    pub height: u32,
    pub background: [u8; 3],
    pub product: [u8; 3],
    /// 商品の下に柔らかい影を落とす
    pub shadow: bool,
    /// 背景にセンサーノイズを乗せる
    pub noise: bool,
}

impl Default for ProductSpec {
    fn default() -> Self {
        Self {
            width: 200,
            height: 200,
            background: [248, 248, 247],
            product: [190, 70, 55],
            shadow: false,
            noise: true,
        }
    }
}

/// 単色背景の上に角丸の商品が置かれた画像を生成する。
pub fn product_image(spec: &ProductSpec) -> RgbaImage {
    let mut img = RgbaImage::new(spec.width, spec.height);
    let mut rng = Rng::new();
    let (fw, fh) = (spec.width as f32, spec.height as f32);
    let (cx, cy) = (fw / 2.0, fh / 2.0);
    let rx = fw * 0.28;
    let ry = fh * 0.34;
    let corner = rx.min(ry) * 0.3;

    for y in 0..spec.height {
        for x in 0..spec.width {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let qx = (fx - cx).abs() - (rx - corner);
            let qy = (fy - cy).abs() - (ry - corner);
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner;
            let coverage = (0.5 - dist).clamp(0.0, 1.0);

            let mut rgb = if spec.noise {
                let n = rng.jitter(1.5);
                [
                    (spec.background[0] as f32 + n).clamp(0.0, 255.0),
                    (spec.background[1] as f32 + n).clamp(0.0, 255.0),
                    (spec.background[2] as f32 + n).clamp(0.0, 255.0),
                ]
            } else {
                [
                    spec.background[0] as f32,
                    spec.background[1] as f32,
                    spec.background[2] as f32,
                ]
            };

            // 商品の真下に楕円状の影を落とす
            if spec.shadow {
                let sx = (fx - cx) / (rx * 1.1);
                let sy = (fy - (cy + ry * 0.95)) / (ry * 0.16);
                let s = 1.0 - (sx * sx + sy * sy);
                if s > 0.0 {
                    let strength = s.min(1.0) * 0.35;
                    for c in &mut rgb {
                        *c *= 1.0 - strength;
                    }
                }
            }

            if coverage > 0.0 {
                let t = fy / fh;
                for (c, slot) in rgb.iter_mut().enumerate() {
                    let base = spec.product[c] as f32 * (1.15 - 0.35 * t);
                    *slot = *slot * (1.0 - coverage) + base.clamp(0.0, 255.0) * coverage;
                }
            }

            img.put_pixel(x, y, Rgba([rgb[0] as u8, rgb[1] as u8, rgb[2] as u8, 255]));
        }
    }
    img
}

/// 背景が完全に透明な、切り抜き済みを模した画像。
pub fn transparent_product(width: u32, height: u32) -> RgbaImage {
    let opaque = product_image(&ProductSpec {
        width,
        height,
        noise: false,
        ..Default::default()
    });
    let mut img = RgbaImage::new(width, height);
    let bg = [248u8, 248, 247];
    for (x, y, p) in opaque.enumerate_pixels() {
        let is_bg =
            p[0].abs_diff(bg[0]) < 6 && p[1].abs_diff(bg[1]) < 6 && p[2].abs_diff(bg[2]) < 6;
        img.put_pixel(x, y, if is_bg { Rgba([0, 0, 0, 0]) } else { *p });
    }
    img
}

pub fn write_png(dir: &Path, name: &str, img: &RgbaImage) -> PathBuf {
    let path = dir.join(name);
    img.save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
    path
}

/// sRGB の ICC を埋めた PNG を書く。
///
/// **`write_png` と分けてあるのは、`kiri lint` の `color_space` が
/// 「ファイルが色空間を名乗っているか」を見るためである。** `image` クレートが
/// 素で書く PNG には iCCP も EXIF ColorSpace も無く、kiri から見れば
/// **名乗りが 1 つも無いファイル**になる——その状態を `pass` とは言えない
/// （`unmeasurable` になる）ので、`srgb_required` を持つ規格を素直に満たす
/// 素材はこちらで書く。
///
/// 埋めるのは kiri 自身が出力へ付けるものと**同じ 1 つの ICC**（`srgb_icc`）で、
/// テスト側に 2 つ目の sRGB プロファイルを持ち込まない。
pub fn write_srgb_png(dir: &Path, name: &str, img: &RgbaImage) -> PathBuf {
    use image::ImageEncoder;
    let path = dir.join(name);
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
    encoder
        .set_icc_profile(kiri::color::srgb_profile::srgb_icc().to_vec())
        .expect("PNG は ICC を受ける");
    encoder
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    std::fs::write(&path, bytes).unwrap();
    path
}

pub fn write_jpeg(dir: &Path, name: &str, img: &RgbaImage) -> PathBuf {
    let path = dir.join(name);
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    rgb.save_with_format(&path, image::ImageFormat::Jpeg)
        .unwrap();
    path
}

/// 境界品質を測るための合成シーン。
///
/// 真の被覆率を解析的に持たせるのが要点。切り抜き結果を「見た目」ではなく
/// 「1画素あたり何割が商品か」という正解と突き合わせられるようにする。
/// これがないと境界のずれやハローを数値で追えず、改善したつもりで悪化する。
#[derive(Clone)]
pub struct EdgeScene {
    pub name: &'static str,
    pub width: u32,
    pub height: u32,
    pub background: [u8; 3],
    pub product: [u8; 3],
    /// 輪郭が背景へ溶けるまでの距離(px)。1.0 で「くっきり」、8.0 で「柔らかい」
    pub softness: f32,
    /// 商品にかかる照明の傾き。(画像上端での明度係数, 下端での明度係数)。
    /// 上を明るく下を暗くすることで、実写のライティングを模す。
    /// 商品と背景の色差はこの係数で決まるため、淡色商品のシーンはここを調整して
    /// 「輪郭のコントラストが何 ΔE まで落ちるか」を作り込む
    pub shading: (f32, f32),
    /// 商品の真下に落ち影を置く
    pub shadow: bool,
    /// 商品の上に伸びる細いストラップの幅(px)
    pub strap: Option<u32>,
    /// JPEG で往復させる際の品質。None なら非圧縮
    pub jpeg: Option<u8>,
    /// 背景に乗せるセンサーノイズの振幅
    pub noise: f32,
    /// 背景に乗せる織り目状のテクスチャ。(振幅, 周期px)。
    ///
    /// 不織布・キャンバス地・段ボールのような素材を模す。センサーノイズと違い、
    /// **1px あたりの変化が大きい**のが要点で、勾配の堤防はこれに反応する。
    /// 縦横の正弦の積にするのは、実素材の織り目が線ではなく点として現れ、
    /// 面積フィルタの対象になるためである
    pub weave: Option<(f32, f32)>,
    /// 背景に乗せる照明の勾配。(左上での明度係数, 右下での明度係数)。
    ///
    /// **紙や布のスタジオ背景で最も頻出する欠陥である。** 単色の紙に照明が
    /// 斜めに当たれば、外周の帯は 1 色では表せなくなる。1 色 + `--tolerance`
    /// で飲むには勾配の幅ぶんだけ許容量を広げるしかなく、そこまで広げれば
    /// 淡い商品もまるごと飲む。照明場モデルはこれを吸うために入れた。
    ///
    /// **商品には掛けない。** 商品の明暗は `shading` が別に持っており、
    /// 両方を同じ係数で動かすと「背景の勾配」と「商品の陰影」のどちらが
    /// 効いたか分けられなくなる。正解（`coverage`）も動かない
    pub gradient: Option<(f32, f32)>,
    /// 画面下端で見切れた、柄のある別の商品。(帯の高さ px, 振幅, 周期 px)。
    ///
    /// EC で頻出する「商品が画面の端で切れている」構図を作る。外周の帯の 1 辺が
    /// まるごと商品の内部になるため、**背景ではないものが外周の勾配に混ざる**。
    ///
    /// この帯は正解（`coverage` / `distance`）には入れない。シーンの目的は
    /// **中央の商品がどれだけ削られたか**を測ることにあり、帯は背景でも
    /// 中央の商品でもないためである。帯を背景として数える `speckles` だけは
    /// このシーンで意味を持たない
    pub cropped_band: Option<(u32, f32, f32)>,
}

impl Default for EdgeScene {
    fn default() -> Self {
        Self {
            name: "",
            width: 600,
            height: 600,
            background: [248, 248, 247],
            product: [190, 70, 55],
            softness: 1.0,
            // 既定は従来どおり 1.15 - 0.35t。S1/S4/S5/S6 の画素を変えないため
            shading: (1.15, 0.80),
            shadow: false,
            strap: None,
            jpeg: Some(90),
            noise: 1.5,
            weave: None,
            gradient: None,
            cropped_band: None,
        }
    }
}

/// 合成背景のシーン一覧。
///
/// **`tests/` の 2 つのテストが同じ一覧を見る。** `edge_quality.rs` は個々の
/// シーンで境界の質を固定し、`real_backgrounds.rs` は同じ一覧を実写背景の
/// シーンと並べて診断値の相関を見る。別々に持てば必ず離れる。
pub fn edge_scenes() -> Vec<EdgeScene> {
    vec![
        EdgeScene {
            name: "S1 濃色商品/白背景/JPEG q90",
            ..Default::default()
        },
        EdgeScene {
            name: "S2 同上 PNG(非圧縮)",
            jpeg: None,
            ..Default::default()
        },
        // 白背景に置いた淡色商品。上端のハイライトで商品は 221 まで明るくなり、
        // 背景 248 との輪郭のコントラストは ΔE 9.5 まで落ちる。既定の
        // tolerance 12 より小さいので、**色だけを見れば商品はまるごと背景**
        // である。連結性と段差の検査だけがこれを商品として残している
        EdgeScene {
            name: "S3 淡色商品(輪郭 ΔE 9.5)",
            product: [232, 232, 230],
            shading: (0.98, 0.80),
            ..Default::default()
        },
        EdgeScene {
            name: "S4 柔らかい輪郭(8px)",
            softness: 8.0,
            ..Default::default()
        },
        EdgeScene {
            name: "S5 3px のストラップ",
            strap: Some(3),
            ..Default::default()
        },
        EdgeScene {
            name: "S5b 5px のストラップ",
            strap: Some(5),
            ..Default::default()
        },
        EdgeScene {
            name: "S6 落ち影あり",
            shadow: true,
            ..Default::default()
        },
        EdgeScene {
            name: "S7 中間グレー商品+影",
            product: [150, 150, 150],
            shadow: true,
            ..Default::default()
        },
        EdgeScene {
            name: "S8 黒商品+影",
            product: [20, 20, 20],
            shadow: true,
            ..Default::default()
        },
        // 高解像度での影の暴走を捕まえるシーン。無彩色の商品・落ち影・柔らかい
        // 輪郭という、影の判定にとって最悪の 3 つを重ねてある。影の段だけは
        // 堤防を無視するので、柔らかい輪郭は通り抜けられてしまう。進める距離が
        // 解像度に比例して伸びると、そこから商品の内部まで届く。
        // 他のシーンは 600px なので、解像度に依存する崩れはここでしか出ない
        EdgeScene {
            name: "S10 高解像度/無彩色商品+影+柔輪郭",
            width: 1600,
            height: 1600,
            product: [150, 150, 150],
            softness: 4.0,
            shadow: true,
            ..Default::default()
        },
        // 織り目のある背景。不織布・キャンバス地のように 1px あたりの変化が
        // 大きい素材を敷き、その上に濃色の商品を置く。既定の堤防（勾配 8）は
        // 布の織り目そのものに反応して**背景の中で**壁になり、フィルが商品まで
        // 届かない（堤防を 8 に固定した実測で前景比率 0.85、縁の残り 100%）。
        //
        // 周期 6px・振幅 12 は実写（不織布、外周の勾配 p90 27.9）の性質を
        // 縮めたもので、外周の勾配 p90 は 14 になる。周期を 8px に広げると
        // 稜線が疎になって壁にならず、この崩れは再現しない
        EdgeScene {
            name: "S11 織り目のある背景",
            width: 1200,
            height: 1200,
            background: [177, 174, 168],
            product: [35, 35, 38],
            shading: (1.0, 1.0),
            weave: Some((12.0, 6.0)),
            noise: 1.0,
            ..Default::default()
        },
        // S11 の織り目の上に**淡色**の商品を置く。テクスチャ検知が「無効化」では
        // なく「引き上げ」でなければならない理由がここに出る。S11 は濃色商品
        // なので堤防を切っても崩れず、引き上げ幅が何倍でも同じ結果になってしまう。
        //
        // 商品の輪郭は 1px あたり 28 の段差を持ち、織り目（p90 14.0）より大きい。
        // 堤防を 21 に置けば織り目は越えられて輪郭では止まる、という
        // 「引き上げ」の狙いがそのまま成立する唯一のシーンである
        EdgeScene {
            name: "S12 織り目のある背景 + 淡色商品",
            width: 1200,
            height: 1200,
            background: [177, 174, 168],
            product: [205, 202, 196],
            shading: (1.0, 1.0),
            weave: Some((12.0, 6.0)),
            noise: 1.0,
            ..Default::default()
        },
        // **照明場モデルの対照実験。** S1 に照明の勾配を乗せただけのシーンで、
        // 外周 ΔE は 1 色から見ると p90 13.9 まで開く（uniformity 0.29）。
        // 1 色モデルでは既定の tolerance 12 が片側に届かず背景が残り
        // （前景比率 0.410 / 正解 0.375、輪郭誤差 9.77）、照明場モデルでは
        // 既定のまま切れる（0.375 / 0.46）。S11 と同じ形の対で、
        // 「場が無ければ解けない」ことを固定する。
        //
        // 係数は**1 色モデルが壊れる最小の勾配**を選んである。0.85→1.10 では
        // 第 2 段の段差判定がなだらかな傾斜として越えてしまい、1 色でも解ける
        // ——対照実験にならない。実測した崩れ始めが 0.75→1.15 だった
        EdgeScene {
            name: "S13 照明勾配の背景",
            gradient: Some((0.75, 1.15)),
            ..Default::default()
        },
        // 解けないケース。商品の明度が上から下へ変化する途中で背景色を
        // **横切る**ため、輪郭のコントラストが 0 になる行が存在する。そこでは
        // 色による分離が原理的に不可能で、いったん入られると商品の内部は
        // 一様なのでフィルが広がる。判定はせず、表に出して限界を可視化する
        EdgeScene {
            name: "S9 淡色商品(明度が背景を横切る)",
            product: [232, 232, 230],
            ..Default::default()
        },
    ]
}

/// 合成した画像と、その画素ごとの正解。
pub struct EdgeTruth {
    pub image: RgbaImage,
    /// 真の被覆率 0.0-1.0
    pub coverage: Vec<f32>,
    /// 商品形状の符号付き距離(px)。正が外側
    pub distance: Vec<f32>,
    /// 落ち影の強さ。商品に覆われた画素では 0
    pub shadow: Vec<f32>,
    /// ストラップの芯（被覆率がほぼ 1 の部分）
    pub strap: Vec<bool>,
}

impl EdgeTruth {
    fn index(&self, x: u32, y: u32) -> usize {
        (y as usize) * (self.image.width() as usize) + (x as usize)
    }
}

/// 角丸矩形の符号付き距離関数。
fn rect_sdf(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, corner: f32) -> f32 {
    let qx = (px - cx).abs() - (hx - corner);
    let qy = (py - cy).abs() - (hy - corner);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner
}

/// 商品の形（角丸矩形と、任意で上へ伸びるストラップ）。
///
/// **`edge_scene` と `real_scene` が同じ形を作るために切り出してある。**
/// 片方だけ寸法や被覆率の規則が動くと、合成背景のシーンと実写背景のシーンを
/// 同じ物差しで並べられなくなる。既存の S シーンの画素を 1 ビットも変えない
/// ため、計算の順序も元のままにしてある。
struct ProductShape {
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    corner: f32,
    /// 画像の高さ。ストラップの上端を決めるのに要る
    height: f32,
    strap: Option<u32>,
    softness: f32,
}

impl ProductShape {
    fn new(width: u32, height: u32, strap: Option<u32>, softness: f32) -> Self {
        let (fw, fh) = (width as f32, height as f32);
        let (rx, ry) = (fw * 0.28, fh * 0.34);
        Self {
            cx: fw / 2.0,
            cy: fh / 2.0,
            rx,
            ry,
            corner: rx.min(ry) * 0.3,
            height: fh,
            strap,
            softness,
        }
    }

    /// 画素中心での (符号付き距離, 被覆率, ストラップの芯か)。
    fn at(&self, fx: f32, fy: f32) -> (f32, f32, bool) {
        let mut d = rect_sdf(fx, fy, self.cx, self.cy, self.rx, self.ry, self.corner);
        let mut core = false;
        if let Some(sw) = self.strap {
            let top = self.height * 0.08;
            let bottom = self.cy - self.ry + self.corner;
            let ds = rect_sdf(
                fx,
                fy,
                self.cx,
                (top + bottom) / 2.0,
                sw as f32 / 2.0,
                (bottom - top) / 2.0,
                0.0,
            );
            if ds < d {
                d = ds;
                core = ds <= -0.5;
            }
        }
        let c = (0.5 - d / self.softness).clamp(0.0, 1.0);
        (d, c, core)
    }
}

/// シーンから画像と正解を生成する。
pub fn edge_scene(scene: &EdgeScene) -> EdgeTruth {
    let (w, h) = (scene.width, scene.height);
    let (fw, fh) = (w as f32, h as f32);
    let (cx, cy) = (fw / 2.0, fh / 2.0);
    let (rx, ry) = (fw * 0.28, fh * 0.34);
    let shape = ProductShape::new(w, h, scene.strap, scene.softness);
    let n = (w as usize) * (h as usize);

    let mut rng = Rng::new();
    let mut image = RgbaImage::new(w, h);
    let mut coverage = vec![0f32; n];
    let mut distance = vec![0f32; n];
    let mut shadow = vec![0f32; n];
    let mut strap = vec![false; n];

    for y in 0..h {
        for x in 0..w {
            let i = (y as usize) * (w as usize) + (x as usize);
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let (d, c, core) = shape.at(fx, fy);
            strap[i] = core;
            let mut nz = rng.jitter(scene.noise);
            // 織り目は商品の下には回り込まない。布の上に商品が載っている状況を
            // 模すので、被覆率が 0 の画素にだけ乗せる
            if let Some((amp, period)) = scene.weave {
                if c <= 0.0 {
                    let k = std::f32::consts::TAU / period;
                    nz += amp * (fx * k).sin() * (fy * k).sin();
                }
            }
            let mut rgb = [
                scene.background[0] as f32 + nz,
                scene.background[1] as f32 + nz,
                scene.background[2] as f32 + nz,
            ];
            // 照明の勾配は左上から右下へ線形に効かせる。**既存のシーンの画素を
            // 1 ビットも変えない**よう、指定が無ければ何もしない
            if let Some((g0, g1)) = scene.gradient {
                let t = (fx / fw + fy / fh) / 2.0;
                let g = g0 + (g1 - g0) * t;
                for k in &mut rgb {
                    *k = (*k * g).clamp(0.0, 255.0);
                }
            }
            let mut sh = 0.0;
            if scene.shadow {
                let sx = (fx - cx) / (rx * 1.1);
                let sy = (fy - (cy + ry * 0.95)) / (ry * 0.16);
                let v = 1.0 - (sx * sx + sy * sy);
                if v > 0.0 {
                    sh = v.min(1.0) * 0.35;
                    for k in &mut rgb {
                        *k *= 1.0 - sh;
                    }
                }
            }
            if c > 0.0 {
                let t = fy / fh;
                let (top, bottom) = scene.shading;
                let shade = top + (bottom - top) * t;
                for (k, slot) in rgb.iter_mut().enumerate() {
                    let base = scene.product[k] as f32 * shade;
                    *slot = *slot * (1.0 - c) + base.clamp(0.0, 255.0) * c;
                }
            }
            image.put_pixel(
                x,
                y,
                Rgba([
                    rgb[0].round().clamp(0.0, 255.0) as u8,
                    rgb[1].round().clamp(0.0, 255.0) as u8,
                    rgb[2].round().clamp(0.0, 255.0) as u8,
                    255,
                ]),
            );
            coverage[i] = c;
            distance[i] = d;
            shadow[i] = if c > 0.0 { 0.0 } else { sh };
        }
    }

    // 見切れた商品は正解を作り終えた後に塗る。圧縮より前に置くのは、実写では
    // 見切れも含めて 1 枚の JPEG として符号化されるためである
    if let Some((band, amp, period)) = scene.cropped_band {
        let k = std::f32::consts::TAU / period;
        for y in h.saturating_sub(band)..h {
            for x in 0..w {
                let t = amp * (x as f32 * k).sin() * (y as f32 * k).sin();
                let v = |c: f32| (c + t).clamp(0.0, 255.0) as u8;
                image.put_pixel(x, y, Rgba([v(120.0), v(96.0), v(84.0), 255]));
            }
        }
    }

    if let Some(q) = scene.jpeg {
        image = jpeg_roundtrip(&image, q);
    }

    EdgeTruth {
        image,
        coverage,
        distance,
        shadow,
        strap,
    }
}

/// 実写の背景写真の上に、正解の被覆率が解析的に分かる商品を載せたシーン。
///
/// **合成背景では実写の不織布を再現できない。** `EdgeScene` の `weave`（正弦の積）は
/// 周期も振幅も一定で、照明ムラ・しわ・繊維の向きを持たない。design.md も
/// 「周期 8px では再現しない」と認めているとおり、崩れが出るかどうかが周期の
/// 選び方に依存してしまう。背景だけを実写にすれば、テクスチャは本物のまま、
/// 商品の輪郭には解析的な正解が残る。
#[derive(Clone)]
pub struct RealScene {
    pub name: &'static str,
    /// `tests/fixtures/backgrounds/` のファイル名
    pub background: &'static str,
    /// フィクスチャより大きくしないこと。中央から切り出す
    pub width: u32,
    pub height: u32,
    pub product: [u8; 3],
    pub softness: f32,
    pub shading: (f32, f32),
    pub strap: Option<u32>,
    pub jpeg: Option<u8>,
    /// 背景をこの σ(px) でぼかしてから使う。ぼかした後に振幅 1.5 の
    /// センサーノイズを乗せ直す。
    ///
    /// **「きれいなスタジオ背景の実写」を手持ちの素材から作るための細工である。**
    /// 誤警報側の較正がすべて合成の S シーンに依っていると、「実写の照明と
    /// ノイズを持ちながら欠陥が無い」点が 1 つも無いまま、しきい値を実写に
    /// 寄せることになる。繊維をぼかしで消せば、照明勾配と実写のノイズ床だけが
    /// 残る——これは紙やアクリルのスタジオ背景そのものの性質である。
    ///
    /// ノイズを乗せ直すのは、ぼかしが画素間のばらつきを消してしまうためである。
    /// σ が 0 の背景は実写ではありえないし、`rim_contamination` の σ0 が
    /// まさにその床を当てにしている
    pub blur: Option<f32>,
    /// `assisted`（kiri 自身の hint に従って到達する設定）で使う tolerance
    pub assisted_tolerance: f64,
    /// 空間的な指示（トライマップ / ポリゴン）を渡した設定も回すか。
    ///
    /// **全シーンで回さない。** 点が倍になるうえ、較正の母集団が「指示の有無」で
    /// 薄まる。指示が効くかどうかは 1 つのシーンで見れば足りるので、実写の
    /// リモコンをそのまま縮めた R1 だけに付ける
    pub spatial: bool,
}

impl Default for RealScene {
    fn default() -> Self {
        Self {
            name: "",
            background: "fabric_a.jpg",
            width: 1200,
            height: 1200,
            product: [35, 35, 38],
            softness: 1.0,
            // 実写の背景は自前の照明ムラを持っている。合成側でさらに傾けると、
            // 「背景のムラ」と「商品のムラ」のどちらが効いたか分けられなくなる
            shading: (1.0, 1.0),
            strap: None,
            jpeg: Some(90),
            blur: None,
            assisted_tolerance: 60.0,
            spatial: false,
        }
    }
}

/// 実写背景のシーン一覧。
pub fn real_scenes() -> Vec<RealScene> {
    vec![
        // 実写（白い不織布の上の黒いリモコン）の再現。ギザギザと繊維の融合が
        // ここに出る。tolerance 60 は実写で HALO_REMAINS の hint に従って
        // 到達した値で、そこが最良だった
        RealScene {
            name: "R1 不織布 + 黒商品",
            spatial: true,
            ..Default::default()
        },
        // 同じ不織布の別の場所。上が明るく下が暗い大域の照明勾配を持つ
        RealScene {
            name: "R2 照明勾配の不織布 + 黒商品",
            background: "fabric_b.jpg",
            ..Default::default()
        },
        // 色差が小さい側。布（180,173,162）との ΔE は 12 前後しかない。
        //
        // **ここだけ tolerance を上げない。** 既定値で回しても `HALO_REMAINS` は
        // 出ないので、hint に従うエージェントは bbox を足すところで止まる。
        // 実際に 60 まで上げると商品がまるごと背景として飲まれ（実測 eaten 100%、
        // 前景比率 0.011）、「hint に従って到達する設定」ではなくなる
        RealScene {
            name: "R3 不織布 + 淡色商品",
            product: [205, 202, 196],
            assisted_tolerance: 12.0,
            ..Default::default()
        },
        // 暗背景 × 明商品。机は不織布よりなめらかだが、埃と照明ムラを持つ
        RealScene {
            name: "R4 暗い机 + 白商品",
            background: "desk_a.jpg",
            width: 600,
            height: 1200,
            product: [235, 235, 232],
            ..Default::default()
        },
        // 細部が粗さとして誤検出されないかを見る。3px のストラップは平滑化で
        // 消えるので、原理的に粗さとして数えられる側にある
        RealScene {
            name: "R5 不織布 + 3px ストラップ",
            strap: Some(3),
            ..Default::default()
        },
        // 遷移幅と粗さの分離。8px かけて溶ける輪郭は edge_width を押し上げるが、
        // 蛇行しているわけではない
        RealScene {
            name: "R6 不織布 + 柔らかい輪郭 8px",
            softness: 8.0,
            ..Default::default()
        },
        // **クリーン側の対照である。** 他の R シーンはすべて欠陥側にあり、
        // 誤警報の較正が合成の S シーンだけに依っていた。繊維をぼかしで消すと、
        // 照明勾配と実写のノイズ床を持ったまま欠陥だけが無い背景になる
        // ——紙やアクリルのスタジオ背景がまさにこれである。
        //
        // **既定値でも assisted でも両方の警告が出ないこと**をテストで固定する。
        // ここが落ちれば、しきい値は「実写である」ことに反応していることになる
        RealScene {
            name: "R7 照明勾配のある紙 + 黒商品",
            background: "fabric_b.jpg",
            blur: Some(6.0),
            ..Default::default()
        },
    ]
}

/// 実写背景のシーンから画像と正解を生成する。
///
/// **合成は線形 RGB で行う。** 合成は光の量の足し算であり、`refine` もその前提で
/// アルファを解く（`refine.rs` の冒頭）。正解側が sRGB のまま混ぜると、中間
/// アルファに系統誤差が乗って「実装が正しくても正解とずれる」ことになる。
///
/// **既存の S シーン（`edge_scene`）が sRGB で混ぜているのは承知のうえで変えない。**
/// あちらは回帰の基準であり、画素を動かせば固定してきた数値が全部動く。
///
/// 影は合成しない。実写の背景に合成の影を落としても本物にはならない。
pub fn real_scene(scene: &RealScene) -> EdgeTruth {
    let (w, h) = (scene.width, scene.height);
    let fh = h as f32;
    let mut backdrop = load_background(scene.background, w, h);
    if let Some(sigma) = scene.blur {
        backdrop = blurred_with_noise(&backdrop, sigma);
    }
    let shape = ProductShape::new(w, h, scene.strap, scene.softness);
    let n = (w as usize) * (h as usize);

    let mut image = RgbaImage::new(w, h);
    let mut coverage = vec![0f32; n];
    let mut distance = vec![0f32; n];
    let mut strap = vec![false; n];

    for y in 0..h {
        for x in 0..w {
            let i = (y as usize) * (w as usize) + (x as usize);
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let (d, c, core) = shape.at(fx, fy);
            strap[i] = core;

            let b = backdrop.get_pixel(x, y).0;
            let (top, bottom) = scene.shading;
            let shade = top + (bottom - top) * (fy / fh);
            let mut rgb = [0u8; 3];
            for (k, slot) in rgb.iter_mut().enumerate() {
                let back = srgb_to_linear(f32::from(b[k]) / 255.0);
                let front =
                    srgb_to_linear((f32::from(scene.product[k]) * shade).clamp(0.0, 255.0) / 255.0);
                let mixed = back * (1.0 - c) + front * c;
                *slot = (linear_to_srgb(mixed) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
            image.put_pixel(x, y, Rgba([rgb[0], rgb[1], rgb[2], 255]));
            coverage[i] = c;
            distance[i] = d;
        }
    }

    if let Some(q) = scene.jpeg {
        image = jpeg_roundtrip(&image, q);
    }

    EdgeTruth {
        image,
        coverage,
        distance,
        shadow: vec![0f32; n],
        strap,
    }
}

/// R シーンを 1 通りの設定で回した結果。
///
/// `CutoutResult` をそのまま持たない。1200x1200 の RGBA が 1 点あたり 5.7MB あり、
/// 20 点の表を作るだけでメモリが跳ねる。表と判定に要るものだけを残す。
pub struct RealRun {
    pub setting: &'static str,
    pub tolerance: f64,
    pub bbox: Option<(u32, u32, u32, u32)>,
    /// 空間的な指示が占めた割合 (確定前景, 確定背景)。指示が無ければ None。
    ///
    /// **表に出す。** 指標が良くなったのが「指示が良かった」からなのか
    /// 「画像の 7 割を確定背景だと言い切った」からなのかは、占有率を見なければ
    /// 分けられない
    pub constraints: Option<(f64, f64)>,
    pub metrics: EdgeMetrics,
    pub diagnostics: kiri::cutout::Diagnostics,
    pub separability: Option<f64>,
    pub foreground_ratio: f64,
    /// 出た警告の code。文言ではなく code で拾うのは本体と同じ規約
    pub warnings: Vec<String>,
}

/// R シーンを `defaults` と `assisted`、指示つきのシーンではさらに
/// `trimap` と `polygon` で回す。
///
/// `assisted` は「**AI エージェントが kiri 自身の hint に従って到達する設定**」である。
/// `BBOX_RECOMMENDED` が示す矩形（ベンチでは正解の矩形 + 余白 5%）と、
/// `HALO_REMAINS` の hint に従って上げた `--tolerance` の 2 つで、実写
/// （不織布の上のリモコン）ではこの 2 手で最良に到達した。**既定値だけを測ると、
/// 「エージェントが実際に受け取る結果」を測っていないことになる。**
///
/// `trimap` / `polygon` は空間的な指示を渡した設定で、`assisted` と同じ
/// tolerance で回す。**変えるのは「どう指すか」だけにする。** 数値ノブも一緒に
/// 動かすと、良くなった（悪くなった）のが指示のおかげかが分けられない。
pub fn run_real(scene: &RealScene) -> (EdgeTruth, Vec<RealRun>) {
    use kiri::cutout::{CutoutOptions, cutout};

    let truth = real_scene(scene);
    let bbox = assisted_bbox(&truth);
    let mut settings = vec![
        ("defaults", CutoutOptions::default()),
        (
            "assisted",
            CutoutOptions {
                bbox: Some(bbox),
                tolerance: scene.assisted_tolerance,
                ..Default::default()
            },
        ),
    ];
    if scene.spatial {
        settings.push((
            "trimap",
            CutoutOptions {
                constraints: Some(truth_trimap(&truth)),
                tolerance: scene.assisted_tolerance,
                ..Default::default()
            },
        ));
        settings.push((
            "polygon",
            CutoutOptions {
                constraints: Some(truth_polygons(&truth)),
                tolerance: scene.assisted_tolerance,
                ..Default::default()
            },
        ));
    }

    let runs = settings
        .into_iter()
        .map(|(setting, opts)| {
            let result = cutout(&truth.image, &opts);
            RealRun {
                setting,
                tolerance: opts.tolerance,
                bbox: opts.bbox,
                constraints: opts.constraints.as_ref().map(|c| {
                    let (fg, bg, _) = c.ratios();
                    (fg, bg)
                }),
                metrics: measure_edges_with(
                    &truth,
                    &result.image,
                    &result.mask,
                    opts.bbox,
                    opts.constraints.as_ref(),
                ),
                diagnostics: result.diagnostics.clone(),
                separability: result.separability,
                foreground_ratio: result.stats.foreground_ratio,
                warnings: result
                    .warnings
                    .iter()
                    .map(|w| w.code.as_str().to_string())
                    .collect(),
            }
        })
        .collect();
    (truth, runs)
}

/// 正解から作った**粗い**トライマップ。
///
/// 真の二値を長辺の 2% で収縮したものを確定前景、同じだけ膨張したものの外を
/// 確定背景にする。あいだの帯（長辺の 4% 幅）が不明である。
///
/// **エージェントが渡すトライマップはこの粗さである。** ビジョンモデルの
/// 出力も人の手描きも、輪郭そのものをなぞりはしない。ここで細い帯を渡すと
/// 「正解を渡したのだから当たり前」になり、指示が効くかどうかを測れない。
pub fn truth_trimap(truth: &EdgeTruth) -> kiri::cutout::Constraints {
    use kiri::cutout::{Constraint, Constraints};

    let (w, h) = (truth.image.width(), truth.image.height());
    let radius = (f64::from(w.max(h)) * 0.02).round() as u32;
    let inside: Vec<bool> = truth.coverage.iter().map(|&c| c >= 0.5).collect();
    let core = box_morph(w, h, &inside, radius, false);
    let grown = box_morph(w, h, &inside, radius, true);

    let mut constraints = Constraints::new(w, h);
    for i in 0..core.len() {
        if core[i] {
            constraints.mark_index(i, Constraint::ForcedFg);
        } else if !grown[i] {
            constraints.mark_index(i, Constraint::ForcedBg);
        }
    }
    constraints
}

/// 商品の内側の矩形を確定前景、商品の外側の矩形を確定背景にした指示。
///
/// **エージェントが目で見て置ける程度のものしか渡さない。** 商品の中央半分を
/// 囲む矩形 1 つと、商品から余白 5% だけ離した外側の背景の矩形 4 つである。
/// 輪郭はどこにも教えていない（余白 5% の帯は不明のまま残る）ので、
/// 境界は今までどおり色と連結性が決める。
///
/// 外側を 4 つに分けるのは、**偶奇規則の多角形 1 つでは「矩形の外」を
/// 表せない**ためである。穴あきの面を 1 本の閉曲線で描くには縫い目が要り、
/// その縫い目自身が指示として画素を巻き込む。
pub fn truth_polygons(truth: &EdgeTruth) -> kiri::cutout::Constraints {
    use kiri::cutout::{Constraint, Constraints};

    let (w, h) = (truth.image.width(), truth.image.height());
    let (x1, y1, x2, y2) = truth_bbox(truth);
    let mut constraints = Constraints::new(w, h);

    // 商品の中央半分。角丸の内側に確実に収まる
    let (cx, cy) = (f64::from(x1 + x2) / 2.0, f64::from(y1 + y2) / 2.0);
    let (hx, hy) = (f64::from(x2 - x1) / 4.0, f64::from(y2 - y1) / 4.0);
    constraints.fill_polygon(
        &[
            [cx - hx, cy - hy],
            [cx + hx, cy - hy],
            [cx + hx, cy + hy],
            [cx - hx, cy + hy],
        ],
        Constraint::ForcedFg,
    );

    // 商品の外側。余白 5% ぶん離した矩形の外を 4 枚の帯で覆う
    let (mx, my) = (f64::from(w) * 0.05, f64::from(h) * 0.05);
    let (fw, fh) = (f64::from(w), f64::from(h));
    // **画像の中へ丸めてから帯を組む。** 商品が端に寄っていると `left` が
    // 負になり、`rect(0.0, top, left, bottom)` の走査線が逆向きの区間になって
    // 帯が丸ごと消える。消えた帯は「そこは背景だと教えていない」と同じなので、
    // 指示の効き方ではなく指示の作り方で結果が変わってしまう
    let (left, top) = ((f64::from(x1) - mx).max(0.0), (f64::from(y1) - my).max(0.0));
    let (right, bottom) = ((f64::from(x2) + mx).min(fw), (f64::from(y2) + my).min(fh));
    let rect = |x1: f64, y1: f64, x2: f64, y2: f64| [[x1, y1], [x2, y1], [x2, y2], [x1, y2]];
    for band in [
        rect(0.0, 0.0, fw, top),
        rect(0.0, bottom, fw, fh),
        rect(0.0, top, left, bottom),
        rect(right, top, fw, bottom),
    ] {
        constraints.fill_polygon(&band, Constraint::ForcedBg);
    }
    constraints
}

/// 正解の被覆率から求めた商品の外接矩形（余白なし）。
fn truth_bbox(truth: &EdgeTruth) -> (u32, u32, u32, u32) {
    let (w, h) = (truth.image.width(), truth.image.height());
    let (mut x1, mut y1, mut x2, mut y2) = (w, h, 0u32, 0u32);
    for y in 0..h {
        for x in 0..w {
            if truth.coverage[truth.index(x, y)] > 0.0 {
                x1 = x1.min(x);
                y1 = y1.min(y);
                x2 = x2.max(x);
                y2 = y2.max(y);
            }
        }
    }
    (x1, y1, x2, y2)
}

/// 正方形の構造要素による収縮／膨張。横と縦に分けて O(n * radius) に収める。
///
/// `floodfill::separable` と同じ規約（画像の外は窓に含めない）だが、あちらは
/// 非公開なのでベンチ側にも置く。**トライマップを作るためだけの道具**であり、
/// 本体の挙動を測る場所ではない。
fn box_morph(w: u32, h: u32, src: &[bool], radius: u32, dilate: bool) -> Vec<bool> {
    let stride = w as usize;
    let r = radius as i64;
    let combine = |acc: bool, v: bool| if dilate { acc || v } else { acc && v };
    let mut horizontal = vec![false; src.len()];
    for y in 0..h {
        for x in 0..w {
            let from = (i64::from(x) - r).max(0) as u32;
            let to = ((i64::from(x) + r) as u32).min(w - 1);
            let mut acc = !dilate;
            for k in from..=to {
                acc = combine(acc, src[(y as usize) * stride + (k as usize)]);
            }
            horizontal[(y as usize) * stride + (x as usize)] = acc;
        }
    }
    let mut out = vec![false; src.len()];
    for y in 0..h {
        for x in 0..w {
            let from = (i64::from(y) - r).max(0) as u32;
            let to = ((i64::from(y) + r) as u32).min(h - 1);
            let mut acc = !dilate;
            for k in from..=to {
                acc = combine(acc, horizontal[(k as usize) * stride + (x as usize)]);
            }
            out[(y as usize) * stride + (x as usize)] = acc;
        }
    }
    out
}

/// 実写背景のフィクスチャを中央から切り出して読む。
fn load_background(name: &str, width: u32, height: u32) -> RgbaImage {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/backgrounds")
        .join(name);
    let img = image::open(&path)
        .unwrap_or_else(|e| panic!("{} を読めない: {e}", path.display()))
        .to_rgba8();
    assert!(
        img.width() >= width && img.height() >= height,
        "{name} は {}x{} しかない（{width}x{height} が要る）",
        img.width(),
        img.height()
    );
    let (ox, oy) = ((img.width() - width) / 2, (img.height() - height) / 2);
    image::imageops::crop_imm(&img, ox, oy, width, height).to_image()
}

/// 背景を σ px 相当でぼかし、振幅 1.5 のセンサーノイズを乗せ直す。
///
/// **繊維だけを消して、照明勾配とノイズ床を残すための処理である。** 箱ぼかしを
/// 3 回重ねるとガウスによく近づき、分散は `r² + r` になる（`diagnostics.rs` の
/// `smoothing_radius` と同じ式）。σ = 6 なら半径 5.52 で、整数へ丸めて 6 を使う
/// （実効 σ = √42 ≒ 6.48）。
///
/// ノイズは `Rng` の固定シードで乗せるので、同じ σ からは必ず同じ背景が出る。
fn blurred_with_noise(image: &RgbaImage, sigma: f32) -> RgbaImage {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let radius = (((1.0 + 4.0 * sigma * sigma).sqrt() - 1.0) / 2.0)
        .round()
        .max(1.0) as usize;
    // チャンネルごとに f32 の面へ移してから行・列を舐める。u8 のまま 3 回
    // 重ねると、丸めが 3 回入って勾配が段になる
    let mut planes: Vec<Vec<f32>> = (0..3)
        .map(|k| image.pixels().map(|p| f32::from(p.0[k])).collect())
        .collect();
    for plane in &mut planes {
        for _ in 0..3 {
            box_blur_rows(plane, w, h, radius);
            transpose(plane, w, h);
            box_blur_rows(plane, h, w, radius);
            transpose(plane, h, w);
        }
    }

    let mut rng = Rng::new();
    let mut out = RgbaImage::new(image.width(), image.height());
    for (i, pixel) in out.pixels_mut().enumerate() {
        let nz = rng.jitter(1.5);
        let v = |k: usize| (planes[k][i] + nz).round().clamp(0.0, 255.0) as u8;
        *pixel = Rgba([v(0), v(1), v(2), 255]);
    }
    out
}

/// 行方向の箱ぼかし。窓は端ではみ出した分を数えない（`diagnostics.rs` と同じ規約）。
fn box_blur_rows(plane: &mut [f32], w: usize, h: usize, radius: usize) {
    let mut line = vec![0f32; w];
    for y in 0..h {
        line.copy_from_slice(&plane[y * w..(y + 1) * w]);
        for x in 0..w {
            let x0 = x.saturating_sub(radius);
            let x1 = (x + radius).min(w - 1);
            let sum: f32 = line[x0..=x1].iter().sum();
            plane[y * w + x] = sum / (x1 - x0 + 1) as f32;
        }
    }
}

/// `w × h` の面を転置して `h × w` にする。列方向のぼかしを行方向で済ませるため。
fn transpose(plane: &mut [f32], w: usize, h: usize) {
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            out[x * h + y] = plane[y * w + x];
        }
    }
    plane.copy_from_slice(&out);
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    let c = v.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// 正解の被覆率から求めた商品の外接矩形に、余白 5% を足したもの。
///
/// `assisted` の `--bbox` に使う。エージェントは `subject.normalized_bbox` を
/// そのまま渡すが、ベンチでは推定ではなく**正解**の矩形を渡す。bbox の推定精度と
/// 境界の質を同じ数字に混ぜないためである。
pub fn assisted_bbox(truth: &EdgeTruth) -> (u32, u32, u32, u32) {
    let (w, h) = (truth.image.width(), truth.image.height());
    let (mut x1, mut y1, mut x2, mut y2) = (w, h, 0u32, 0u32);
    for y in 0..h {
        for x in 0..w {
            if truth.coverage[truth.index(x, y)] > 0.0 {
                x1 = x1.min(x);
                y1 = y1.min(y);
                x2 = x2.max(x);
                y2 = y2.max(y);
            }
        }
    }
    let (mx, my) = ((w as f32 * 0.05) as u32, (h as f32 * 0.05) as u32);
    (
        x1.saturating_sub(mx),
        y1.saturating_sub(my),
        (x2 + mx).min(w - 1),
        (y2 + my).min(h - 1),
    )
}

/// 手持ちの正解つき実写を差し込む入口となる環境変数の名前。
///
/// 定数にしてあるのは、`docs` 配下の文書がこの綴りを名指ししており、**文書が名指しする
/// 大文字の語は実在するか検査される**（`every_code_named_in_the_docs_exists`）
/// ためである。綴りを 1 箇所に閉じ込めておけば、文書と実装が離れない。
pub const KIRI_BENCH_DIR: &str = "KIRI_BENCH_DIR";

/// 前処理の比べもの用に実写を置く場所（`tests/segment.rs`）。
///
/// **正解アルファは要らない。** 比べるのは「モデルがどれだけ言い切ったか」で
/// あって切り抜きの精度ではないので、素の写真だけあればよい。
pub const KIRI_SEGMENT_DIR: &str = "KIRI_SEGMENT_DIR";

/// `KIRI_BENCH_DIR` に置かれた「実写 + 正解アルファ」の 1 組。
pub struct ExternalPair {
    pub name: String,
    pub truth: EdgeTruth,
    pub options: kiri::cutout::CutoutOptions,
}

/// `<name>.jpg|png` と `<name>.alpha.png` の対を集める。
///
/// **合成の正解はどこまで行っても合成である。** 実写に正解アルファを付けるのは
/// 人にしかできない作業なので、リポジトリには置かず、環境変数で差し込めるように
/// しておく。対が揃っていないファイルは黙って飛ばす——素材の置き場所に
/// 別のものが混ざっているのは普通のことで、そこで落ちても誰も得をしない。
/// **ただし、対として認識したものの読めない・設定を解釈できない素材は
/// 黙って飛ばさない。** 既定の設定で回した数字を指定した設定の数字として
/// 表に出すのが、いちばん質の悪い嘘になる。
pub fn external_bench_pairs(dir: &Path) -> Vec<ExternalPair> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            eprintln!("{}: 読めない ({e})", dir.display());
            return Vec::new();
        }
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let path = e.path();
            let file = path.file_name()?.to_str()?.to_string();
            file.strip_suffix(".alpha.png").map(|n| n.to_string())
        })
        .collect();
    // 読む順を決める。同じディレクトリでも OS が返す順は保証されない
    names.sort();

    names
        .into_iter()
        .filter_map(|name| {
            let alpha = image::open(dir.join(format!("{name}.alpha.png")))
                .ok()?
                .to_luma8();
            let image = ["jpg", "jpeg", "png"]
                .iter()
                .find_map(|ext| image::open(dir.join(format!("{name}.{ext}"))).ok())?
                .to_rgba8();
            if image.width() != alpha.width() || image.height() != alpha.height() {
                eprintln!("{name}: 画像と正解アルファの寸法が違う");
                return None;
            }
            let options = external_options(&dir.join(format!("{name}.json")), &image)?;
            let Some(truth) = truth_from_alpha(image, &alpha) else {
                eprintln!("{name}: 正解アルファに輪郭が無い（全面が商品か背景）");
                return None;
            };
            Some(ExternalPair {
                name,
                truth,
                options,
            })
        })
        .collect()
}

/// `<name>.json` から切り抜きの設定を読む。ファイルが無ければ既定値。
///
/// **書いてあるのに読めなかったら素材ごと飛ばす。** `--bbox` を指定した
/// つもりの素材を既定値で回し、その数字を表に出すと、読み手には区別がつかない。
/// 「設定が効いていない」は黙って起きてはいけない種類の失敗である。
fn external_options(path: &Path, image: &RgbaImage) -> Option<kiri::cutout::CutoutOptions> {
    use kiri::cutout::CutoutOptions;
    let mut options = CutoutOptions::default();
    let Ok(text) = std::fs::read_to_string(path) else {
        return Some(options);
    };
    let value = match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(value) => value,
        Err(e) => {
            eprintln!("{}: JSON として読めない ({e})", path.display());
            return None;
        }
    };
    if let Some(tolerance) = value["tolerance"].as_f64() {
        options.tolerance = tolerance;
    }
    let normalized = value["normalized"].as_bool().unwrap_or(false);
    if let Some(bbox) = value["bbox"].as_array() {
        let v: Vec<f64> = bbox.iter().filter_map(serde_json::Value::as_f64).collect();
        if v.len() != 4 {
            eprintln!("{}: bbox は数値 4 つで書く", path.display());
            return None;
        }
        match kiri::commands::cutout::resolve_bbox(
            [v[0], v[1], v[2], v[3]],
            normalized,
            image.width(),
            image.height(),
        ) {
            Ok(bbox) => options.bbox = Some(bbox),
            Err(e) => {
                eprintln!("{}: bbox を解釈できない ({e})", path.display());
                return None;
            }
        }
    }
    options.constraints = external_constraints(path, &value, normalized, image)?;
    Some(options)
}

/// `<name>.json` から空間的な指示を読む。キー名は `batch` の spec と同じ。
///
/// **手持ちの実写で指示を試せなければ、Phase 2 は合成でしか測れない。** 画像の
/// パスは JSON の隣を基準に解決する（spec と同じ規則）。読めない・寸法が違う・
/// 衝突している素材は、bbox と同じく**素材ごと飛ばす**——指示が効いていない
/// 数字を効いた数字として表に出すのが、いちばん質の悪い嘘になる。
///
/// 外側の `Option` は「この素材を飛ばすか」、内側は「指示があるか」である。
fn external_constraints(
    path: &Path,
    value: &serde_json::Value,
    normalized: bool,
    image: &RgbaImage,
) -> Option<Option<kiri::cutout::Constraints>> {
    use kiri::cutout::constraints::{TRIMAP_BACKGROUND, TRIMAP_FOREGROUND};
    use kiri::cutout::{Constraint, Constraints};

    let (w, h) = (image.width(), image.height());
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut constraints = Constraints::new(w, h);
    let mut given = false;

    for (key, kind) in [
        ("trimap", None),
        ("fg_mask", Some(Constraint::ForcedFg)),
        ("bg_mask", Some(Constraint::ForcedBg)),
    ] {
        let Some(name) = value[key].as_str() else {
            continue;
        };
        let file = dir.join(name);
        let Ok(mask) = image::open(&file) else {
            eprintln!("{}: {key} を読めない", file.display());
            return None;
        };
        let mask = mask.to_rgba8();
        if mask.width() != w || mask.height() != h {
            eprintln!(
                "{}: {key} が {}x{} で、画像 {w}x{h} と寸法が違う",
                file.display(),
                mask.width(),
                mask.height()
            );
            return None;
        }
        match kind {
            Some(kind) => constraints.mark_by_luma(&mask, |l| (l != 0).then_some(kind)),
            None => constraints.mark_by_luma(&mask, |l| {
                if l >= TRIMAP_FOREGROUND {
                    Some(Constraint::ForcedFg)
                } else if l <= TRIMAP_BACKGROUND {
                    Some(Constraint::ForcedBg)
                } else {
                    None
                }
            }),
        };
        given = true;
    }

    for (key, kind) in [
        ("fg_polygons", Constraint::ForcedFg),
        ("bg_polygons", Constraint::ForcedBg),
    ] {
        let Some(list) = value[key].as_array() else {
            continue;
        };
        for polygon in list {
            let flat: Vec<f64> = polygon
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_f64)
                .collect();
            // CLI と同じ関門を通す。テスト側だけ緩いと、通らない指示で
            // 測った数字を表に出すことになる
            let points = match kiri::cli::Polygon::from_values(&flat) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{}: {key} を解釈できない ({e})", path.display());
                    return None;
                }
            };
            let scaled: Vec<[f64; 2]> = points
                .points()
                .iter()
                .map(|p| {
                    if normalized {
                        [p[0] * f64::from(w), p[1] * f64::from(h)]
                    } else {
                        *p
                    }
                })
                .collect();
            constraints.fill_polygon(&scaled, kind);
            given = true;
        }
    }

    if !given {
        return Some(None);
    }
    if let Some(conflict) = constraints.conflict() {
        eprintln!(
            "{}: 確定前景と確定背景が {} 画素で重なっている",
            path.display(),
            conflict.count
        );
        return None;
    }
    Some(Some(constraints))
}

/// 正解アルファ（8bit グレー、255 = 商品）から `EdgeTruth` を組み立てる。
///
/// `distance` は正解の二値輪郭からの符号付き距離（外が正）。合成シーンでは
/// 解析的な距離場を持てるが、実写では正解アルファからの距離変換で代用する。
/// `shadow` と `strap` は空——実写では「どこが影か」を人が塗り分けていない。
///
/// 正解アルファに輪郭が無ければ（全面が商品、あるいは全面が背景）None。
/// 距離場の基準そのものが無いので、組み立てても意味のある正解にならない。
pub fn truth_from_alpha(image: RgbaImage, alpha: &image::GrayImage) -> Option<EdgeTruth> {
    use kiri::cutout::Mask;
    use kiri::cutout::diagnostics::{contour_distance_px, contour_pixels};

    let (w, h) = (image.width(), image.height());
    let n = (w as usize) * (h as usize);
    let mask = Mask::from_bools(
        w,
        h,
        &alpha.pixels().map(|p| p[0] >= 128).collect::<Vec<_>>(),
    );
    let distance = contour_distance_px(w, h, &contour_pixels(&mask, None))?;
    Some(EdgeTruth {
        coverage: alpha.pixels().map(|p| f32::from(p[0]) / 255.0).collect(),
        distance: (0..n)
            .map(|i| {
                let inside = alpha.as_raw()[i] >= 128;
                if inside { -distance[i] } else { distance[i] }
            })
            .collect(),
        shadow: vec![0f32; n],
        strap: vec![false; n],
        image,
    })
}

/// JPEG で往復させる。実素材の境界には必ず圧縮由来の滲みが乗るため。
pub fn jpeg_roundtrip(image: &RgbaImage, quality: u8) -> RgbaImage {
    use image::codecs::jpeg::JpegEncoder;
    let rgb = image::DynamicImage::ImageRgba8(image.clone()).to_rgb8();
    let mut buf = Vec::new();
    JpegEncoder::new_with_quality(&mut buf, quality)
        .encode_image(&rgb)
        .unwrap();
    image::load_from_memory_with_format(&buf, image::ImageFormat::Jpeg)
        .unwrap()
        .to_rgba8()
}

/// 切り抜き結果の境界品質。値の意味は各フィールドのコメントを参照。
#[derive(Debug, Clone, Default)]
pub struct EdgeMetrics {
    /// 境界位置のずれ(px)。正ならマスクが真の輪郭より外へ膨らんでいる
    pub offset: f32,
    /// 背景色のままなのに不透明になった画素の割合(0.0-1.0)。ハローの温床
    pub rim: f32,
    /// 商品なのに削られた画素の割合(0.0-1.0)
    pub eaten: f32,
    /// 境界近傍のアルファ誤差（真の被覆率との平均絶対誤差）
    pub alpha_mae: f32,
    /// 黒地に合成したときに境界の外側が持つ輝度。0 が理想
    pub halo: f32,
    /// 白地に合成したときの、商品内部の輝度誤差
    pub white_error: f32,
    /// ストラップの芯のうち前景として残った割合(0.0-1.0)。シーンに無ければ NaN
    pub strap_kept: f32,
    /// 落ち影のうち前景として残った割合(0.0-1.0)。シーンに無ければ NaN
    pub shadow_kept: f32,
    /// 輪郭から 8px 以上離れた背景のうち前景として残った割合(0.0-1.0)。
    ///
    /// `rim` は輪郭の近傍しか見ないので、背景一面に散った織り目のゴミを
    /// 捉えられない。面積フィルタが解像度に追従しているかはここに出る
    pub speckles: f32,
    /// 境界で復元した色の彩度が、同じ行の商品色の彩度からどれだけ離れたか(0-255)の p90。
    ///
    /// `halo` と `白地誤差` は輝度しか見ないので、輪郭が明るいか暗いかしか
    /// 分からない。復元式 F=(C-(1-a)B)/a は 1/a 倍の増幅なので、崩れるときは
    /// **チャンネルごとに違う量**で崩れる。輝度は合っているのに輪郭だけ
    /// 緑や紫の点線になる状態がこれで、目にはハローより目立つ。
    ///
    /// 彩度の大きさしか見ないので、緑寄りとマゼンタ寄りは区別しない。
    /// 「商品には無い色が輪郭にだけ乗った」ことを捉えるための粗い網である
    pub cast: f32,
    /// 予測した二値輪郭の各画素が、**真の輪郭**からどれだけ離れているかの平均
    /// (px, 長辺 1000px 換算)。
    ///
    /// **`mask.contour_roughness` の正解版である。** あちらは正解を持たないので
    /// 「自分自身を滑らかにしたもの」を参照にするが、こちらは解析的な距離場
    /// （`EdgeTruth::distance`）を直接引く。両者が相関しなければ、
    /// `contour_roughness` は欠陥ではない何かを測っていることになる。
    ///
    /// **統計量は診断値とそろえる。** `contour_roughness` を中央値から平均へ
    /// 変えたとき、ここだけ中央値のままにすると「輪郭の 1 割が大きく外れている」
    /// 状態が正解側では見えず、診断側にだけ出る。実測でも順位相関は
    /// ρ=0.72（中央値のまま）から ρ=0.83（平均にそろえた）へ上がった
    ///
    /// **床が合成シーンと外部素材で違う。** 合成シーンの `distance` は角丸矩形の
    /// 解析的な符号付き距離なので、輪郭のすぐ内側の画素でも 0.5px 前後の値を
    /// 持つ——完璧に解けても 0.4〜0.5 から下がらない。外部素材
    /// （`truth_from_alpha`）は正解アルファの二値輪郭からの距離変換なので、
    /// 輪郭画素そのものは 0 になる。**2 つの表の数字を直接比べないこと。**
    pub contour_error: f32,
    /// 境界から帯幅以内の予測前景画素のうち、**真の被覆率が 0** のものの割合。
    ///
    /// **`mask.rim_contamination` の正解版である。** 既存の `rim` は「背景色の
    /// まま不透明」を色で見ているが、こちらは正解の被覆率で見るので、
    /// 背景と見分けのつかない色でも取りこぼさない
    pub rim_truth: f32,
    /// 確定前景と指示された画素のうち、最終マスクで前景として残った割合
    /// (0.0-1.0)。指示が無ければ NaN。
    ///
    /// **「悪くなっていない」だけを見る判定は空振りする。** `eaten` が全設定で
    /// 0 なら `0 <= 0` しか検査しておらず、指示が届いているかどうかを何も
    /// 言っていない。ここは「渡した指示が守られたか」を直接問うので、
    /// 芯の判定（C1）や面積フィルタ（H1）が指示を握りつぶせば必ず 1.0 を割る
    pub forced_kept: f32,
    /// 確定背景と指示された画素のうち、最終マスクで背景のまま残った割合
    /// (0.0-1.0)。指示が無ければ NaN。
    ///
    /// **`forced_kept` の対である。** 片側だけを見ていると、境界処理が確定背景を
    /// 前景へ塗り替えても気づけない。境界帯は色だけを見て塗り直すので、
    /// 商品に囲まれた確定背景（`--bg-polygon` で中央を指した指示）や、
    /// トライマップの確定背景の縁がここで黙って埋まりうる。
    pub forced_bg_kept: f32,
}

fn luma(p: [u8; 4]) -> f32 {
    0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
}

/// 切り抜き結果を正解と突き合わせる。
pub fn measure_edges(
    truth: &EdgeTruth,
    output: &RgbaImage,
    mask: &kiri::cutout::Mask,
) -> EdgeMetrics {
    measure_edges_with(truth, output, mask, None, None)
}

/// `--bbox` や空間的な指示を与えて回した結果を突き合わせる。
///
/// 矩形の辺は輪郭として数えない。**`contour_roughness` / `rim_contamination` が
/// 同じ規約で数えているので、正解側だけ数えると比べる相手が違う。**
///
/// `constraints` は `forced_kept` を測るためだけに要る。指示そのものを
/// 正解として扱うわけではない——粗い指示は輪郭について何も言っていない。
pub fn measure_edges_with(
    truth: &EdgeTruth,
    output: &RgbaImage,
    mask: &kiri::cutout::Mask,
    bbox: Option<(u32, u32, u32, u32)>,
    constraints: Option<&kiri::cutout::Constraints>,
) -> EdgeMetrics {
    let (w, h) = (truth.image.width(), truth.image.height());

    // 左辺の中央付近で、真の輪郭とマスクの輪郭の距離を測る。
    // 真の輪郭は符号付き距離の符号反転位置から亜画素で補間する
    let cy = h / 2;
    let ry = (h as f32 * 0.34) as u32;
    let mut offsets = Vec::new();
    for y in (cy - ry / 2)..(cy + ry / 2) {
        let true_x = (1..w).find(|&x| truth.coverage[truth.index(x, y)] >= 0.5);
        let mask_x = (0..w).find(|&x| mask.get(x, y) >= 128);
        if let (Some(tx), Some(mx)) = (true_x, mask_x) {
            let d = truth.distance[truth.index(tx, y)];
            let dp = truth.distance[truth.index(tx - 1, y)];
            // 隣り合う 2 画素の距離が等しいと 0 で割る。合成シーンの距離場は
            // 解析的なので隣どうしが同じ値になることは無いが、**正解アルファ
            // から距離変換で組み立てた `EdgeTruth`（`truth_from_alpha`）は
            // 1px 刻みに量子化されている**ので、平らな段が普通に現れる。
            // そこは亜画素の補間をあきらめて画素の中心を採る
            let edge = if dp == d {
                tx as f32
            } else {
                (tx as f32 - 1.0) + dp / (dp - d) + 0.5
            };
            offsets.push(edge - mx as f32);
        }
    }
    let offset = offsets.iter().sum::<f32>() / offsets.len().max(1) as f32;

    let (mut rim, mut rim_n) = (0u32, 0u32);
    let (mut eaten, mut eaten_n) = (0u32, 0u32);
    let (mut mae, mut mae_n) = (0f32, 0u32);
    let (mut halo, mut halo_n) = (0f32, 0u32);
    let (mut white, mut white_n) = (0f32, 0u32);
    let (mut strap_kept, mut strap_n) = (0u32, 0u32);
    let (mut shadow_kept, mut shadow_n) = (0u32, 0u32);
    let (mut forced_kept, mut forced_n) = (0u32, 0u32);
    let (mut forced_bg_kept, mut forced_bg_n) = (0u32, 0u32);
    let (mut speckles, mut speckles_n) = (0u32, 0u32);
    let mut casts: Vec<f32> = Vec::new();

    // 各行の「商品そのものの色」。境界の彩度はこれと比べる。照明の傾きが
    // あるので、行ごとに内部の画素から取り直す。
    //
    // 1 点で代表させると、JPEG のリンギングとセンサーノイズで行ごとに数段
    // ふらつく。行の内部画素の中央値を採る
    let chroma =
        |p: [u8; 4]| f32::from(p[..3].iter().max().unwrap() - p[..3].iter().min().unwrap());
    let inner_chroma: Vec<f32> = (0..h)
        .map(|y| {
            let mut row: Vec<f32> = (0..w)
                .filter(|&x| {
                    let i = truth.index(x, y);
                    truth.coverage[i] == 1.0 && truth.distance[i] <= -4.0
                })
                .map(|x| chroma(truth.image.get_pixel(x, y).0))
                .collect();
            percentile(&mut row, 0.5)
        })
        .collect();

    for y in 0..h {
        for x in 0..w {
            let i = truth.index(x, y);
            let a = mask.get(x, y);
            let c = truth.coverage[i];
            let d = truth.distance[i];
            let fg = a >= 128;
            let lit = truth.shadow[i] < 0.02;

            if c == 0.0 && d <= 6.0 && lit {
                rim_n += 1;
                if fg {
                    rim += 1;
                }
            }
            if c == 1.0 && d >= -6.0 {
                eaten_n += 1;
                if !fg {
                    eaten += 1;
                }
            }
            if d.abs() <= 3.0 && lit {
                mae += (a as f32 / 255.0 - c).abs();
                mae_n += 1;
            }

            let p = output.get_pixel(x, y).0;
            let af = p[3] as f32 / 255.0;
            if c == 0.0 && d > 0.0 && d <= 4.0 && lit {
                halo += luma(p) * af;
                halo_n += 1;
            }
            if c == 1.0 && d >= -4.0 {
                let original = truth.image.get_pixel(x, y).0;
                let composited = luma(p) * af + 255.0 * (1.0 - af);
                white += (composited - luma(original)).abs();
                white_n += 1;
            }
            if d.abs() <= 6.0 && lit && a > 0 && a < 255 {
                let truth_chroma = inner_chroma[y as usize];
                if truth_chroma.is_finite() {
                    casts.push((chroma(p) - truth_chroma).abs());
                }
            }
            if truth.strap[i] {
                strap_n += 1;
                if fg {
                    strap_kept += 1;
                }
            }
            if truth.shadow[i] > 0.1 {
                shadow_n += 1;
                if fg {
                    shadow_kept += 1;
                }
            }
            if c == 0.0 && d > 8.0 && lit {
                speckles_n += 1;
                if fg {
                    speckles += 1;
                }
            }
            // 指示そのものが守られたか。正解とは無関係に、**渡した画素が
            // 指示どおりに残っているか**だけを問う。**両側を測る**——確定前景
            // だけを見ていると、境界処理が確定背景を前景へ塗り替えても気づけない
            match constraints.map(|k| k.at(x, y)) {
                Some(kiri::cutout::Constraint::ForcedFg) => {
                    forced_n += 1;
                    if fg {
                        forced_kept += 1;
                    }
                }
                Some(kiri::cutout::Constraint::ForcedBg) => {
                    forced_bg_n += 1;
                    if !fg {
                        forced_bg_kept += 1;
                    }
                }
                _ => {}
            }
        }
    }

    let ratio = |num: u32, den: u32| -> f32 {
        if den == 0 {
            f32::NAN
        } else {
            num as f32 / den as f32
        }
    };

    // 正解由来の 2 指標。**診断値と同じ輪郭画素・同じ帯**の上で測る。
    // 集合が違えば、相関しないのが実装の問題なのか測り方の問題なのか分からない
    let scale = kiri::cutout::diagnostics::scale_at_1000(w, h) as f32;
    let contour = kiri::cutout::diagnostics::contour_pixels(mask, bbox);
    let (mut contour_error, mut rim_truth) = (f32::NAN, f32::NAN);
    if !contour.is_empty() {
        let errors: Vec<f32> = contour
            .iter()
            .map(|&(x, y)| truth.distance[truth.index(x, y)].abs())
            .collect();
        contour_error = errors.iter().sum::<f32>() / errors.len() as f32 / scale;

        let band = kiri::cutout::diagnostics::rim_band(f64::from(scale)) as f32;
        let distance = kiri::cutout::diagnostics::contour_distance_px(w, h, &contour)
            .expect("輪郭画素があるので距離場は作れる");
        let (mut background_in_band, mut band_n) = (0u32, 0u32);
        for y in 0..h {
            for x in 0..w {
                let i = truth.index(x, y);
                if mask.get(x, y) < 128 || distance[i] > band {
                    continue;
                }
                band_n += 1;
                if truth.coverage[i] == 0.0 {
                    background_in_band += 1;
                }
            }
        }
        rim_truth = ratio(background_in_band, band_n);
    }

    EdgeMetrics {
        offset,
        rim: ratio(rim, rim_n.max(1)),
        eaten: ratio(eaten, eaten_n.max(1)),
        alpha_mae: mae / mae_n.max(1) as f32,
        halo: halo / halo_n.max(1) as f32,
        white_error: white / white_n.max(1) as f32,
        strap_kept: ratio(strap_kept, strap_n),
        shadow_kept: ratio(shadow_kept, shadow_n),
        speckles: ratio(speckles, speckles_n),
        cast: percentile(&mut casts, 0.9),
        contour_error,
        rim_truth,
        forced_kept: ratio(forced_kept, forced_n),
        forced_bg_kept: ratio(forced_bg_kept, forced_bg_n),
    }
}

/// 昇順に並べ替えてから分位点を引く。標本が無ければ NaN。
fn percentile(values: &mut [f32], q: f32) -> f32 {
    if values.is_empty() {
        return f32::NAN;
    }
    values.sort_by(f32::total_cmp);
    let idx = ((values.len() - 1) as f32 * q).round() as usize;
    values[idx]
}

/// 織り目のある布の上に濃色の商品を置いた画像。
///
/// 不織布・キャンバス地のように、**背景そのものが 1px あたり十数の変化を持つ**
/// 素材を模す。勾配の堤防はこの織り目に反応して背景の中で壁になる。
/// 周期 6px は実写（不織布）で堤防が壁として立った密度に合わせてある。
pub fn woven_background_image(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::new(width, height);
    let (x1, y1) = (width / 4, height / 4);
    let (x2, y2) = (width * 3 / 4, height * 3 / 4);
    for y in 0..height {
        for x in 0..width {
            let inside = (x1..x2).contains(&x) && (y1..y2).contains(&y);
            let p = if inside {
                Rgba([35, 35, 38, 255])
            } else {
                woven_pixel(x, y)
            };
            img.put_pixel(x, y, p);
        }
    }
    img
}

/// 織り目 1 画素ぶんの色。
///
/// `woven_background_image` と `woven_poisoned_scene` が**同じ織り目**を使うために
/// 切り出してある。片方だけ振幅や周期を変えると、「リポジトリ自身のテクスチャで
/// 破れた」という回帰テストの前提が静かに崩れる。
fn woven_pixel(x: u32, y: u32) -> Rgba<u8> {
    let k = std::f32::consts::TAU / 6.0;
    let t = 12.0 * (x as f32 * k).sin() * (y as f32 * k).sin();
    let v = |c: f32| (c + t).clamp(0.0, 255.0) as u8;
    Rgba([v(177.0), v(174.0), v(168.0), 255])
}

/// `bleeding_product_scene` と同じ汚染構図を、**リポジトリ自身の織り目の上**に
/// 置いたシーン。
///
/// **今回いちばん重い事実は「リポジトリ自身のテクスチャで規則が破れた」ことである。**
/// 外周統計から汚染を当てる旧規則（外周 ΔE の `p50` が 5 未満かつ `p90` が 15 超）は、
/// 無地の背景でしか成立しなかった。織り目があると `p50` が 6.3 まで上がって
/// 判定が素通しし、画面の 35% を占める物体を丸ごと外した矩形を
/// `confidence: high` で勧めた。
///
/// **必ず 600px 以上で使うこと。** 主体は長辺 250px へ縮小してから測るので、
/// 小さい画像ではこの経路（縮小 → Lanczos3 のリンギング）を踏まない。
///
/// 実測（600x600）: 外周ΔE p50 6.30 / p90 17.74、area 0.100 / capture 0.962 と
/// 両方の条件を通ってしまう。弾けるのは leftover 35.3% だけである。
pub fn woven_poisoned_scene(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            img.put_pixel(x, y, woven_pixel(x, y));
        }
    }
    // 汚染する物体の色は、**織り目の地色 (177,174,168) から見て**
    // `bleeding_product_scene` の灰色が白地から離れているのと同じくらい離す。
    // 地色が違うのに同じ RGB を使うと、外周 ΔE も leftover も別物になり、
    // 「同じ構図」を再現したことにならない
    let edge = width * 35 / 100;
    for y in 0..height {
        for x in 0..edge {
            img.put_pixel(x, y, Rgba([120, 120, 120, 255]));
        }
    }
    let (x1, y1) = (width * 62 / 100, height * 62 / 100);
    let (x2, y2) = (width * 93 / 100, height * 93 / 100);
    for y in y1..y2 {
        for x in x1..x2 {
            img.put_pixel(x, y, Rgba([35, 35, 38, 255]));
        }
    }
    img
}

/// 白背景の中央に商品、下端いっぱいに影の帯を敷いたシーン。
///
/// **偽陽性の対照である。** 帯は外周に掛かるので外周 ΔE を跳ね上げる
/// （実測 800x800 で p50 0.00 / p90 17.7）が、**主体の検出は完璧に成功して
/// いる**（area 14.1% / capture 98.1%）。旧規則はこれを汚染と読んで Low へ落とし、
/// `cutout` の警告を `BBOX_RECOMMENDED` から `SUBJECT_TOUCHES_EDGE`
/// ——誤診として潰したはずのもの——へ戻していた。
///
/// 新しい規則では、矩形の外に残るのは帯だけ（leftover 3.1%）なので High のまま。
/// `band` は帯の明度で、小さいほど背景から遠い（200 で ΔE 約 18）。
pub fn shadow_band_scene(width: u32, height: u32, band: u8) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([250, 250, 248, 255]));
    let band_top = height * 96 / 100;
    for y in band_top..height {
        for x in 0..width {
            img.put_pixel(x, y, Rgba([band, band, band.saturating_sub(2), 255]));
        }
    }
    let (x1, y1) = (width * 31 / 100, height * 31 / 100);
    let (x2, y2) = (width * 69 / 100, height * 69 / 100);
    for y in y1..y2 {
        for x in x1..x2 {
            img.put_pixel(x, y, Rgba([40, 40, 44, 255]));
        }
    }
    img
}

/// 大きな物体が画面外へ抜け、外周の閾値を汚染するシーン。
///
/// **必ず 600px 以上で使うこと。** 主体の推定は長辺 250px へ縮小してから測るので、
/// 200px の画像ではこの経路（縮小 → Lanczos3 のリンギング）を一切踏まない。
///
/// 左端から `width * 0.35` までを灰色の物体が占め、上下左右のうち 3 辺に掛かる
/// ので、外周サンプルの 1 割を軽く超える。すると外周 ΔE の p90 がその灰色の
/// 色差を指し、主体の閾値がそこまで引き上げられる。**灰色の物体は自分で作った
/// 閾値を越えられない。** 代わりに残るのは、灰色よりずっと濃い右下の小さな
/// 四角と、縮小が輪郭に残す 1px のリンギングだけになる。
///
/// リンギングがほぼ全部なので `capture_ratio` は 1.0 近くに張り付く。
/// **誤検出を弾くはずの捕捉率が、この構図では誤検出を後押しする向きに反転する。**
/// 助言に従えば、画面の 3 分の 1 を占める物体が丸ごと消える。
///
/// 実測（600x600）: 外周ΔE p50 0.0 / p90 36.2、bbox は灰色の物体を完全に外す。
pub fn bleeding_product_scene(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([250, 250, 248, 255]));
    let edge = width * 35 / 100;
    for y in 0..height {
        for x in 0..edge {
            img.put_pixel(x, y, Rgba([150, 150, 150, 255]));
        }
    }
    let (x1, y1) = (width * 62 / 100, height * 62 / 100);
    let (x2, y2) = (width * 93 / 100, height * 93 / 100);
    for y in y1..y2 {
        for x in x1..x2 {
            img.put_pixel(x, y, Rgba([40, 40, 44, 255]));
        }
    }
    img
}

/// 明度が上下で大きく違う背景の上に、横長の商品を置いたシーン。
///
/// **実写（白い不織布の上の黒いリモコン）で起きた誤診を合成で再現する。**
/// 背景が単色でないので外周からのフィルが背景を消しきれず、背景側が前景として
/// 残ったまま画像の端に達する。`touches_edge` は true になるが、**商品は
/// 見切れていない**。この状態を「商品が見切れている可能性があります」と
/// 報せるのが誤診で、正しくは bbox を勧めるべき局面である。
///
/// 実測（300x300）: uniformity 0.50 / foreground_ratio 0.60 / touches_edge true。
pub fn split_background_scene(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            // 上半分と下半分で明度を大きく変える。外周の帯が 2 色になるので
            // uniformity が 0.5 前後まで落ちる
            let v: u8 = if y < height / 2 { 245 } else { 165 };
            img.put_pixel(x, y, Rgba([v, v, v.saturating_sub(4), 255]));
        }
    }
    // 画像の左右端すれすれまで伸びる帯状の商品。実写のリモコンと同じ構図で、
    // 商品自体は外周に接していない
    let (y1, y2) = (height * 2 / 5, height * 3 / 5);
    for y in y1..y2 {
        for x in 5..width - 5 {
            img.put_pixel(x, y, Rgba([30, 30, 34, 255]));
        }
    }
    img
}

/// **セグメンテーションモデルが対象を掴めない構図**を合成で作る。
///
/// 実写キーボード（暗い机の上の黒いキーボード）で起きたことの縮小版である。
/// ISNet は暗く平坦なキーキャップを確率ほぼ 0 で返すが、それは商品の枠に
/// 囲まれているので確定背景にはできない（`segment::reachable_from_the_border`）。
/// 結果として画像の大半が**不明のまま**残り、`SEGMENT_UNCERTAIN` が出る。
///
/// **しきい値（`SEG_UNCERTAIN_WARN` = 0.3）を越える材料がこれしかない。**
/// 単色背景の合成商品ではモデルが素直に言い切ってしまい、不明の帯は 5% 程度
/// にしかならない。警告が出る側の挙動を確かめるには、モデルが迷う画像が要る。
///
/// 実測（256x256、ISNet）: 確定前景 0.0% / 確定背景 17.3% / 不明 82.7%。
pub fn dense_key_grid(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([70, 66, 60, 255]));
    let (x0, x1) = (width / 24, width - width / 24);
    let (y0, y1) = (height / 10, height - height / 10);
    let pitch = (width / 16).max(2);
    let cap = pitch - pitch / 5;
    for y in y0..y1 {
        for x in x0..x1 {
            let key = (x - x0) % pitch < cap && (y - y0) % pitch < cap;
            let v = if key {
                Rgba([24, 24, 26, 255])
            } else {
                Rgba([48, 48, 52, 255])
            };
            img.put_pixel(x, y, v);
        }
    }
    img
}

/// 画面の下端で見切れた商品。**照明場が商品を学んでしまう構図**である。
///
/// 商品は横 15%〜85%、縦は下端から `depth`% を占める。下辺の 70% がまるごと
/// 商品の内部になるので、外周の帯（短辺の 3%）の **17.5% が商品**になる。
/// 場の材料の第一は帯なので、門を掛けなければ場はそこで商品の色を背景として
/// 学び、見切れた部分がまるごと消える。
///
/// **EC でいちばん多い構図である。** 正解の前景比率は `0.70 * depth / 100`
/// ちょうどで、1 色モデル（`flat`）はこれを正しく返す。
///
/// `gradient` は背景に掛ける照明の傾き（左上と右下の明度係数）。`None` なら
/// 真っ平らな白背景で、外周 ΔE の p50 は 0.0 になる——**倍率だけの門では
/// 閉じきってしまう**ので、門に下限が要ることの根拠になるシーンである。
pub fn cropped_product_scene(
    width: u32,
    height: u32,
    depth: u32,
    gradient: Option<(f32, f32)>,
) -> RgbaImage {
    let mut img = RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let k = match gradient {
                None => 1.0,
                Some((from, to)) => {
                    let t = (x as f32 / width as f32 + y as f32 / height as f32) / 2.0;
                    from + (to - from) * t
                }
            };
            let v = |c: f32| (c * k).round().clamp(0.0, 255.0) as u8;
            img.put_pixel(x, y, Rgba([v(250.0), v(250.0), v(248.0), 255]));
        }
    }
    let (x1, x2) = (width * 15 / 100, width * 85 / 100);
    let y1 = height - height * depth / 100;
    for y in y1..height {
        for x in x1..x2 {
            img.put_pixel(x, y, Rgba([40, 40, 44, 255]));
        }
    }
    img
}

/// 4 辺すべてへ抜ける大きな商品。
///
/// 画像より一回り大きい円（半径は短辺の 0.525 倍）を中央に置く。各辺の
/// 3 割ほどが商品になるので外周の中央値は背景のままだが、**帯の材料の
/// 大半は商品**になる。門を通った材料が痩せきったときに場を諦める規則
/// （`MIN_BAND_MATERIAL`）が効く唯一のシーンである。
///
/// 正解の前景比率は円と矩形の交わりで 0.846。
pub fn oversized_product_scene(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([250, 250, 248, 255]));
    let (cx, cy) = (width as f64 / 2.0, height as f64 / 2.0);
    let r = f64::from(width.min(height)) * 0.525;
    for y in 0..height {
        for x in 0..width {
            let dx = f64::from(x) + 0.5 - cx;
            let dy = f64::from(y) + 0.5 - cy;
            if dx * dx + dy * dy <= r * r {
                img.put_pixel(x, y, Rgba([40, 40, 44, 255]));
            }
        }
    }
    img
}

/// 白背景に「ほぼ白い商品」を置いた、切り抜きの最難ケース。
///
/// 商品本体と背景の色差はごくわずかで、両者を分ける手がかりは商品の輪郭に
/// 生じるわずかな陰影だけになる。実写のライティングでは必ず生じるもの。
pub fn light_product_image(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([250, 250, 249, 255]));
    let (x1, y1) = (width / 4, height / 4);
    let (x2, y2) = (width * 3 / 4, height * 3 / 4);

    for y in y1..y2 {
        for x in x1..x2 {
            // 縁 2px だけ陰影を入れる。ここが唯一の手がかりになる。
            // 236 は背景(250)との色差が ΔE 5 程度しかなく、既定の許容量 12 では
            // 色だけでは止まらない。1px あたり 14 の急峻な変化があることだけが
            // 商品の輪郭である証拠になる
            let on_edge = x < x1 + 2 || y < y1 + 2 || x >= x2 - 2 || y >= y2 - 2;
            let c = if on_edge { 236 } else { 242 };
            img.put_pixel(x, y, Rgba([c, c, c - 2, 255]));
        }
    }
    img
}

/// `subject` の較正に使う 13 シーンのうち、合成で作れる 11 枚。
///
/// **`docs/commands/02-info.md` と `subject.rs` の較正表はこの一覧から取り直す。**
/// 表の数値が
/// どの画像から出たのかを、コミットの外に置かないためである。残り 2 枚は
/// 実写（不織布の上のリモコン / 暗い机の上のキーボード）で、リポジトリには
/// 置けないので報告のときに手で回す。
///
/// 返すのは (名前, 画像, 正しい判定)。**正しい判定は人が決める**——
/// 「その矩形に従って切り抜いてよいか」であって、実装が返した値ではない。
pub fn subject_scenes() -> Vec<(&'static str, RgbaImage, bool)> {
    vec![
        (
            "画面外へ抜ける大きな物体",
            bleeding_product_scene(600, 600),
            false,
        ),
        (
            "同じ構図を織り目の上に置いたもの",
            woven_poisoned_scene(600, 600),
            false,
        ),
        (
            "画面の 4 割を占める物体だけ",
            bleeding_slab_scene(800, 800, 40),
            false,
        ),
        ("下端に影の帯", shadow_band_scene(800, 800, 220), true),
        (
            "下端に境界すれすれの帯",
            shadow_band_scene(800, 800, 205),
            true,
        ),
        ("左辺に小道具", prop_scene(800, 800), true),
        ("なだらかな勾配の背景", ramp_scene(800, 800), true),
        ("きれいなスタジオ背景", studio_scene(800, 800), true),
        ("白地に淡色の商品", pale_product_scene(800, 800), true),
        ("広い落ち影", wide_shadow_scene(800, 800), true),
        ("商品が 2 つ", two_product_scene(800, 800), false),
    ]
}

/// 白背景の中央に置く標準の商品（画面の 31%〜69%）。
///
/// 較正の 11 枚のうち 6 枚がこの商品を共有する。**同じ商品を使うことが要点**
/// ——面積や捕捉率が動いたときに、それが商品のせいか背景のせいかを分けられる。
fn put_product(img: &mut RgbaImage, colour: [u8; 3]) {
    let (w, h) = (img.width(), img.height());
    let (x1, y1) = (w * 31 / 100, h * 31 / 100);
    let (x2, y2) = (w * 69 / 100, h * 69 / 100);
    for y in y1..y2 {
        for x in x1..x2 {
            img.put_pixel(x, y, Rgba([colour[0], colour[1], colour[2], 255]));
        }
    }
}

/// 左端から画面の `percent`% を占める物体が、上下左の 3 辺へ抜けるシーン。
///
/// **外周サンプルの 1 割を軽く超える**ので、外周 ΔE の p90 がその物体の色差を
/// 指す。物体は自分で作った閾値を越えられず、残るのは縮小のリンギングだけに
/// なる——`capture_ratio` が 1.0 へ張り付き、誤検出を弾くはずの捕捉率が
/// 誤検出を後押しする向きに反転する。弾けるのは `leftover_ratio` だけである。
fn bleeding_slab_scene(width: u32, height: u32, percent: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([250, 250, 248, 255]));
    for y in 0..height {
        for x in 0..width * percent / 100 {
            img.put_pixel(x, y, Rgba([150, 150, 150, 255]));
        }
    }
    img
}

/// 白背景に淡色（輪郭 ΔE 9.5）の商品。kiri の看板ケース。
///
/// `light_product_image` ではない。あちらは輪郭のコントラストが ΔE 5 しかなく、
/// 主体検出の閾値の下限（`UNIFORM_DELTA_E`）をそもそも越えないので
/// `subject` が `null` になる——較正表の行として意味を持たない
fn pale_product_scene(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([250, 250, 248, 255]));
    put_product(&mut img, [232, 232, 230]);
    img
}

/// 中央の商品 + 左辺に写り込んだ小道具。
fn prop_scene(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([250, 250, 248, 255]));
    for y in height * 20 / 100..height * 45 / 100 {
        for x in 0..width * 6 / 100 {
            img.put_pixel(x, y, Rgba([120, 116, 110, 255]));
        }
    }
    put_product(&mut img, [40, 40, 44]);
    img
}

/// なだらかな照明の勾配を持つ背景 + 中央の商品。
fn ramp_scene(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let t = (x as f32 / width as f32 + y as f32 / height as f32) / 2.0;
            let v = (215.0 + 40.0 * t).round().clamp(0.0, 255.0) as u8;
            img.put_pixel(x, y, Rgba([v, v, v.saturating_sub(2), 255]));
        }
    }
    put_product(&mut img, [40, 40, 44]);
    img
}

/// きれいな無地背景 + 中央の商品。較正の基準点。
fn studio_scene(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([250, 250, 248, 255]));
    put_product(&mut img, [40, 40, 44]);
    img
}

/// 商品の下に広い落ち影。影は外周には届かない。
fn wide_shadow_scene(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([250, 250, 248, 255]));
    let (cx, cy) = (width as f32 / 2.0, height as f32 * 0.72);
    let (rx, ry) = (width as f32 * 0.32, height as f32 * 0.10);
    for y in 0..height {
        for x in 0..width {
            let sx = (x as f32 + 0.5 - cx) / rx;
            let sy = (y as f32 + 0.5 - cy) / ry;
            let v = 1.0 - (sx * sx + sy * sy);
            if v <= 0.0 {
                continue;
            }
            let k = 1.0 - v.min(1.0) * 0.30;
            let p = img.get_pixel(x, y).0;
            img.put_pixel(
                x,
                y,
                Rgba([
                    (f32::from(p[0]) * k) as u8,
                    (f32::from(p[1]) * k) as u8,
                    (f32::from(p[2]) * k) as u8,
                    255,
                ]),
            );
        }
    }
    put_product(&mut img, [40, 40, 44]);
    img
}

/// 同じ大きさの商品が 2 つ離れて置かれた構図。どちらを囲んでも取りこぼす。
fn two_product_scene(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([250, 250, 248, 255]));
    for (x1, x2) in [
        (width * 8 / 100, width * 38 / 100),
        (width * 62 / 100, width * 92 / 100),
    ] {
        for y in height * 35 / 100..height * 65 / 100 {
            for x in x1..x2 {
                img.put_pixel(x, y, Rgba([40, 40, 44, 255]));
            }
        }
    }
    img
}

/// 立てると、字体が無いときに字体を要する検査を飛ばさずに落とす環境変数
/// （`any_font`）。文書が名指しする綴りなので定数で置く。
pub const KIRI_REQUIRE_FONT: &str = "KIRI_REQUIRE_FONT";

/// `chars` を**実際に描ける**システムの字体を 1 つ借りる。無ければ `None`。
///
/// 字体はリポジトリに置いていない（`tests/compose.rs` の doc）。返すのは
/// 「この機械に在る family」で、どれが在るかは機械ごとに違うので、借りた側は
/// 字体の綴りに依存する数を表明しない。
///
/// **グリフの有無まで見る。** 1 面目をそのまま採ると記号だけの字体を掴むことが
/// あり、そのとき文字は豆腐にも成らずに消える。
///
/// # 飛ばしたことを黙らない
///
/// 字体が無ければ、字体を要する検査は飛ぶ。**飛んだことが stderr に出ないと、
/// 字体の無い CI で検査が 1 本も走っていないのに緑が並ぶ。** `KIRI_REQUIRE_FONT=1`
/// なら飛ばさずに落とす——CI は字体を入れたうえでこれを立てる
/// （`.github/workflows/ci.yml`）。
pub fn any_font(chars: &[char]) -> Option<String> {
    let found = find_font(chars);
    if found.is_none() {
        let required = std::env::var(KIRI_REQUIRE_FONT).is_ok_and(|v| v == "1");
        assert!(
            !required,
            "KIRI_REQUIRE_FONT=1 だが {chars:?} を描ける字体がシステムに無い"
        );
        eprintln!(
            "字体が無いので、{chars:?} を要する検査を飛ばす（KIRI_REQUIRE_FONT=1 で落とせる）"
        );
    }
    found
}

fn find_font(chars: &[char]) -> Option<String> {
    let mut db = resvg::usvg::fontdb::Database::new();
    db.load_system_fonts();
    let ids: Vec<_> = db
        .faces()
        .map(|f| (f.id, f.families.first().map(|(n, _)| n.clone())))
        .collect();
    ids.into_iter().find_map(|(id, family)| {
        let family = family?;
        let draws = db.with_face_data(id, |data, index| {
            use skrifa::MetadataProvider;
            skrifa::FontRef::from_index(data, index)
                .map(|f| {
                    let charmap = f.charmap();
                    chars.iter().all(|&c| charmap.map(c).is_some())
                })
                .unwrap_or(false)
        })?;
        draws.then_some(family)
    })
}

// ---------------------------------------------------------------------------
// `kiri compose` の統合テスト（`tests/compose.rs` / `tests/compose_font.rs`）が
// 共に使う口
// ---------------------------------------------------------------------------

pub fn kiri() -> assert_cmd::Command {
    assert_cmd::Command::new(env!("CARGO_BIN_EXE_kiri"))
}

pub fn json_stdout(output: &std::process::Output) -> serde_json::Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("stdout が JSON として解釈できません: {e}\n---\n{stdout}"))
}

pub fn write_spec(dir: &Path, json: &str) -> PathBuf {
    let path = dir.join("layout.json");
    std::fs::write(&path, json).unwrap();
    path
}

pub fn compose(spec: &Path, out: &Path, extra: &[&str]) -> std::process::Output {
    let mut args = vec![
        "compose",
        spec.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--json",
    ];
    args.extend_from_slice(extra);
    kiri().args(&args).output().unwrap()
}

pub fn layer<'a>(report: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
    report["layers"]
        .as_array()
        .expect("layers が配列")
        .iter()
        .find(|l| l["id"] == id)
        .unwrap_or_else(|| panic!("レイヤ '{id}' が結果に無い: {report}"))
}

/// CLI を通した実写のベンチ（`print_the_external_cli_bench`）に足す経路。
///
/// `;` 区切りで、各々は `kiri cutout` に足す空白区切りの引数。`{name}` は素材の
/// 名前に、`{dir}` は `KIRI_BENCH_DIR` に置き換わる。
pub const KIRI_BENCH_VARIANTS: &str = "KIRI_BENCH_VARIANTS";

/// 正解に対する**面の誤差**。輪郭の近傍ではなく、商品の面をどれだけ失い、
/// 背景の面をどれだけ残したかを測る。
///
/// **`EdgeMetrics` は輪郭の数 px しか見ない**（`eaten` は縁から 6px まで、
/// `rim` は帯の中だけ）。色のフィルが狭い口から商品の内側へ数十 px 食い込む
/// 「えぐれ」は、縁の指標をほとんど動かさずに商品の形を壊す。
/// `mask.contour_roughness` も細かいギザギザを測る量で、えぐれを埋めると
/// かえって悪化することがある（実写のキーボードで 0.39 → 0.47）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegionMetrics {
    /// 商品の面のうち失われた割合(0.0-1.0)。分母は正解の商品の画素数
    pub lost: f32,
    /// 背景の面のうち前景として残った量の、商品の面に対する割合(0.0-1.0 超もありうる)。
    /// 分母を商品にそろえるのは、`lost` と同じ単位で並べるため
    pub leaked: f32,
    /// **外から食い込んだ**欠けの、いちばん深い点の深さ(px、長辺 1000px 換算)。
    ///
    /// 商品の内側に孤立した穴は数えない——それは別の欠陥（面の穴）で、深さを
    /// 「縁からの距離」で測ると、中央の 1 画素の穴が最悪の値になってしまう。
    /// 外周から背景をたどって届く欠けだけを見る。
    ///
    /// `REGION_MARGIN` は引いていない。正解の縁のずれ（2px ほど）はそのまま乗る
    pub gouge: f32,
}

/// 縁の位置の不確かさとして、面の指標から外す幅(px、長辺 1000px 換算)。
///
/// 手で起こした正解の縁は数 px ずれる。その帯を数えると、指標が正解の
/// 誤差を測ることになる
pub const REGION_MARGIN: f32 = 2.0;

/// 切り抜いたマスクを正解と面で突き合わせる。
pub fn measure_regions(truth: &EdgeTruth, mask: &kiri::cutout::Mask) -> RegionMetrics {
    let (w, h) = (truth.image.width(), truth.image.height());
    assert_eq!(
        (mask.width(), mask.height()),
        (w, h),
        "マスクと正解の寸法が違う（--canvas など寸法を変える指定は測れない）"
    );
    let scale = w.max(h) as f32 / 1000.0;
    let margin = REGION_MARGIN * scale;
    let n = (w as usize) * (h as usize);
    let fg: Vec<bool> = mask.as_slice().iter().map(|&a| a >= 128).collect();

    let (mut product, mut lost, mut leaked) = (0u64, 0u64, 0u64);
    for (&d, &kept) in truth.distance.iter().zip(&fg) {
        if d <= -margin {
            product += 1;
            if !kept {
                lost += 1;
            }
        } else if d >= margin && kept {
            leaked += 1;
        }
    }

    // 外周から、前景でない画素を 4 近傍でたどる。届いた画素のうち商品の
    // 内側にあるものが「外から食い込んだ欠け」である
    let mut seen = vec![false; n];
    let mut queue = std::collections::VecDeque::new();
    let push = |i: usize, seen: &mut Vec<bool>, queue: &mut std::collections::VecDeque<usize>| {
        if !fg[i] && !seen[i] {
            seen[i] = true;
            queue.push_back(i);
        }
    };
    let (wu, hu) = (w as usize, h as usize);
    for x in 0..wu {
        push(x, &mut seen, &mut queue);
        push((hu - 1) * wu + x, &mut seen, &mut queue);
    }
    for y in 0..hu {
        push(y * wu, &mut seen, &mut queue);
        push(y * wu + wu - 1, &mut seen, &mut queue);
    }
    let mut deepest = 0f32;
    while let Some(i) = queue.pop_front() {
        deepest = deepest.max(-truth.distance[i]);
        let (x, y) = (i % wu, i / wu);
        if x > 0 {
            push(i - 1, &mut seen, &mut queue);
        }
        if x + 1 < wu {
            push(i + 1, &mut seen, &mut queue);
        }
        if y > 0 {
            push(i - wu, &mut seen, &mut queue);
        }
        if y + 1 < hu {
            push(i + wu, &mut seen, &mut queue);
        }
    }

    let product = product.max(1) as f32;
    RegionMetrics {
        lost: lost as f32 / product,
        leaked: leaked as f32 / product,
        gouge: (deepest / scale).max(0.0),
    }
}
