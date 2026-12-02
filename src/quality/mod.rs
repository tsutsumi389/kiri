//! 素材そのものの出来を測る（画質ゲート、Phase 38）。
//!
//! 切り抜きの診断（`cutout::diagnostics`）は「切り方」を採点するが、**素材が
//! 最初からぼけている・拡大されている・JPEG で潰れている**ことは見ていない。
//! 輪郭がどれほどきれいに切れても、ピンボケの素材から出た成果物はピンボケである。
//! ここでは 3 つを測り、機械可読な警告と次の一手を返す。
//!
//! - **立ち上がり幅**（`edge_spread`）——商品の輪郭と内部の強いエッジの 10–90% の幅。
//!   ピンボケは「エッジがあればその鋭さ」で測る。分散や勾配エネルギーは
//!   模様の無い商品（白いマグ）で鮮明でも小さいので使わない
//! - **実効解像度**（`effective_long_side`）——原寸のタイルのパワースペクトルが
//!   低域から 25dB 落ちる周波数。拡大済みの素材は画素数があっても高域が無い
//! - **JPEG のブロック**（`jpeg_blocking`）——8x8 格子の境の段差と中の段差の比
//!
//! **kiri は直さない。** 撮り直しも元ファイルの取り寄せも kiri の外の手である。
//! ここがやるのは測って、どこが・どれだけ悪いかを返すことだけである。
//!
//! # 決定性
//!
//! 並列は rayon で、浮動小数を足す箇所は並列の外（行・列ごとの結果を順に
//! 連結してから整列する）か、整数の和である。同じ画素からは同じ値が出る。
//!
//! 測定の根拠と掃引表は docs/phases/19-phase-38.md にある。

pub mod blocking;
pub mod luma;
mod report;
pub mod spectrum;
pub mod spread;

use image::RgbaImage;
use rayon::prelude::*;

use crate::cutout::Mask;
use crate::cutout::regions::{self, Grid, Measure, Region, Tally};
use luma::scan;
use spread::{EdgeSample, edge_samples};

/// ぼけたエッジとみなす立ち上がり幅（長辺 1000px 換算の px）。
///
/// 鮮明な実写のエッジは 0.8 前後（中位値）、σ 1px@1000 のガウスぼかしで 2.5 前後に
/// なる。表は docs/phases/19-phase-38.md。
pub const BLUR_WIDTH_AT_1000: f64 = 2.0;

/// ぼけたエッジとみなすのに要る、**測った面**（`luma::WorkLuma`）での幅の下限(px)。
///
/// 素材の px ではない。測った面は素材を整数倍（`luma::work_factor`）で縮めた
/// ものなので、倍率 3 の 24.5MP では測った面の 3.5px が素材の 10.5px にあたる。
/// 倍率 1（長辺 3000px 未満）なら素材の px と同じである。
///
/// **小さい素材を守るための下限である。** 縮めただけの鮮明な素材は、測った面で
/// 1.5px 前後（画素の格子そのもの）。スマートフォンの写真を拡大縮小せずに
/// 切り出した素材は、画素の単位で既に柔らかく 2.5〜3px ある（12MP / 24.5MP の
/// 実写）。どちらも長辺 1000px 換算では 2.0 を超えうる（長辺 1200px の切り出しで
/// 2.5 前後）ので、換算の幅だけで判定するとぼけと呼ぶ。2.5 では実写の 1200px の
/// 切り出しで `blurred_share` 0.30〜0.48 が出た（レビュー H1）。3.0 と
/// `CELL_BLURRED_FRACTION` 0.75 の組で 0.01〜0.05、同じ切り出しを σ1（長辺 1000px
/// 換算）でぼかした版は 0.41〜0.53。3.5 にするとそのぼかした版が 0.08〜0.14 に落ちる
pub const BLUR_WIDTH_MIN_PX: f64 = 3.0;

/// セルを「ぼけている」と言うのに要る、ぼけたエッジの割合（これを超える）。
///
/// **ピンボケはセルの中のエッジを残らずぼかすが、柔らかい中身（丸みのある側面の
/// 陰影、光沢、接地影）は一部のエッジだけを広げる。** 過半数（0.5）で数えていた
/// 版は、実写リモコンを拡大縮小せずに 1800px で切り出した素材で、側面の陰影の
/// 並ぶ下縁が過半数を超えて `blurred_share` 0.32〜0.40 を出した（レビュー H1）。
/// 0.75 で 0.14、同じ切り出しを σ1 でぼかした版は 0.86 のまま
pub const CELL_BLURRED_FRACTION: f64 = 0.75;

/// セルを「ぼけている」と言うのに要るエッジの本数。
pub const MIN_CELL_EDGES: u64 = 16;

/// `blurred_share` を出すのに要る、測れたセルの数。
pub const MIN_CELLS: usize = 4;

/// この値を超える `blurred_share` で `SOURCE_BLURRY` を出す。
///
/// 鮮明側の最大は 0.07（実写を長辺 1000px へ縮めた版）で 3.6 倍の余裕。劣化側で
/// 最も近いのは左半分だけぼかした実写キーボード（`cutout` のマスクで 0.34、1.35 倍）
/// で、全体のぼけ（σ 1px@1000）は 0.95 以上。全体の中位値ではなくセルの割合で
/// 決めるのは、**部分的なボケ（被写界深度）が最も普通だから**である——左半分の
/// ボケでも `edge_spread` は 0.80 のまま動かない
pub const BLURRED_SHARE_WARN: f64 = 0.25;

/// 実効解像度の打ち切りとみなす、低域からの落ち(dB)。
pub const CUTOFF_DB: f64 = 25.0;

/// この値を下回る `effective_ratio` を拡大済みとみなす。
///
/// 縮めただけの実写（2000px）は 0.93、2 倍に拡大した版は 0.51〜0.56。**比だけでは
/// 決められない**——実写の原寸（スマートフォンの 12MP / 24.5MP）も 0.52〜0.59 で、
/// 中身が画素数ほど細かくない。分けているのは `EFFECTIVE_LONG_SIDE_WARN` である
pub const EFFECTIVE_RATIO_WARN: f64 = 0.75;

/// 拡大の痕跡とみなす高域の強さの上限（低域の基準に対する dB）。
///
/// **比だけでは拡大と実写を分けられない**（実写の原寸と切り出しは 0.52〜0.62、
/// 2 倍の拡大は 0.44〜0.59 で重なる。レビュー H1）。補間は元の画素のナイキストより
/// 上を空にするので、ナイキストの 3/4 より上の平均（`high_band_db`）が落ちる。
/// 実写は原寸・切り出し・縮小のどれも -16.5〜-36.0、拡大した版は -43.2〜-49.1 で、
/// あいだの -40 に置いた。**拡大した後に JPEG で保存し直した素材は、圧縮の雑音が
/// 高域を埋めて -34.5〜-41.1 になり、多くは見逃す**——誤って警告するより
/// 見逃すほうを選んだ（EC の素材は切り出しが普通である）
pub const HIGH_BAND_FLOOR_DB: f64 = -40.0;

/// 拡大済みでも、実効の長辺がこれ以上あれば警告しない(px)。
///
/// `profile::CANVAS_LADDER` の 2 段目。これだけあれば 1500 の段を、中身を
/// 引き伸ばさずに埋められる。
pub const EFFECTIVE_LONG_SIDE_WARN: u32 = 1500;

/// この値を超える `jpeg_blocking` で `SOURCE_JPEG_BLOCKING` を出す。
///
/// **余裕がいちばん薄い。** 鮮明側の最大は品質 95 の実写リモコン（sips の JPEG）の
/// 1.56、劣化側の最小は品質 75 で再圧縮した版の 1.98 で、その幾何平均に置いた
/// （両側とも 1.12 倍）。品質 75 と 95 のあいだは内容で動くので、品質 85〜90 の
/// 素材は出たり出なかったりする
pub const JPEG_BLOCKING_WARN: f64 = 1.75;

/// `SOURCE_JPEG_BLOCKING` を出すのに要る `jpeg_blocking_step`（輝度）。
///
/// **比だけでは、完全に平らな合成画像で誤る。** 背景が平らな合成画像を JPEG に
/// すると、格子の中の段差がほぼ 0 になり、輝度 0.6 の段差で比が 13 になる
/// （`tests/cli.rs` の合成の素材）。人の目に見えるのは段差そのものなので、
/// 絶対の大きさも併せて見る。実写の JPEG 品質 75 は 1.25〜2.15、品質 90〜95 は
/// 0.68〜1.09 で、品質 90〜95 を分けているのは比のほうである
pub const JPEG_STEP_MIN: f64 = 1.0;

/// この値を超える `output_scale` で `OUTPUT_UPSCALED` を出す。
///
/// **実写を守るための値である。** 実写リモコン（中身は画素の 0.52）を
/// `--auto --profile amazon` でキャンバス 3000 へ 0.63 倍で置くと、中身の倍率は 1.21 に
/// なる。1.2 では鮮明な実写で出た。2 倍に拡大した版を同じ規格で置くと 1.57〜1.81
pub const OUTPUT_SCALE_WARN: f64 = 1.50;

/// スペクトルを測るタイルの最大数。
pub const MAX_TILES: usize = 64;

/// タイルの中心の候補にする、段差の大きいエッジの本数。
///
/// 重なるタイルは捨てるので、64 枚を取るのに要る候補は 64 本より多い。
/// 1 本のエッジは走査線ごとに拾われ、64px のタイル 1 枚に数十本が入る。
/// 4096 本あれば 64 枚に足りる（足りなければ取れた枚数で測る）
const TILE_CANDIDATES: usize = 4096;

/// 商品の面をどこから取ったか。結果 JSON の `quality.measured_on`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// 切り抜きの最終マスクの前景（`cutout`）
    Mask,
    /// 色（またはモデル）で見立てた主体の矩形（`info`、信頼度 High のとき）
    Subject,
    /// 画像のアルファ（透過を持つ完成品、`lint`）
    Alpha,
    /// 画像全体（主体を見立てられなかったとき）
    Image,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Mask => "mask",
            Source::Subject => "subject",
            Source::Alpha => "alpha",
            Source::Image => "image",
        }
    }
}

/// どこを商品として測るか。
pub enum Area<'a> {
    Mask(&'a Mask),
    /// 両端を含む `[x1, y1, x2, y2]`
    Rect([u32; 4]),
    Alpha,
    Image,
}

impl Area<'_> {
    fn source(&self) -> Source {
        match self {
            Area::Mask(_) => Source::Mask,
            Area::Rect(_) => Source::Subject,
            Area::Alpha => Source::Alpha,
            Area::Image => Source::Image,
        }
    }
}

/// マスクとアルファの前景の、内側だけを数えるために削る幅（測った面の px）。
///
/// **輪郭そのもののエッジは数えない。** 輪郭の外側の半分は背景で、背景だけが
/// ぼけた素材（被写界深度で奥がぼけた写真）では輪郭の幅が背景のぼけで広がる。
/// 輪郭の外へ 3px 広げて数えていた版は、商品は鮮明で背景だけを σ2〜4 でぼかした
/// 実写リモコンで `blurred_share` 0.26〜0.29 を出した（レビュー M1）。中心から
/// この幅の窓がすべて前景であるエッジだけを数える。模様の無い商品は内側に
/// エッジを持たないので測れなくなる（null）——未測定は警告しない
const AREA_SHRINK: usize = 4;

/// 測った値。
#[derive(Debug, Clone, PartialEq)]
pub struct Quality {
    pub source: Source,
    /// 原寸の寸法
    pub width: u32,
    pub height: u32,
    /// 拾ったエッジの本数
    pub edge_count: usize,
    /// 立ち上がり幅の中位値（長辺 1000px 換算の px）。エッジが無ければ None
    pub edge_spread: Option<f64>,
    /// 同じ中位値を素材の px で
    pub edge_spread_px: Option<f64>,
    /// 測れたセルのうち、ぼけているセルの割合。セルが足りなければ None
    pub blurred_share: Option<f64>,
    /// 実効の長辺(px)。タイルが取れなければ None
    pub effective_long_side: Option<u32>,
    /// 実効の長辺 / 実際の長辺
    pub effective_ratio: Option<f64>,
    /// 格子の境の段差 / 中の段差。平らな所が無ければ None
    pub jpeg_blocking: Option<f64>,
    /// 格子の境の段差 − 中の段差（輝度）
    pub jpeg_blocking_step: Option<f64>,
    /// ナイキストの 3/4 より上の高域の平均の強さ（低域の基準に対する dB）。
    /// 拡大済みの素材はここがほぼ空になる（補間の痕跡）
    pub high_band_db: Option<f64>,
    /// タイルの平均パワースペクトル（低域の基準で割った dB、0〜ナイキスト）。
    /// 道具（`examples/quality_bench.rs`）のためにだけ持ち、結果 JSON には出さない
    pub spectrum_db: Option<Vec<f64>>,
    /// 区間を出すための局所の集計
    pub local: BlurLocal,
    /// `settle` が先に求めておいた、ぼけた区間。`Some` のときは `local.samples` と
    /// `local.cells` を手放してあり、`blur_regions` はこれを返す
    settled_regions: Option<Vec<BlurRegion>>,
}

/// ぼけの局所の集計。警告が出たときだけ区間に束ねる。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BlurLocal {
    pub grid: Grid,
    pub cells: Vec<Tally>,
    /// 原寸の座標と、測った面での幅
    pub samples: Vec<(u32, u32, f32)>,
    /// 測った面の幅を長辺 1000px 換算へ直す倍率
    pub to_1000: f64,
    /// 測った面の幅を素材の px へ直す倍率（縮めた倍率）
    pub factor: f64,
}

/// ぼけている区間 1 つ。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlurRegion {
    pub region: Region,
    /// 区間の中のエッジの立ち上がり幅の中位値（長辺 1000px 換算の px）
    pub edge_spread: f64,
    /// 同じ中位値を素材の px で
    pub edge_spread_px: f64,
}

impl Quality {
    pub fn long_side(&self) -> u32 {
        self.width.max(self.height)
    }

    /// `SOURCE_BLURRY` を出すか。
    pub fn is_blurry(&self) -> bool {
        self.blurred_share.is_some_and(|s| s > BLURRED_SHARE_WARN)
    }

    /// `SOURCE_LOW_EFFECTIVE_RESOLUTION` を出すか。
    ///
    /// **ぼけていると言ったときは言わない。** ボケも拡大も高域を消すので、
    /// ぼけた素材の実効解像度は必ず低く出る。同じ原因を 2 つの code で言うと、
    /// エージェントは手が 2 つあると読む（ぼけの手は撮り直しで、元ファイルを
    /// 探しても直らない）。値は `quality.effective_long_side` に常に出る。
    pub fn is_low_resolution(&self) -> bool {
        !self.is_blurry()
            && self
                .effective_ratio
                .is_some_and(|r| r < EFFECTIVE_RATIO_WARN)
            && self.high_band_db.is_some_and(|d| d < HIGH_BAND_FLOOR_DB)
            && self
                .effective_long_side
                .is_some_and(|e| e < EFFECTIVE_LONG_SIDE_WARN)
    }

    /// `SOURCE_JPEG_BLOCKING` を出すか。
    pub fn is_blocky(&self) -> bool {
        self.jpeg_blocking.is_some_and(|b| b > JPEG_BLOCKING_WARN)
            && self.jpeg_blocking_step.is_some_and(|s| s >= JPEG_STEP_MIN)
    }

    /// キャンバスへの倍率から、中身が実際に何倍へ引き伸ばされるか。
    ///
    /// 実効解像度が測れなければ、画素の倍率をそのまま返す。
    pub fn output_scale(&self, canvas_scale: f64) -> f64 {
        match self.effective_ratio {
            Some(r) if r > 0.0 => canvas_scale / r,
            _ => canvas_scale,
        }
    }

    /// ぼけている区間。悪い順に最大 5 個。
    /// 区間に要る局所の集計（エッジ 1 本ごとの座標と幅）を、先に区間へ束ねて手放す。
    ///
    /// **`cutout` が測った結果は、書き出しまで（配置・影・エンコードの山の間ずっと）
    /// 生きている。** 局所の集計は領域内のエッジ 1 本ごとに 12 バイトで、24.5MP の
    /// 実写では 1MB を超え、ピーク RSS にそのまま乗る。区間は
    /// 少数の矩形なので、先に求めて持てば集計は要らない（`blur_regions` が返す値は
    /// 変わらない）。
    pub fn settle(&mut self) {
        if self.settled_regions.is_some() {
            return;
        }
        let regions = self.blur_regions();
        self.local.samples = Vec::new();
        self.local.cells = Vec::new();
        self.settled_regions = Some(regions);
    }

    pub fn blur_regions(&self) -> Vec<BlurRegion> {
        if let Some(regions) = &self.settled_regions {
            return regions.clone();
        }
        let local = &self.local;
        let found = regions::regions(
            &local.grid,
            &local.cells,
            Measure::Blur {
                min: MIN_CELL_EDGES,
            },
            CELL_BLURRED_FRACTION,
            0,
        );
        found
            .into_iter()
            .map(|region| {
                let (x1, y1, x2, y2) = region.bbox;
                let mut widths: Vec<f64> = local
                    .samples
                    .iter()
                    .filter(|&&(x, y, _)| x >= x1 && x <= x2 && y >= y1 && y <= y2)
                    .map(|&(_, _, width)| f64::from(width))
                    .collect();
                let width = median(&mut widths).unwrap_or(0.0);
                BlurRegion {
                    region,
                    edge_spread: width * local.to_1000,
                    edge_spread_px: width * local.factor,
                }
            })
            .collect()
    }
}

/// 中位値（偶数個なら下側）。空なら None。
fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    // 全体を並べる必要は無い（12 万本を並べると数 ms かかる）。選んだ位置の
    // 値は、並べたときにそこへ来る値と同じである
    let middle = (values.len() - 1) / 2;
    let (_, value, _) = values.select_nth_unstable_by(middle, f64::total_cmp);
    Some(*value)
}

/// 原寸を舐めて集めたもの。**商品の領域を知らずに取れる部分**である。
///
/// 走査（`survey`）と、商品の領域への絞り込み（`measure_with`）を分けてあるのは、
/// 領域が走査の後にしか決まらない呼び出し（`info` の主体の矩形、`cutout` の
/// 最終マスク）と、走査に領域の矩形を渡せる呼び出しで同じ道を通すためである。
///
/// **`cutout` は走査を切り抜きの前に済ませて結果を抱えることはしない。** 試した:
/// 24.5MP でエッジ 12.5 万本（1.5MB）が切り抜きの山の間ずっと生きて、ピーク RSS が
/// 2〜3MB 上がった（Phase 38 の §19.6）。切り抜きの後に測れば、縮めた輝度面
/// （11MB）は元画像と切り抜いた結果が生きている谷の底に収まる。
#[derive(Debug, Clone, PartialEq)]
pub struct Survey {
    width: u32,
    height: u32,
    plane: Plane,
    /// 画像全体のエッジ。拾った順（行 → 列）
    samples: Vec<EdgeSample>,
    residues: blocking::Residues,
}

/// 縮めた面の寸法と倍率。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Plane {
    width: u32,
    height: u32,
    factor: u32,
}

/// 原寸を 1 度だけ舐めて、縮めた面のエッジと JPEG の格子の段差を集める。
pub fn survey(image: &RgbaImage) -> Survey {
    survey_within(image, None)
}

/// `survey` の、走査を矩形（両端を含む原寸の `[x1, y1, x2, y2]`）の中に限る版。
///
/// 矩形の外のエッジは `measure_with` がどのみち捨てるので、先に分かっていれば
/// 歩かずに済む（`info` の主体の矩形。24.5MP のリモコンでは画像の 35%）。
/// マスクは切り抜きの後でしか決まらないので、`cutout` は画像全体を走査する。
pub fn survey_within(image: &RgbaImage, rect: Option<[u32; 4]>) -> Survey {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return Survey {
            width: w,
            height: h,
            plane: Plane {
                width: 0,
                height: 0,
                factor: 1,
            },
            samples: Vec::new(),
            residues: blocking::Residues::default(),
        };
    }
    // 段ごとの時間は `KIRI_STAGE_MS=1` のときだけ stderr へ出る（`cutout::stage`）
    let mut stages = crate::cutout::stage::Stages::new();
    let (luma, residues) = scan(image);
    stages.mark("画質: 原寸の走査");
    let plane = Plane {
        width: luma.width,
        height: luma.height,
        factor: luma.factor,
    };
    let samples = match rect {
        None => edge_samples(&luma, None, &|_, _| true),
        Some(r) => {
            // 中心が矩形に入りうる測った面の画素の範囲（外側へ 1 画素の余裕）
            let f = plane.factor;
            let window = [
                (r[0] / f).saturating_sub(1),
                (r[1] / f).saturating_sub(1),
                r[2] / f + 1,
                r[3] / f + 1,
            ];
            edge_samples(&luma, Some(window), &|x, y| {
                inside(&Area::Rect(r), image, plane, x, y)
            })
        }
    };
    stages.mark("画質: エッジ");
    stages.report();
    Survey {
        width: w,
        height: h,
        plane,
        samples,
        residues,
    }
}

/// 透過を持つ画像を、白の下地へ合成した複製にする（アルファはそのまま残す）。
///
/// **完成品（`lint`）を測る前に通す。** 透明な画素の下に残った色（切り抜きの前の
/// 背景色など）は素材の画素ではないが、輝度は RGB しか見ないので、そのままでは
/// 走査もタイルもそれを読む。白は完成品が置かれるいちばん普通の下地である。
pub fn flattened(image: &RgbaImage) -> RgbaImage {
    let mut out = image.clone();
    for p in out.pixels_mut() {
        let a = u32::from(p[3]);
        for c in 0..3 {
            p[c] = ((u32::from(p[c]) * a + 255 * (255 - a) + 127) / 255) as u8;
        }
    }
    out
}

/// 素材を測る（`survey` と `measure_with` を続けて回す）。
pub fn measure(image: &RgbaImage, area: Area<'_>) -> Quality {
    let rect = match area {
        Area::Rect(r) => Some(r),
        _ => None,
    };
    measure_with(&survey_within(image, rect), image, area)
}

/// `survey` の結果を商品の領域へ絞って仕上げる。`image` は `survey` に渡した
/// ものと同じ画素でなければならない（スペクトルのタイルを原寸から切り出す）。
pub fn measure_with(survey: &Survey, image: &RgbaImage, area: Area<'_>) -> Quality {
    let (w, h) = (survey.width, survey.height);
    let source = area.source();
    debug_assert_eq!(image.dimensions(), (w, h));
    let mut stages = crate::cutout::stage::Stages::new();
    let plane = survey.plane;
    // 判定だけを並列に出し（並びは拾った順のまま）、ちょうどの大きさで集める
    let keep: Vec<bool> = survey
        .samples
        .par_iter()
        .map(|s| inside(&area, image, plane, u32::from(s.x), u32::from(s.y)))
        .collect();
    let mut samples: Vec<EdgeSample> = Vec::with_capacity(keep.iter().filter(|&&k| k).count());
    samples.extend(
        survey
            .samples
            .iter()
            .zip(&keep)
            .filter(|(_, k)| **k)
            .map(|(s, _)| *s),
    );
    drop(keep);
    stages.mark("画質: 商品の面");
    let blur = blur_of(plane, &samples, w, h);
    stages.mark("画質: セル");
    let (effective_long_side, effective_ratio, spectrum_db) = if w == 0 || h == 0 {
        (None, None, None)
    } else {
        // アルファで測るときは、タイルが不透明な画素だけに載るものに限る
        // （透明な下の色は素材の画素ではない）
        let opaque = |x0: u32, y0: u32| {
            let t = spectrum::TILE as u32;
            (y0..y0 + t).all(|y| (x0..x0 + t).all(|x| image.get_pixel(x, y)[3] == 255))
        };
        let tile_ok: &dyn Fn(u32, u32) -> bool = match area {
            Area::Alpha => &opaque,
            _ => &|_, _| true,
        };
        effective_of(image, plane, &samples, tile_ok)
    };
    stages.mark("画質: スペクトル");
    stages.report();
    let residues = &survey.residues;
    let (blocking, step) = (residues.ratio(), residues.step());
    Quality {
        source,
        width: w,
        height: h,
        edge_count: samples.len(),
        edge_spread: blur.spread,
        edge_spread_px: blur.spread_px,
        blurred_share: blur.share,
        effective_long_side,
        effective_ratio,
        jpeg_blocking: blocking,
        jpeg_blocking_step: blocking.and(step),
        high_band_db: spectrum_db.as_deref().and_then(spectrum::high_band_db),
        spectrum_db,
        local: blur.local,
        settled_regions: None,
    }
}

/// 縮めた面の画素 `(x, y)` が商品の中か。
///
/// 縮めた面の画素は、それが覆う原寸の箱の中心で判定する。マスクとアルファは
/// チェビシェフ距離 `AREA_SHRINK` の窓がすべて前景のときだけ中とする
/// （輪郭を数えない理由は `AREA_SHRINK`）。アルファは 255 だけを前景とする
/// ——半透明の縁の下の色は合成の途中で、素材の画素ではない
fn inside(area: &Area<'_>, image: &RgbaImage, plane: Plane, x: u32, y: u32) -> bool {
    let (w, h) = image.dimensions();
    let f = plane.factor;
    let centre = |x: u32, y: u32| ((x * f + f / 2).min(w - 1), (y * f + f / 2).min(h - 1));
    // 前景の内側（チェビシェフ距離 r の窓がすべて前景）だけを数える
    let within = |test: &dyn Fn(u32, u32) -> bool| {
        let r = AREA_SHRINK as u32;
        if x < r || y < r || x + r >= plane.width || y + r >= plane.height {
            return false;
        }
        (y - r..=y + r).all(|yy| {
            (x - r..=x + r).all(|xx| {
                let (cx, cy) = centre(xx, yy);
                test(cx, cy)
            })
        })
    };
    match area {
        Area::Image => true,
        Area::Rect([x1, y1, x2, y2]) => {
            let (cx, cy) = centre(x, y);
            cx >= *x1 && cx <= *x2 && cy >= *y1 && cy <= *y2
        }
        Area::Mask(mask) => {
            let (mw, mh) = (mask.width(), mask.height());
            within(&|cx, cy| mask.get(cx.min(mw - 1), cy.min(mh - 1)) >= 128)
        }
        Area::Alpha => within(&|cx, cy| image.get_pixel(cx, cy)[3] == 255),
    }
}

struct Blur {
    spread: Option<f64>,
    spread_px: Option<f64>,
    share: Option<f64>,
    local: BlurLocal,
}

/// 立ち上がり幅の中位値と、セルごとのぼけ。
fn blur_of(luma: Plane, samples: &[EdgeSample], w: u32, h: u32) -> Blur {
    let work_long = f64::from(luma.width.max(luma.height));
    let to_1000 = 1000.0 / work_long;
    let factor = f64::from(luma.factor);
    let grid = Grid::new(w, h, crate::cutout::diagnostics::scale_at_1000(w, h));
    let mut cells = grid.tallies();
    let mut kept: Vec<(u32, u32, f32)> = Vec::with_capacity(samples.len());
    for s in samples {
        let width = f64::from(s.width);
        let at_1000 = width * to_1000;
        let blurred = at_1000 > BLUR_WIDTH_AT_1000 && width > BLUR_WIDTH_MIN_PX;
        let f = luma.factor;
        let (x, y) = (
            (u32::from(s.x) * f + f / 2).min(w - 1),
            (u32::from(s.y) * f + f / 2).min(h - 1),
        );
        let cell = &mut cells[grid.index(x, y)];
        cell.see(x, y);
        cell.den += 1;
        cell.num += u64::from(blurred);
        kept.push((x, y, s.width));
    }
    let measurable: Vec<&Tally> = cells.iter().filter(|t| t.den >= MIN_CELL_EDGES).collect();
    let share = (measurable.len() >= MIN_CELLS).then(|| {
        let blurred = measurable
            .iter()
            .filter(|t| t.num as f64 > t.den as f64 * CELL_BLURRED_FRACTION)
            .count();
        blurred as f64 / measurable.len() as f64
    });
    // 2 つの中位値は同じエッジの幅を別の倍率で言い直したものなので、幅の
    // 中位値を 1 度だけ選ぶ（正の倍率は並びを変えない）
    let mut widths: Vec<f64> = kept.iter().map(|k| f64::from(k.2)).collect();
    let width = median(&mut widths);
    Blur {
        spread: width.map(|v| v * to_1000),
        spread_px: width.map(|v| v * factor),
        share,
        local: BlurLocal {
            grid,
            cells,
            samples: kept,
            to_1000,
            factor,
        },
    }
}

/// 段差の大きいエッジを中心に原寸のタイルを取り、スペクトルの打ち切りを測る。
fn effective_of(
    image: &RgbaImage,
    luma: Plane,
    samples: &[EdgeSample],
    tile_ok: &dyn Fn(u32, u32) -> bool,
) -> (Option<u32>, Option<f64>, Option<Vec<f64>>) {
    let (w, h) = image.dimensions();
    let tile = spectrum::TILE as u32;
    if w < tile || h < tile {
        return (None, None, None);
    }
    // 段差の降順。同じ段差は拾った順（行 → 列の決まった順）。**全体は並べない**
    // ——タイルは重ならないものを上から 64 枚採るだけなので、上位の
    // `TILE_CANDIDATES` 本を選んでから並べる。順序は（段差, 拾った順）の全順序
    // なので、選び方で並びが変わらない
    let mut order: Vec<(usize, &EdgeSample)> = samples.iter().enumerate().collect();
    let key = |a: &(usize, &EdgeSample), b: &(usize, &EdgeSample)| {
        b.1.contrast.total_cmp(&a.1.contrast).then(a.0.cmp(&b.0))
    };
    if order.len() > TILE_CANDIDATES {
        order.select_nth_unstable_by(TILE_CANDIDATES - 1, key);
        order.truncate(TILE_CANDIDATES);
    }
    order.sort_unstable_by(key);
    let order = order.into_iter().map(|(_, s)| s);
    let f = luma.factor;
    let mut tiles: Vec<(u32, u32)> = Vec::new();
    for s in order {
        if tiles.len() >= MAX_TILES {
            break;
        }
        let (cx, cy) = (u32::from(s.x) * f + f / 2, u32::from(s.y) * f + f / 2);
        let x0 = cx.saturating_sub(tile / 2).min(w - tile);
        let y0 = cy.saturating_sub(tile / 2).min(h - tile);
        if tiles
            .iter()
            .any(|&(tx, ty)| tx.abs_diff(x0) < tile && ty.abs_diff(y0) < tile)
            || !tile_ok(x0, y0)
        {
            continue;
        }
        tiles.push((x0, y0));
    }
    let Some(power) = spectrum::mean_power(image, &tiles) else {
        return (None, None, None);
    };
    let Some(ratio) = spectrum::cutoff_ratio(&power, CUTOFF_DB) else {
        return (None, None, None);
    };
    let long = image.width().max(image.height());
    let effective = (f64::from(long) * ratio).round() as u32;
    (
        Some(effective),
        Some(ratio),
        Some(spectrum::levels_db(&power)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use image::imageops::{self, FilterType};

    /// 決定的な擬似乱数（座標から作る。順に引かないので並びに依らない）。
    fn hash(x: u32, y: u32, salt: u32) -> u32 {
        let mut v = x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B) ^ salt;
        v ^= v >> 15;
        v = v.wrapping_mul(0x2C1B_3C6D);
        v ^= v >> 12;
        v
    }

    /// 平らな背景（245）の中央に、`cell` px 四方の濃淡の升を敷き詰めた商品を置く。
    /// `noise` は商品の画素ごとの揺らぎの幅（高域を持たせる）。
    fn scene(w: u32, h: u32, cell: u32, noise: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let inside = x >= w / 4 && x < w * 3 / 4 && y >= h / 5 && y < h * 4 / 5;
            if !inside {
                return Rgba([245, 245, 245, 255]);
            }
            let level = [40u32, 90, 140, 190][(hash(x / cell, y / cell, 1) % 4) as usize];
            let jitter = if noise > 0 {
                hash(x, y, 2) % (2 * noise + 1)
            } else {
                0
            };
            let v = (level + jitter).saturating_sub(noise).min(255) as u8;
            Rgba([v, v, v, 255])
        })
    }

    fn blurred(img: &RgbaImage, sigma_at_1000: f32) -> RgbaImage {
        let long = img.width().max(img.height()) as f32;
        imageops::blur(img, sigma_at_1000 * long / 1000.0)
    }

    #[test]
    fn a_sharp_scene_is_not_blurry() {
        let q = measure(&scene(800, 600, 12, 0), Area::Image);
        assert!(q.edge_count > 1000, "{q:?}");
        assert!(q.edge_spread.unwrap() < 1.5, "{:?}", q.edge_spread);
        assert!(q.blurred_share.unwrap() < 0.1, "{:?}", q.blurred_share);
        assert!(!q.is_blurry());
    }

    /// σ 2px（長辺 1000px 換算）のぼかしは、全体がぼけていると言う。
    #[test]
    fn a_blurred_scene_is_blurry() {
        let q = measure(&blurred(&scene(800, 600, 12, 0), 2.0), Area::Image);
        assert!(q.edge_spread.unwrap() > BLUR_WIDTH_AT_1000, "{q:?}");
        assert!(q.blurred_share.unwrap() > 0.9, "{:?}", q.blurred_share);
        assert!(q.is_blurry());
        // ボケは実効解像度の警告にしない（同じ原因を 2 つの code で言わない）
        assert!(!q.is_low_resolution());
        let codes: Vec<_> = q.warnings().iter().map(|w| w.code).collect();
        assert_eq!(codes, [crate::warning::WarningCode::SourceBlurry]);
    }

    /// **縮めただけの鮮明な素材をぼけと呼ばない。** 縮小で勾配は相対的に
    /// 強まるが、幅は測った面の画素の格子より細くならない（`BLUR_WIDTH_MIN_PX`）。
    #[test]
    fn a_downscaled_sharp_scene_is_not_blurry() {
        let big = scene(3200, 2400, 48, 0);
        for long in [1000u32, 700, 500] {
            let small = imageops::resize(&big, long, long * 3 / 4, FilterType::Lanczos3);
            let q = measure(&small, Area::Image);
            assert!(!q.is_blurry(), "{long}: {q:?}");
            assert!(!q.is_low_resolution(), "{long}: {q:?}");
        }
    }

    /// 左半分だけぼかすと、区間は左半分を指す。悪い順に並ぶ。
    #[test]
    fn a_half_blurred_scene_names_the_blurred_half() {
        let sharp = scene(800, 600, 12, 0);
        let soft = blurred(&sharp, 4.0);
        let mut img = sharp.clone();
        for y in 0..600 {
            for x in 0..400 {
                img.put_pixel(x, y, *soft.get_pixel(x, y));
            }
        }
        let q = measure(&img, Area::Image);
        assert!(q.is_blurry(), "{q:?}");
        let regions = q.blur_regions();
        assert!(!regions.is_empty());
        for r in &regions {
            // 区間の右端は真ん中を大きく越えない（セル 1 つぶんまで）
            assert!(r.region.bbox.2 < 400 + 64, "{regions:?}");
            assert!(r.edge_spread > BLUR_WIDTH_AT_1000, "{regions:?}");
        }
        assert!(
            regions
                .windows(2)
                .all(|p| p[0].region.score >= p[1].region.score),
            "{regions:?}"
        );
    }

    /// 縮小してから拡大した素材は、画素数があっても実効解像度が低い。
    #[test]
    fn an_upscaled_scene_has_a_low_effective_resolution() {
        let native = scene(2000, 1500, 3, 30);
        let q = measure(&native, Area::Image);
        assert!(q.effective_ratio.unwrap() > 0.9, "{q:?}");
        assert!(!q.is_low_resolution());

        let small = imageops::resize(&native, 1000, 750, FilterType::Lanczos3);
        let up = imageops::resize(&small, 2000, 1500, FilterType::Lanczos3);
        let q = measure(&up, Area::Image);
        let ratio = q.effective_ratio.unwrap();
        assert!(ratio < EFFECTIVE_RATIO_WARN, "{q:?}");
        assert!(ratio > 0.4, "2 倍の拡大なら 0.5 前後: {q:?}");
        assert!(!q.is_blurry(), "{q:?}");
        assert!(q.is_low_resolution(), "{q:?}");

        // 中身の倍率は画素の倍率を実効の比で割り戻したもの
        assert!((q.output_scale(0.5) - 0.5 / ratio).abs() < 1e-12);
    }

    /// 3 倍に拡大した素材を画素で 0.9 倍に縮めて置いても、中身は 1.5 倍を超えて
    /// 引き伸ばされる。画素の倍率が 1 を超えるときは `CANVAS_UPSCALED` の仕事。
    #[test]
    fn placing_an_upscaled_scene_stretches_its_content() {
        let native = scene(2000, 1500, 3, 30);
        let small = imageops::resize(&native, 667, 500, FilterType::Lanczos3);
        let up = imageops::resize(&small, 2000, 1500, FilterType::Lanczos3);
        let q = measure(&up, Area::Image);
        assert!(!q.is_blurry(), "{q:?}");
        assert!(q.output_scale(0.9) > OUTPUT_SCALE_WARN, "{q:?}");
        let w = q.output_warning(0.9).expect("OUTPUT_UPSCALED");
        assert_eq!(w.code, crate::warning::WarningCode::OutputUpscaled);
        assert!(q.output_warning(1.2).is_none());
        // 鮮明な素材は同じ倍率で置いても言わない
        let sharp = measure(&native, Area::Image);
        assert!(sharp.output_warning(0.9).is_none(), "{sharp:?}");
    }

    /// 強く圧縮した JPEG は格子の段差を持ち、同じ画素の可逆版は持たない。
    #[test]
    fn a_heavily_compressed_jpeg_shows_blocks() {
        // なだらかな勾配の上に商品。勾配は平らな所を作り、そこに格子が出る。
        // 勾配の 1 段は 8 の倍数に揃わない間隔（4.9px と 9.6px）で来る。格子 1 つで
        // 輝度 2 ほど動くので、潰れた格子の境には輝度 2 前後の段差が出る
        let img = RgbaImage::from_fn(640, 480, |x, y| {
            let base = 60 + x * 130 / 640 + y * 50 / 480;
            let inside = (160..480).contains(&x) && (120..360).contains(&y);
            let v = if inside { base / 2 } else { base } as u8;
            Rgba([v, v, v / 2 + 60, 255])
        });
        let clean = measure(&img, Area::Image);
        assert!(!clean.is_blocky(), "{clean:?}");

        let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
        let mut buf = Vec::new();
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 20);
        rgb.write_with_encoder(enc).unwrap();
        let decoded = image::load_from_memory(&buf).unwrap().to_rgba8();
        let q = measure(&decoded, Area::Image);
        assert!(q.jpeg_blocking.unwrap() > JPEG_BLOCKING_WARN, "{q:?}");
        assert!(q.jpeg_blocking_step.unwrap() >= JPEG_STEP_MIN, "{q:?}");
        assert!(q.is_blocky());
    }

    /// エッジの無い素材は「測れない」で、合格（0）とは言わない。警告も出さない。
    #[test]
    fn a_featureless_image_is_not_measured_and_not_warned() {
        let flat = RgbaImage::from_pixel(300, 200, Rgba([250, 250, 249, 255]));
        let q = measure(&flat, Area::Image);
        assert_eq!(q.edge_count, 0);
        assert_eq!(q.edge_spread, None);
        assert_eq!(q.blurred_share, None);
        assert_eq!(q.effective_long_side, None);
        assert_eq!(q.jpeg_blocking, None);
        assert!(q.warnings().is_empty());
        let r = q.report(None);
        assert_eq!(r.measured_on, "image");
        assert_eq!(r.output_scale, None);
    }

    /// 矩形の外のエッジは数えない。
    #[test]
    fn a_rect_limits_the_edges_to_the_subject() {
        let img = scene(800, 600, 12, 0);
        let whole = measure(&img, Area::Image);
        let part = measure(&img, Area::Rect([0, 0, 399, 599]));
        assert_eq!(part.source, Source::Subject);
        assert!(part.edge_count > 0);
        assert!(part.edge_count < whole.edge_count);
    }

    /// マスクの前景（と、輪郭のエッジが入るぶんの縁）だけを数える。
    #[test]
    fn a_mask_limits_the_edges_to_the_foreground() {
        let img = scene(800, 600, 12, 0);
        let values: Vec<bool> = (0..600u32)
            .flat_map(|y| (0..800u32).map(move |x| x < 400 && y < 600))
            .collect();
        let mask = Mask::from_bools(800, 600, &values);
        let q = measure(&img, Area::Mask(&mask));
        assert_eq!(q.source, Source::Mask);
        let whole = measure(&img, Area::Image);
        assert!(q.edge_count > 0 && q.edge_count < whole.edge_count);
    }

    #[test]
    fn the_measurement_is_deterministic() {
        let img = blurred(&scene(900, 700, 10, 20), 1.0);
        let a = measure(&img, Area::Image);
        for _ in 0..3 {
            assert_eq!(measure(&img, Area::Image), a);
        }
    }

    /// アルファで測るときは、不透明な内側だけを測る。透明な下に鋭い模様が
    /// 残っていても、白へ合成すれば読まない（レビュー H3）。
    #[test]
    fn alpha_measures_only_the_opaque_inside() {
        // 中央の不透明な四角はぼけた升、外は透明で、下に 1px の市松が残っている
        let soft = blurred(&scene(800, 600, 12, 0), 3.0);
        let img = RgbaImage::from_fn(800, 600, |x, y| {
            let opaque = (150..650).contains(&x) && (100..500).contains(&y);
            if opaque {
                *soft.get_pixel(x, y)
            } else {
                let v = if (x + y) % 2 == 0 { 0 } else { 255 };
                Rgba([v, v, v, 0])
            }
        });
        let q = measure(&flattened(&img), Area::Alpha);
        assert_eq!(q.source, Source::Alpha);
        assert!(q.edge_count > 0, "{q:?}");
        assert!(q.is_blurry(), "{q:?}");
        // 白へ合成すると透明な部分は 255 になる
        let flat = flattened(&img);
        assert_eq!(flat.get_pixel(0, 1)[0], 255);
        assert_eq!(flat.get_pixel(0, 1)[3], 0);
    }

    /// 前景の輪郭は数えない。商品の外だけがぼけていても、内側が鮮明ならぼけと言わない。
    #[test]
    fn a_blurred_surrounding_does_not_make_the_mask_blurry() {
        let sharp = scene(800, 600, 12, 0);
        let soft = blurred(&sharp, 6.0);
        let img = RgbaImage::from_fn(800, 600, |x, y| {
            let inside = (200..600).contains(&x) && (120..480).contains(&y);
            if inside {
                *sharp.get_pixel(x, y)
            } else {
                *soft.get_pixel(x, y)
            }
        });
        let values: Vec<bool> = (0..600u32)
            .flat_map(|y| {
                (0..800u32).map(move |x| (200..600).contains(&x) && (120..480).contains(&y))
            })
            .collect();
        let mask = Mask::from_bools(800, 600, &values);
        let q = measure(&img, Area::Mask(&mask));
        assert!(!q.is_blurry(), "{q:?}");
    }

    #[test]
    fn an_empty_image_is_not_measured() {
        let q = measure(&RgbaImage::new(0, 0), Area::Image);
        assert_eq!(q.edge_count, 0);
        assert!(q.warnings().is_empty());
    }
}
