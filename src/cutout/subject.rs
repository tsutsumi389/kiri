//! 主体（商品）の位置の推定。
//!
//! 推定に必要なものは既に揃っている。背景色と外周の ΔE 分布は `background.rs`
//! が出しており、「背景色から遠い画素の、最大の塊」を採るだけで商品の外接矩形が
//! 求まる。これを出すことで、AI エージェントは不均一な背景の画像でも `--bbox` の
//! 値を自力で決められる——人間が目で見て座標を打たなくて済む。
//!
//! 実写（白い不織布の上の黒いリモコン、uniformity 0.20）では、ここで導出した
//! `0.00,0.35,0.98,0.67` が人手で決めた `0.02,0.33,0.98,0.64` と同じ結果
//! （fg 0.2041 / halo 0.11% / sep 54.7）を出す。
//!
//! **求めた bbox を自動で適用はしない。** bbox は構図の意思決定であり、
//! 複数商品や意図的な見切れでは人／AI が決めるべきものである。堤防のしきい値
//! （純粋な内部パラメータ）の自動調整とは性質が違う。ヒントとして返すに留める。

use std::borrow::Cow;
use std::f64::consts::FRAC_PI_4;

use image::RgbaImage;
use serde::Serialize;

use crate::color::lab::delta_e_rgb;
use crate::cutout::background::{BackgroundEstimate, DEFAULT_BORDER, UNIFORM_DELTA_E};
use crate::transform::{FitMode, ResizeSpec, apply, plan};

/// 主体を測るときの長辺の上限(px)。
///
/// 原寸で走らせる必要が無い。求めたいのは「大きな塊がどこにあるか」であって
/// 輪郭の 1px ではなく、250px あれば画像の 0.4% の構造まで見える。
/// 20MP の実写を原寸で舐めると `info` の所要時間が桁で変わるが、250px なら
/// 縮小込みで数 ms に収まり、`info` の役目（着手前の見立て）を壊さない。
const MEASURE_LONG_EDGE: u32 = 250;

/// 求めた bbox を外側へ広げる割合（画像の辺に対して）。
///
/// 縮小して測っている以上、1 画素の丸めが原寸では数十 px の欠けになる。
/// また淡い輪郭は閾値を超えず、塊の外へはみ出して残る。どちらも「狭すぎる
/// bbox」を生み、bbox の外は色によらず背景と確定されるため商品が削れる。
/// 広すぎるぶんには背景が少し残るだけで、フィルが回収する。**外し方が
/// 対称でないので、安全な側へ倒す。** 実写ではこれを足した結果が人手の矩形と
/// 一致する。
const BBOX_MARGIN: f64 = 0.01;

/// 主体候補と認めるのに要る、画像に占める面積の下限。
///
/// **この値と `MIN_CAPTURE_RATIO` は実写 2 枚と合成シーンで較正した。**
///
/// 数値は**この実装**での実測である。
///
/// | 素材 | area_ratio | capture_ratio | 正解 |
/// |---|---|---|---|
/// | 不織布の上のリモコン（IMG_0251） | 0.234 | 0.979 | 検出できている |
/// | 暗い机の上のキーボード（IMG_0238） | 0.004 | 0.508 | 検出できていない |
///
/// キーボードでは「閾値を超えた画素」が机の映り込みや影として画面中に散り、
/// 最大の塊が右端の 0.4%（キーボードですらない領域）になる。0.05 は
/// それを弾き、EC 写真として意味のある大きさ（画像の 5%、
/// 1000x1000 なら 224x224 相当）を残す線である。
///
/// **較正は既定の `--border 2` を前提にしている。** そのぶんを
/// `calibrated_border` が帯の上限として引き受ける。詳細は
/// `MIN_CAPTURE_RATIO` のコメントを参照。
pub const MIN_AREA_RATIO: f64 = 0.05;

/// 主体候補と認めるのに要る捕捉率（最大成分 / 閾値を超えた画素の総数）の下限。
///
/// 面積だけでは足りない。**背景が広くざらついていれば、大きな塊はいくらでも
/// できる。** 捕捉率は「閾値を超えた画素が 1 箇所にまとまっているか」を言い、
/// まとまっていれば主体、散っていれば背景の粗さである。リモコン 0.979 と
/// キーボード 0.508 の間で、0.70 は両側に十分な余裕がある。
///
/// **ΔE を信頼度の判定に使ってはならない。** キーボードの誤検出領域は
/// 背景との ΔE が 64.4 とリモコン（49.6）より大きく出る。色の違いの大きさは
/// 「そこが商品か」を何も語らない。
///
/// **較正は既定の `--border 2` を前提にしている。** `--border` は背景色の推定
/// 範囲を決めると同時に、外周 ΔE の分布——つまり `far` の閾値そのもの——を
/// 決めるので、帯を広げれば背景色も分布も別物になる。帯に上限を置かずに
/// 測った値:
///
/// | 素材 | --border | p50 / p90 | area / capture | confidence |
/// |---|---|---|---|---|
/// | IMG_0238（救えない） | 2（既定） | 21.6 / 61.4 | 0.004 / 0.508 | low（正しい） |
/// | IMG_0238（救えない） | 110 | 21.2 / 41.7 | 0.103 / 0.822 | **high（誤り）** |
/// | IMG_0251（救える） | 2（既定） | 11.9 / 26.8 | 0.234 / 0.979 | high |
/// | IMG_0251（救える） | 110 | 12.4 / 27.2 | 0.234 / 0.982 | high |
///
/// 救えないほうだけが裏返る。**そこで主体は `--border` をそのまま使わず、
/// 自分の帯を持つ**（`calibrated_border`）。上の 110 は帯の上限に掛かるので、
/// 既定と同じ判定（low）が出る。
pub const MIN_CAPTURE_RATIO: f64 = 0.70;

/// 主体が統計を測る帯の上限（短辺に対する割合）。
///
/// **`--border` は背景色の推定範囲を決める値であって、主体の較正のための
/// 値ではない。** しかし帯が変われば外周 ΔE の分布——`far` のしきい値
/// そのもの——も変わるので、そのままでは較正が `--border` にぶら下がる。
/// 上限を置いて切り離す。
///
/// 上限を割合で持つのは、帯の役目が「外枠を見る」ことにあるためである。
/// 実寸 px の上限にすると、小さい画像では帯が画像の半分を覆い、大きい画像では
/// 外周 1 行しか見ない。
///
/// **0.03 は掃引が選んだ値である。** 合成 11 点（600px 級）と実写 2 枚で
/// `--border` を 2 / 4 / 8 / 16 / 32 / 64 / 110 / 200 / 400 と振ると、
/// **64 まではどの点も判定が動かず、110 で 2 点が裏返る**——合成の
/// 「画面外へ抜ける大きな物体」と実写 IMG_0238（どちらも low → high の誤り）。
/// 実写側の裏返りは 105 と 110 のあいだにある。0.03 は 600px で 18px、
/// 3024px（IMG_0238 の短辺）で 90px、4284px（IMG_0251）で 128px になり、
/// 測ったどの点も正しい側に残る。`texture_band` が外周の勾配を測る帯と
/// 同じ割合でもある。
const SUBJECT_BORDER_FRACTION: f64 = 0.03;

/// 主体が統計を測る帯の幅(px)。`--border` を超えて広げることはしない。
///
/// 既定の `--border 2` では常に 2 のままなので、**既定の経路では 1 ビットも
/// 変わらない**。
pub fn calibrated_border(width: u32, height: u32, border: u32) -> u32 {
    let short = f64::from(width.min(height));
    let cap = (short * SUBJECT_BORDER_FRACTION).round() as u32;
    border.min(cap.max(DEFAULT_BORDER))
}

/// 最小外接矩形の面積が「どの角度でも変わらない」と判じる相対差。
///
/// `level_rotation` は辺ごとに外接矩形の面積を測って最小を採るが、円や辺の
/// 多い形では最小の位置が雑音で決まる。面積の最大と最小の差がこれを切ったら
/// 答えない。**「0 度」と答えてはならない**——傾いていないことを測り切った
/// ように読めるが、実際には測れていない。
///
/// **面積の標本には辺の向きだけでなく「辺 + 45 度」も入れる。** 最小は辺の
/// 向きからしか出ない（最小面積外接矩形の定理）が、最大は辺の上には無い。
/// 凸包がちょうど矩形なら 4 本の辺がすべて同じ面積を返すので、辺だけを見ると
/// 振れ幅 0——つまり円と同じ——になる。**正面から撮った箱・本・パッケージが
/// それで、測り切れているのに `None` を返してしまう。**
///
/// 2% は測った形の振れ幅の下から十分に離れている。
///
/// | 形 | 辺の向きだけ | 辺 + 45 度 |
/// |---|---|---|
/// | 400x150 の矩形 | 0.0% | **60.3%** |
/// | 正方形 | 0.0% | **50.0%** |
/// | 正 6 角形 / 正 12 角形 | 0.0% | 7.2% / 6.7% |
/// | 正 8 角形 / 正 16 角形 | 0.0% | **0.0%** |
/// | 円（正 64 角形以上） | 0.0% | **0.0%** |
///
/// 正 8 角形と正 16 角形が落ちるのは正しい——45 度がその形の対称の向きなので、
/// どの答えを返しても同じ絵になる。
const TILT_AMBIGUOUS: f64 = 0.02;

/// `--rotate auto` が `level_rotation` を採るために要る、形の矩形らしさの下限。
///
/// 測るのは**凸包の面積 / 最小面積外接矩形の面積**である。長方形なら 1.0 に
/// 近く、円は π/4≈0.785 が上限で、取っ手つきは四隅が空くのでさらに低い。
///
/// **最小面積外接矩形が「物の向き」を意味するのは、その物が実際に矩形に近い
/// ときだけである。** `TILT_AMBIGUOUS` は「全向きで平ら」しか見ていないので、
/// 円に取っ手が 1 本生えただけで通ってしまう——そして通った先の最小の位置は、
/// 取っ手と円の接し方、つまり輪郭の量子化で決まる。門が無いと、水平に置いた
/// フライパン（真値 0 度）に `-21.7` 度を `high` で返す。
///
/// **0.85 は谷の中央であって、当てはめた値ではない。** 誤って回す側の最大が
/// 0.797（円 d=240）、正しく回せる側の最小が 0.881（マグ t=10）で、そのあいだに
/// 他の標本は 1 つも無い。実写素材（不織布の上のリモコン、IMG_0251 系 4 枚）は
/// 0.903〜0.968 で、いずれも谷の上側にある。
///
/// 較正は合成 35 枚と実写 4 枚（`kiri info` の実測）:
///
/// | 形 | 真値 | `level_rotation` | 充填率 | 0.85 の門 |
/// |---|---|---|---|---|
/// | 長方形 400x180 t=0/3/7.5/15/30 | 同左 | 一致 | 0.993-1.000 | 通す（正） |
/// | 長方形 300x290 t=0/3/7.5/15/30 | 同左 | 一致 | 0.994-1.000 | 通す（正） |
/// | 角丸 360x220 t=0/3/7.5/15/30 | 同左 | 一致 | 0.973-0.980 | 通す（正） |
/// | 手提げ袋 t=0/10/25 | 同左 | 一致 | 0.997-1.000 | 通す（正） |
/// | マグ（取っ手つき） t=0/10/25 | 同左 | 一致 | 0.881-0.899 | 通す（正） |
/// | 円 d=240 / 320 | 測れない | 45.0 / 0.0（誤） | 0.795-0.797 | 止める（正） |
/// | 円 d=420 | 測れない | None（正） | — | — |
/// | 楕円 360x200 t=0/10/25 | 同左 | +1.3/+1.6 ずれ | 0.780-0.788 | 止める（惜しい） |
/// | L 字 t=0/12 | 同左 | 一致 | 0.779-0.788 | 止める（惜しい） |
/// | 三角 t=0 | 0 | 一致 | 0.512 | 止める（惜しい） |
/// | 三角 t=12 | 12 | 42.0（誤） | 0.517 | 止める（正） |
/// | フライパン t=0/10/25 | 同左 | -21.7/+31.9/-43.3（誤） | 0.674-0.676 | 止める（正） |
///
/// **手提げ袋が 1.0 に張り付くのは正しい。** 包は凸なので、持ち手の下の空洞は
/// 面積から引かれない——「凹みの深さ」ではなく「包が矩形をどれだけ埋めるか」を
/// 測っているためで、そしてその包こそが `level_rotation` を決めている。
/// 引いてしまうと、測り方と門が別の形を見ることになる。
///
/// **誤って回す件数がゼロになり**、代わりに楕円・L 字・三角の 4 件を見送る。
/// 見送りは「回さずに `ROTATE_AUTO_SKIPPED` で報せる」＝安全側の失敗なので
/// 受け入れる。回してしまうほうは、仕上がりを目で見るまで誰も気づけない。
///
/// **止めるのは `--rotate auto` だけである。** `level_rotation` の値そのものは
/// そのまま返す（`info` を見て自分で判断する経路を塞がない）。
pub const TILT_SHAPE_MIN_FILL: f64 = 0.85;

/// 提案した矩形の外に残ってよい塊の上限（画像に占める割合）。
///
/// **これは「外周が汚れているか」ではなく「出した答えが正しいか」を測る値である。**
///
/// 外周統計から汚染を当てる規則（例えば「`p50` が小さいのに `p90` が大きい」）は
/// 使わない。**外周だけでは「背景がざらついている」と「主体が外周に乗っている」を
/// 区別できない。**
///
/// - 偽陰性: `p50 < 5` は「背景にノイズが一切無い」ことを要求する。布・紙・
///   JPEG のノイズがあるだけで超えるので、**実写ではほぼ発火しない**
///   （リモコンの p50 は 11.9）。リポジトリ自身の織り目テクスチャ
///   （`woven_background_image`）の上に同じ汚染構図を置くと p50 が 6.30 まで
///   上がり、判定は素通しして誤った矩形を勧める。
/// - 偽陽性: 下端に影の帯があるだけの画像（p50 0.00 / p90 17.7）は、主体を
///   完璧に捉えている（area 14.1% / capture 98.1%）のに Low へ落ち、
///   `cutout` の警告が `BBOX_RECOMMENDED` から `SUBJECT_TOUCHES_EDGE`
///   ——この構図では誤診——へ戻ってしまう。
///
/// README が ΔE と勾配で既に突き当たったのと同型の限界である。
///
/// 代わりに**出した答えを検証する**。提案した矩形の外に、背景とは言えない
/// 大きな塊が残っていたら、その答えは主体を取りこぼしている。検証の
/// しきい値には `max(p50, UNIFORM_DELTA_E)` を使う——主体検出の
/// `max(p90, UNIFORM_DELTA_E)` は主体自身に汚染されている可能性があり、
/// **汚染を検出するのに汚染された物差しを使うことになる**ため。
///
/// 数値は**この実装**での実測である。
///
/// **合成の 11 枚は `tests/common` の `subject_scenes()` が作る。**
/// `cargo test --release --test cli -- --ignored print_the_subject_calibration`
/// で表ごと取り直せる。残り 2 枚は実写で、リポジトリには置けない。
///
/// | シーン | area | capture | leftover | 判定 |
/// |---|---|---|---|---|
/// | 画面外へ抜ける大きな物体 | 0.097 | 0.961 | **35.2%** | low |
/// | 同じ構図を織り目の上に置いたもの | 0.097 | 0.961 | **35.0%** | low |
/// | 画面の 4 割を占める物体だけ | 0.004 | 1.000 | **39.2%** | low |
/// | 下端に影の帯 | 0.147 | 0.974 | 4.0% | high |
/// | 下端に境界すれすれの帯 | 0.147 | 0.974 | 4.0% | high |
/// | 左辺に小道具 | 0.147 | 0.907 | 1.5% | high |
/// | なだらかな勾配の背景 | 0.149 | 0.933 | 3.7% | high |
/// | きれいなスタジオ背景 | 0.147 | 1.000 | 0.0% | high |
/// | 白地に淡色の商品 | 0.141 | 1.000 | 0.0% | high |
/// | 広い落ち影 | 0.208 | 1.000 | 0.0% | high |
/// | 商品が 2 つ | 0.091 | **0.500** | 9.1% | low |
/// | 不織布の上のリモコン（IMG_0251） | 0.234 | 0.979 | **4.1%** | high |
/// | 暗い机の上のキーボード（IMG_0238） | 0.004 | **0.508** | 23.8% | low |
///
/// **0.15 を選ぶ根拠**: high が正解のものの最大が 4.1%（実写のリモコン）、この
/// 規則で落とすべきものの最小が 23.8%（実写のキーボード）。0.15 は下へ 3.7 倍、
/// 上へ 1.6 倍の余裕を持つ。**上下の余裕が非対称なのは承知の上である。**
/// 誤って High にする（存在しない矩形を勧める）ほうが、誤って Low にする
/// （助言を出し損ねる）より害が大きいので、狭いほうの余裕を上側に置いてある。
///
/// 「商品が 2 つ」（9.1%）が 0.15 を下回るのは、後から読む人が必ず引っかかる点だが、
/// **この行は `capture_ratio` 0.500 で既に Low になっており、この規則が単独で
/// 支えている行ではない。** 2 つ目の商品を「取りこぼし」として leftover だけで
/// 弾こうとすると閾値を 0.09 付近まで下げることになり、影や小道具の側
/// （実写 4.1%、合成の帯 4.0%）との余裕が消える。役割を分けたまま置く。
///
/// **この表は背景のモデルに依らない。** 主体は 1 色の背景に対して測るからで、
/// 場に対して測る案を採らなかった理由は `cutout::analyse_background` にある。
pub const MAX_LEFTOVER_RATIO: f64 = 0.15;

/// 主体の候補（`SubjectHint::candidates`）に載せる塊の、画像に占める面積の下限。
///
/// **候補は「どれを商品とみなすか」を利用者が選ぶための一覧である。** 主体の
/// 判定（`MIN_AREA_RATIO` の 5%）より 1 桁低く置くのは、小さな付属品や
/// 2 つ目の商品を、判定に届かなくても選べるように見せるためである。1% は
/// 1000x1000 なら 100x100 相当で、測る縮小版（長辺 250px）では 625 画素ある。
/// それより小さい塊は、縮小で輪郭が数画素しか残らず矩形が信用できない。
///
/// 背景の粗さは候補に入らない。散った雑音は 1 つずつが小さいので
/// （実写のキーボードでは最大の塊ですら 0.4%）、この下限で落ちる。
pub const MIN_CANDIDATE_AREA_RATIO: f64 = 0.01;

/// 候補を返す数の上限。面積の大きい順に切る。
///
/// EC の 1 枚に意味のある商品が 8 つを超えることはまず無く、超えるなら
/// 一覧から選ぶ使い方そのものが成り立たない（集合写真は kiri の対象の外）。
/// JSON を際限なく太らせないための蓋である。
pub const MAX_CANDIDATES: usize = 8;

/// 主体候補をどれだけ信用してよいか。
///
/// 2 段しか置かないのは、この値の用途が「実行可能な助言を出してよいか」の
/// 一点に尽きるためである。中間の段を作っても、`--bbox` を勧めるか勧めないかの
/// 二択に潰れる。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    High,
    Low,
}

impl Confidence {
    pub fn is_high(self) -> bool {
        self == Confidence::High
    }
}

/// 信頼度が Low になった理由。
///
/// **3 つの Low は同じ言葉で説明できない。** 「主体を特定できませんでした
/// （面積 14.1%, 捕捉率 98.1%）」のように、自分が並べた数値と矛盾する文面を
/// 出さないために、理由を呼び出し側へ渡す。判定に使ったしきい値は
/// このモジュールの外へ出さない（`low_reason` が持つ）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LowReason {
    /// 塊はまとまっているが小さすぎる。商品として意味のある大きさに満たない
    AreaTooSmall,
    /// 背景と違う画素が画面に散っており、一つの塊になっていない
    NotOneBlob,
    /// 矩形の外にも背景でないものが大きく残っている＝主体を取りこぼしている
    LeftoverOutside,
}

/// 主体の候補 1 つ。「背景色から遠い画素」の連結した塊のうち、
/// `MIN_CANDIDATE_AREA_RATIO` 以上のもの。
///
/// **判定（`confidence`）は持たない。** 候補は「ここに何かがある」を言うだけで、
/// それが商品かどうか、どれを残すかは利用者が決める（bbox を自動で適用しないのと
/// 同じ理由。モジュールの doc）。
#[derive(Debug, Clone, PartialEq)]
pub struct SubjectCandidate {
    /// 原寸座標での外接矩形 [x1, y1, x2, y2]。主体と同じく 1% 広げてある
    pub bbox: [u32; 4],
    /// 0.0-1.0 の正規化座標。`--bbox --normalized` にそのまま渡せる
    pub normalized_bbox: [f64; 4],
    /// この塊が画像に占める割合
    pub area_ratio: f64,
    /// この塊の平均色と背景色の色差(ΔE)
    pub delta_e: f64,
    /// この塊が画像の外周に接しているか（広げる前の塊で判じる）
    pub touches_edge: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubjectHint {
    /// 原寸座標での外接矩形 [x1, y1, x2, y2]
    pub bbox: [u32; 4],
    /// 0.0-1.0 の正規化座標。`--bbox --normalized` にそのまま渡せる
    pub normalized_bbox: [f64; 4],
    /// 最大連結成分が画像に占める割合
    pub area_ratio: f64,
    /// 閾値を超えた画素のうち最大連結成分が占める割合。
    /// 主体がまとまった塊であれば高い。散った雑音なら低い
    pub capture_ratio: f64,
    /// 主体候補の代表色と背景色の色差(ΔE)。
    ///
    /// 代表色は**最大成分の平均色**である。**白黒ツートンの商品では平均が
    /// 中間の灰色になり、どちらの色より背景に近い値が出る。** 単一の値で
    /// 「商品の色」を語る以上避けられない限界で、`NOT_SEPARABLE`
    /// （この値が外周 ΔE の p50 を下回ったら救えないと断じる分岐）は
    /// そのぶん保守的に外れる——救える画像を「救えない」と言いうる。
    ///
    /// 成分の色の分布を持てば分けられるが、そのときは「主体の色」ではなく
    /// 「主体と背景が分離できるか」を測る別の指標になる。ここでは踏み込まない。
    pub delta_e: f64,
    /// **提案した矩形の外**にある「背景とは言えない画素」の、最大連結成分が
    /// 画像に占める割合。大きければ、この矩形は主体を取りこぼしている。
    ///
    /// 判定に使うしきい値は主体検出のものより低い（`MAX_LEFTOVER_RATIO` 参照）。
    pub leftover_ratio: f64,
    pub touches_edge: bool,
    /// 主体の最小外接矩形が軸に揃う回転角(度)。**`--rotate` にそのまま渡せる。**
    ///
    /// `normalized_bbox` と同じく「次の一手をそのまま書ける形」で返す。傾き
    /// そのもの（符号を反転して渡す値）にしないのは、符号を取り違える余地を
    /// 残さないためである。範囲は (-45, 45]。
    ///
    /// **自動では適用しない。** 傾きを直すかどうかは構図の判断で、`bbox` と
    /// 同じ扱いである。
    ///
    /// どの角度でも外接矩形の面積が変わらない形（円、辺の多い多角形）では
    /// `None`。0 と答えると「傾いていないと測り切った」に読めるが、実際には
    /// 測れていない。
    ///
    /// **分解能は 0.1〜0.5 度である。** 主体は長辺 `MEASURE_LONG_EDGE` へ縮めて
    /// から測るので、輪郭の量子化がそのまま角度の誤差になる（実測: 真値 0.5 度
    /// で 0.0、1.0 度で 0.97、12.0 度で 11.98）。**0.5 度を下回る差を有意と
    /// 読んではならない。**
    pub level_rotation: Option<f64>,
    /// 凸包の面積 / 最小面積外接矩形の面積。**`level_rotation` をどれだけ
    /// 信用してよいかを言う値である。**
    ///
    /// 1.0 に近いほど、最小外接矩形がその形を実際に describe している。長方形は
    /// 1.0、角丸で 0.98、取っ手つきで 0.88 あたりまで落ち、**円は π/4≈0.785 が
    /// 上限**である。`--rotate auto` はこれが `TILT_SHAPE_MIN_FILL`（0.85）
    /// 未満なら回さない——較正表はそちらの doc にある。
    ///
    /// 名前に `level_` を冠するのは、これが単体で意味を持つ形状の指標ではなく
    /// **`level_rotation` に係る値**だからである。`_ratio` は `area_ratio` /
    /// `capture_ratio` / `leftover_ratio` と同じ「0.0-1.0 の比」を言う。
    ///
    /// `level_rotation` が `None`（どの角度でも面積が変わらず測れない形）なら
    /// ここも `None`。**同じ凸包から同時に出る値なので、片方だけが `Some` に
    /// なることは無い。**
    pub level_fill_ratio: Option<f64>,
    /// 主体の統計を測った外周の帯の幅(px)。
    ///
    /// 既定では `--border` と同じだが、`--border` が短辺の 3% を超えると
    /// ここで頭打ちになる（`calibrated_border`）。**`--border` は背景色の
    /// 推定範囲を決める値で、主体の較正のための値ではない。**
    pub border: u32,
    pub confidence: Confidence,
    /// 主体の候補。面積の大きい順で、最大 `MAX_CANDIDATES` 個。
    ///
    /// **先頭は主体そのもの**（`bbox` と同じ矩形）である。ただし主体の塊が
    /// `MIN_CANDIDATE_AREA_RATIO` に届かなければ空になる。主体と同じ
    /// 「背景色から遠い画素」の集合から取るので、主体の閾値を越えられない物
    /// （外周を汚染して閾値を吊り上げた大きな物体）は候補にも現れない
    pub candidates: Vec<SubjectCandidate>,
}

impl SubjectHint {
    /// 商品と呼べる大きさの塊が 2 つ以上写っていれば、それらを返す。
    ///
    /// **主体の判定と同じしきい値を、塊ごとに当てる。** 各候補が
    /// `MIN_AREA_RATIO` 以上で、それらを合わせると閾値を越えた画素の
    /// `MIN_CAPTURE_RATIO` 以上を占めること。1 つ目の条件が小道具や影の帯を、
    /// 2 つ目が背景の粗さ（塊が散っている）を落とす。どちらも主体の
    /// `confidence` が使う値そのもので、新しいしきい値は足していない。
    ///
    /// 「商品が 2 つ」の構図は、主体を 1 つに絞る問いでは `capture_ratio`
    /// 0.5 で Low になる。Low は「この矩形を勧めない」であって「商品が無い」
    /// ではない——どれを残すかを利用者が選べるように、ここで別に言う。
    pub fn multiple_subjects(&self) -> Option<Vec<&SubjectCandidate>> {
        if self.capture_ratio <= 0.0 {
            return None;
        }
        let big: Vec<&SubjectCandidate> = self
            .candidates
            .iter()
            .filter(|c| c.area_ratio >= MIN_AREA_RATIO)
            .collect();
        if big.len() < 2 {
            return None;
        }
        // 閾値を越えた画素の総量は、最大の塊とその捕捉率から戻せる
        let far_ratio = self.area_ratio / self.capture_ratio;
        let captured: f64 = big.iter().map(|c| c.area_ratio).sum::<f64>() / far_ratio;
        (captured >= MIN_CAPTURE_RATIO).then_some(big)
    }

    /// `confidence` が Low なら、その理由を返す。High なら `None`。
    ///
    /// 判定式と同じ順に見る。複数当てはまるときは最初のものを返す——
    /// 助言は 1 本しか出せないので、**最も根の深いもの**（塊がそもそも小さい）
    /// から順に並べてある。
    pub fn low_reason(&self) -> Option<LowReason> {
        if self.confidence.is_high() {
            return None;
        }
        if self.area_ratio < MIN_AREA_RATIO {
            Some(LowReason::AreaTooSmall)
        } else if self.capture_ratio < MIN_CAPTURE_RATIO {
            Some(LowReason::NotOneBlob)
        } else {
            Some(LowReason::LeftoverOutside)
        }
    }
}

/// 背景推定を手がかりに、商品と思われる塊の外接矩形を求める。
///
/// 閾値を超えた画素が 1 つも無ければ（＝背景しか写っていなければ）`None`。
/// 空の画像でも `None` を返す。**「主体が無い」と「測っていない」は別なので、
/// 呼び出し側は `None` をそのまま `null` として報告すること。**
pub fn detect_subject(
    image: &RgbaImage,
    background: &BackgroundEstimate,
    border: u32,
) -> Option<SubjectHint> {
    if image.width() == 0 || image.height() == 0 {
        return None;
    }
    detect_subject_on(image, background, border, downscale(image))
}

/// `detect_subject` の、測る縮小版（`downscale` の結果）を呼び出し側が渡す版。
///
/// 縮小は背景の見立てに依らないので、見立てと同時に作れる
/// （`cutout::see_background`）。縮小に失敗したなら `None` を渡す。
pub(crate) fn detect_subject_on(
    image: &RgbaImage,
    background: &BackgroundEstimate,
    border: u32,
    small: Option<RgbaImage>,
) -> Option<SubjectHint> {
    let (full_w, full_h) = (image.width(), image.height());
    if full_w == 0 || full_h == 0 {
        return None;
    }
    // **主体は自分の帯で測る。** `--border` が短辺の 3% を超えたときだけ、
    // その幅で測り直す（`calibrated_border`）。既定の `--border 2` では
    // 頭打ちに掛からないので、**1 度も測り直さない**
    let capped = calibrated_border(full_w, full_h, border);
    let background = background_for(image, background, border, capped);
    let small = small?;
    let (w, h) = (small.width(), small.height());

    // 閾値の下限に UNIFORM_DELTA_E を置く。均一背景では外周の p90 がほぼ 0 に
    // なり、それを閾値にすると JPEG の圧縮ノイズまで「背景と違う」になる。
    // 逆にざらついた背景では p90 がそのまま「背景の揺らぎの上限」を語る。
    //
    // p90 を使う以上、**外周サンプルの 1 割以上を商品が占めると p90 が
    // 商品の色差を指し**、その商品は自分で作った閾値を越えられなくなる。
    // 商品が大きく見切れている構図がそれにあたる。
    //
    // **このとき何も残らないとは限らない。** 縮小（Lanczos3）が走るサイズでは、
    // 追い出された商品の輪郭にリンギングが 1px の帯として残り、それが `far` の
    // ほぼ全部になる。すると `capture_ratio` が 1.0 近くに張り付き、**誤検出を
    // 弾くはずの捕捉率が誤検出を後押しする向きに反転する。** 合成シーン
    // （左 35% を占める灰色の物体＋小さい暗い四角、600px）では、大きいほうを
    // まるごと外した矩形が capture 0.96 / confidence high で返る。
    // その助言に従えば大きいほうが丸ごと消える。
    //
    // **それを外周統計から当てにはいかない**（`MAX_LEFTOVER_RATIO` 参照）。
    // 代わりに、求めた矩形の外に何が残ったかを後段で検証する。数値は返す。
    // 「主体が無い」ではなく「この画像の主体は信用できない」だからで、
    // 助言に使わせなければ害は無い
    let threshold = background.delta_e.p90.max(UNIFORM_DELTA_E);

    let mut far = vec![false; (w as usize) * (h as usize)];
    let mut far_count = 0usize;
    for y in 0..h {
        for x in 0..w {
            let p = small.get_pixel(x, y).0;
            // 透明な画素は色を持たない。切り抜き済みの再処理で、透明部分を
            // 「背景と違う」と数えると主体が画像全体に広がる
            if p[3] < 128 {
                continue;
            }
            if delta_e_rgb([p[0], p[1], p[2]], background.rgb) > threshold {
                far[(y as usize) * (w as usize) + (x as usize)] = true;
                far_count += 1;
            }
        }
    }
    if far_count == 0 {
        return None;
    }
    hint_from(
        &small,
        (full_w, full_h),
        &background,
        capped,
        &far,
        far_count,
    )
}

/// セグメンテーションモデルの確率マップから主体を求める。
///
/// **色の代わりにモデルの確率で「背景でない画素」を決めるだけ**で、面積・
/// 捕捉率・取りこぼし・信頼度の判定は `detect_subject` とまったく同じものを
/// 通る。別の物差しで別の `confidence` を作ると、`info --segment` と
/// `info` の返す `high` が別の意味になり、エージェントは両者を比べられない。
///
/// しきい値は 0.5 である。`SEG_FG` / `SEG_BG`（0.9 / 0.03）は「言い切っている
/// 芯」を採るための値で、**矩形はモデルが前景寄りだと言った範囲まで含めないと
/// 商品を削る**。bbox は切り抜きの外枠であって確定領域ではない。
///
/// `delta_e` と `leftover_ratio` は色から測る（`detect_subject` と同じ）。
/// 前者は「この矩形の中身は背景と色で見分けられるか」を、後者は「矩形の外に
/// 何を置き去りにしたか」を問うており、どちらもモデルの自己申告ではなく
/// 画像そのものに聞くべきものである。
pub fn detect_subject_from_probability(
    image: &RgbaImage,
    background: &BackgroundEstimate,
    border: u32,
    probability: &crate::segment::Probability,
) -> Option<SubjectHint> {
    let (full_w, full_h) = (image.width(), image.height());
    if full_w == 0 || full_h == 0 {
        return None;
    }
    let small = downscale(image)?;
    let (w, h) = (small.width(), small.height());

    let mut far = vec![false; (w as usize) * (h as usize)];
    let mut far_count = 0usize;
    for y in 0..h {
        for x in 0..w {
            if probability.at(x, y, w, h) >= 0.5 {
                far[(y as usize) * (w as usize) + (x as usize)] = true;
                far_count += 1;
            }
        }
    }
    if far_count == 0 {
        return None;
    }
    // モデルが決める `far` は外周の帯に依らないが、`delta_e` と
    // `leftover_ratio` は色から測るので、帯の規約は色の経路と揃える
    let capped = calibrated_border(full_w, full_h, border);
    let background = background_for(image, background, border, capped);
    hint_from(
        &small,
        (full_w, full_h),
        &background,
        capped,
        &far,
        far_count,
    )
}

/// 主体の帯（`capped`）で測った背景の見立て。帯が `border` と同じなら測り直さない。
fn background_for<'a>(
    image: &RgbaImage,
    background: &'a BackgroundEstimate,
    border: u32,
    capped: u32,
) -> Cow<'a, BackgroundEstimate> {
    if capped == border {
        Cow::Borrowed(background)
    } else {
        Cow::Owned(crate::cutout::background::estimate_background(
            image, capped,
        ))
    }
}

/// 「背景でない画素」の集合から主体候補を組み立てる。
///
/// **色で決めたかモデルで決めたかに関わらず、ここから先は同じ。** 判定の
/// しきい値（面積・捕捉率・取りこぼし）を 2 箇所に置くと、片方だけ較正した
/// ときに同じ `confidence` が二つの意味を持つ。
fn hint_from(
    small: &RgbaImage,
    full: (u32, u32),
    background: &BackgroundEstimate,
    border: u32,
    far: &[bool],
    far_count: usize,
) -> Option<SubjectHint> {
    let (full_w, full_h) = full;
    let (w, h) = (small.width(), small.height());
    let components = components(small, far, w, h);
    let largest = pick_largest(&components)?;

    let area_ratio = largest.area as f64 / (w as f64 * h as f64);
    let capture_ratio = largest.area as f64 / far_count as f64;
    let mean = largest.sum.map(|s| (s / largest.area as u64) as u8);
    let delta_e = delta_e_rgb(mean, background.rgb);

    // 見切れの判定は**広げる前の**塊で行う。1% の余白は測定誤差を吸収する
    // ためのもので、それが端に届いたことを「商品が見切れている」と読むのは
    // 余白の意味を取り違えている
    let touches_edge =
        largest.x1 == 0 || largest.y1 == 0 || largest.x2 + 1 == w || largest.y2 + 1 == h;

    let normalized = expand(
        [
            largest.x1 as f64 / w as f64,
            largest.y1 as f64 / h as f64,
            (largest.x2 + 1) as f64 / w as f64,
            (largest.y2 + 1) as f64 / h as f64,
        ],
        BBOX_MARGIN,
    );

    // **出した答えを検証する。** 1% を広げる前の矩形で測るのは、余白が
    // 測定誤差の吸収であって「主体と認めた範囲」ではないため。広げた矩形で
    // 測ると、外に残った塊のふちを 1% ぶん削って小さく見せることになる
    let leftover_ratio = leftover_outside(
        small,
        background,
        (largest.x1, largest.y1, largest.x2, largest.y2),
    );

    // 面積と捕捉率は「見つけたものが主体らしいか」しか言わない。**見落として
    // いないか**は、矩形の外に何が残ったかにしか現れない。この 1 行が無いと、
    // 商品を外した矩形ほど高い捕捉率を得る
    let confidence = if area_ratio >= MIN_AREA_RATIO
        && capture_ratio >= MIN_CAPTURE_RATIO
        && leftover_ratio < MAX_LEFTOVER_RATIO
    {
        Confidence::High
    } else {
        Confidence::Low
    };

    // 角度と充填率は**同じ凸包から一度に**出す。包を 2 度組むと、値が食い違う
    // 余地を作ったうえで走査を二重に払うことになる
    let tilt = level_tilt(&row_extremes(far, w, h, largest.seed));

    let candidates = candidates_from(&components, small, background, (full_w, full_h));

    Some(SubjectHint {
        candidates,
        bbox: to_pixels(normalized, full_w, full_h),
        normalized_bbox: normalized,
        area_ratio,
        capture_ratio,
        delta_e,
        leftover_ratio,
        touches_edge,
        level_rotation: tilt.as_ref().map(|t| t.rotation),
        level_fill_ratio: tilt.as_ref().map(|t| t.fill),
        border,
        confidence,
    })
}

/// 提案した矩形の外に残った「背景とは言えない画素」の、最大の塊の面積比。
///
/// `rect` は縮小座標での閉区間 `(x1, y1, x2, y2)`（**1% を広げる前**のもの）。
///
/// しきい値に `max(p50, UNIFORM_DELTA_E)` を使うのが要点である。主体検出側の
/// `max(p90, UNIFORM_DELTA_E)` は、主体が外周に乗っていれば主体自身の色差まで
/// 吊り上がっている。**その物差しで検証すると、取りこぼした物体ほど
/// 「背景」と数えられて leftover が 0 に落ちる。** 低いほうを使えば、背景の
/// 中央値を超えるものは残らず数に入る。
///
/// 最大の塊だけを見るのは、`capture_ratio` と同じ理由——ノイズや圧縮の
/// ざらつきは画面中に散るので、まとまった大きさにはならない。
fn leftover_outside(
    small: &RgbaImage,
    background: &BackgroundEstimate,
    rect: (u32, u32, u32, u32),
) -> f64 {
    let (w, h) = (small.width(), small.height());
    let outside_threshold = background.delta_e.p50.max(UNIFORM_DELTA_E);
    let (x1, y1, x2, y2) = rect;

    let mut outside = vec![false; (w as usize) * (h as usize)];
    for y in 0..h {
        for x in 0..w {
            if (x1..=x2).contains(&x) && (y1..=y2).contains(&y) {
                continue;
            }
            let p = small.get_pixel(x, y).0;
            // 透明画素は色を持たない。`far` と同じ扱いにする
            if p[3] < 128 {
                continue;
            }
            if delta_e_rgb([p[0], p[1], p[2]], background.rgb) > outside_threshold {
                outside[(y as usize) * (w as usize) + (x as usize)] = true;
            }
        }
    }

    largest_component(small, &outside, w, h)
        .map(|c| c.area as f64 / (w as f64 * h as f64))
        .unwrap_or(0.0)
}

/// 長辺が `MEASURE_LONG_EDGE` を超えていれば縮小する。既に小さければ複製する。
///
/// 既存のリサイズ経路（Lanczos3・事前乗算つき）を使う。ここだけ別の補間を
/// 書くと、同じ画像に対して kiri の中に二つの縮小結果が存在することになる。
pub(crate) fn downscale(image: &RgbaImage) -> Option<RgbaImage> {
    let (w, h) = (image.width(), image.height());
    if w.max(h) <= MEASURE_LONG_EDGE {
        return Some(image.clone());
    }
    let (width, height) = if w >= h {
        (Some(MEASURE_LONG_EDGE), None)
    } else {
        (None, Some(MEASURE_LONG_EDGE))
    };
    let spec = ResizeSpec {
        width,
        height,
        fit: FitMode::Contain,
        allow_upscale: false,
    };
    // 主体の推定は付随情報であって成果物ではない。縮小に失敗しても
    // 切り抜き本体を巻き添えにせず、「測れなかった」として黙って引き下がる
    let plan = plan((w, h), &spec).ok()?;
    apply(image, &plan).ok()
}

/// 連結成分の面積・外接矩形・色の総和。
#[derive(Clone)]
struct Component {
    area: usize,
    x1: u32,
    y1: u32,
    x2: u32,
    y2: u32,
    sum: [u64; 3],
    /// 走査がこの成分に最初に触れた画素。**傾きを測るときに、同じ成分を
    /// もう一度だけ辿り直すための入口である**（`row_extremes`）
    seed: (u32, u32),
}

/// `far` の 4-連結成分を走査の順にすべて返す。
///
/// `morphology::remove_specks` の走査を流用しないのは、あちらが
/// 「面積の下限に満たない成分を消した `Mask`」しか返さず、成分の同一性
/// （どれが最大か、その外接矩形はどこか）を外へ出さないためである。
/// 返す物が違うので、共有できるのは連結の骨格だけになる（あちらは行ごとの
/// ランを `morphology::Runs::components` で結ぶ）。
///
/// 4-連結にするのは仕様どおり。8-連結にすると、斜めに 1px ずつ触れ合う
/// 背景の粗さが 1 つの巨大な成分として繋がり、`capture_ratio` が
/// 「まとまっているか」を語らなくなる。
fn components(image: &RgbaImage, far: &[bool], w: u32, h: u32) -> Vec<Component> {
    let stride = w as usize;
    let mut visited = vec![false; far.len()];
    let mut stack: Vec<(u32, u32)> = Vec::new();
    let mut found: Vec<Component> = Vec::new();

    for y in 0..h {
        for x in 0..w {
            let start = (y as usize) * stride + (x as usize);
            if visited[start] || !far[start] {
                continue;
            }
            visited[start] = true;
            stack.clear();
            stack.push((x, y));

            let mut comp = Component {
                area: 0,
                x1: x,
                y1: y,
                x2: x,
                y2: y,
                sum: [0; 3],
                seed: (x, y),
            };
            while let Some((cx, cy)) = stack.pop() {
                comp.area += 1;
                let p = image.get_pixel(cx, cy).0;
                for (c, slot) in comp.sum.iter_mut().enumerate() {
                    *slot += u64::from(p[c]);
                }
                comp.x1 = comp.x1.min(cx);
                comp.y1 = comp.y1.min(cy);
                comp.x2 = comp.x2.max(cx);
                comp.y2 = comp.y2.max(cy);
                for (nx, ny) in neighbors(cx, cy, w, h) {
                    let i = (ny as usize) * stride + (nx as usize);
                    if visited[i] || !far[i] {
                        continue;
                    }
                    visited[i] = true;
                    stack.push((nx, ny));
                }
            }
            found.push(comp);
        }
    }
    found
}

/// 成分のうち最大のもの。面積が並べば走査で先に触れたほう。
fn pick_largest(components: &[Component]) -> Option<&Component> {
    let mut best: Option<&Component> = None;
    for comp in components {
        if best.is_none_or(|b| comp.area > b.area) {
            best = Some(comp);
        }
    }
    best
}

/// `far` の 4-連結成分のうち最大のもの。
fn largest_component(image: &RgbaImage, far: &[bool], w: u32, h: u32) -> Option<Component> {
    let found = components(image, far, w, h);
    pick_largest(&found).cloned()
}

/// 成分から候補の一覧を組む。面積の大きい順、並べば走査の順。
///
/// **安定な並べ替えなので、先頭は `pick_largest` と同じ成分になる。** 主体と
/// 候補の先頭が別の塊を指すことは無い。
fn candidates_from(
    components: &[Component],
    small: &RgbaImage,
    background: &BackgroundEstimate,
    full: (u32, u32),
) -> Vec<SubjectCandidate> {
    let (w, h) = (small.width(), small.height());
    let total = w as f64 * h as f64;
    let mut big: Vec<&Component> = components
        .iter()
        .filter(|c| c.area as f64 / total >= MIN_CANDIDATE_AREA_RATIO)
        .collect();
    big.sort_by_key(|c| std::cmp::Reverse(c.area));
    big.truncate(MAX_CANDIDATES);
    big.into_iter()
        .map(|c| {
            let normalized = expand(
                [
                    c.x1 as f64 / w as f64,
                    c.y1 as f64 / h as f64,
                    (c.x2 + 1) as f64 / w as f64,
                    (c.y2 + 1) as f64 / h as f64,
                ],
                BBOX_MARGIN,
            );
            let mean = c.sum.map(|s| (s / c.area as u64) as u8);
            SubjectCandidate {
                bbox: to_pixels(normalized, full.0, full.1),
                normalized_bbox: normalized,
                area_ratio: c.area as f64 / total,
                delta_e: delta_e_rgb(mean, background.rgb),
                touches_edge: c.x1 == 0 || c.y1 == 0 || c.x2 + 1 == w || c.y2 + 1 == h,
            }
        })
        .collect()
}

/// 成分の行ごとの左端・右端。`None` の行はその成分の画素が無い。
///
/// **凸包の頂点は必ずこの中にある。** 行ごとの左右の端より外に成分の画素は
/// 無いのだから、包の頂点になりうるのは端の画素だけである。成分の全画素を
/// 積むと 1500px 級の縮小版でも百万点になるが、これなら高さぶんで済む。
fn row_extremes(far: &[bool], w: u32, h: u32, seed: (u32, u32)) -> Vec<Option<(u32, u32)>> {
    let stride = w as usize;
    let mut rows: Vec<Option<(u32, u32)>> = vec![None; h as usize];
    let mut visited = vec![false; far.len()];
    let mut stack = vec![seed];
    visited[(seed.1 as usize) * stride + (seed.0 as usize)] = true;
    while let Some((cx, cy)) = stack.pop() {
        let slot = &mut rows[cy as usize];
        *slot = Some(match *slot {
            None => (cx, cx),
            Some((lo, hi)) => (lo.min(cx), hi.max(cx)),
        });
        for (nx, ny) in neighbors(cx, cy, w, h) {
            let i = (ny as usize) * stride + (nx as usize);
            if visited[i] || !far[i] {
                continue;
            }
            visited[i] = true;
            stack.push((nx, ny));
        }
    }
    rows
}

/// `level_tilt` の答え。**角度と、その角度をどれだけ信用してよいかの対。**
///
/// 2 つを 1 つの戻り値に畳むのは、**どちらも同じ凸包から出る**ためである。
/// 別々の関数にすると同じ包を 2 度組むことになり、それ以上に、
/// 「角度は出ているのに充填率は別の形から測った」という食い違いを
/// 型の上で許してしまう。
struct Tilt {
    /// 最小外接矩形が軸に揃う回転角(度)。`--rotate` にそのまま渡せる
    rotation: f64,
    /// 凸包の面積 / 最小面積外接矩形の面積（`SubjectHint::level_fill_ratio`）
    fill: f64,
}

/// 最小外接矩形が軸に揃う回転角(度)と、その矩形が形をどれだけ説明しているか。
///
/// 角度は `--rotate` にそのまま渡せる向きで返す。
///
/// **「主体をどれだけ回せば水平になるか」を直接返す。** 傾きそのもの（符号を
/// 反転して渡す値）ではないのは、`normalized_bbox` が `--bbox --normalized`
/// にそのまま渡せる形であるのと同じ理由である——エージェントが符号を
/// 取り違える余地を残さない。
///
/// 求め方は最小面積外接矩形（rotating calipers の素朴版）である。凸包の
/// 最小面積外接矩形は**必ず包の辺のどれかと平行**なので、辺ごとに包を回して
/// 軸並行の外接矩形の面積を測り、最小のものを採る。包の頂点は多くて数百なので
/// O(h²) で足りる。
///
/// **丸いものには答えない。** どの角度でも面積が変わらない形（円、正多角形の
/// ように辺が多い形）では最小の位置が雑音で決まる。面積の最大と最小の差が
/// `TILT_AMBIGUOUS` を切ったら `None` を返す——「0 度」と答えると、
/// 傾いていないことを測り切ったように読める。
///
/// **ほぼ同じ面積の最小が 2 つある形は捕まえられない。** L 字や十字のように、
/// 無関係な 2 つの角度がほぼ同じ外接矩形を作る形では、1 画素の違いで答えが
/// 跳ぶ（同じ入力からは同じ答えが出るので決定的ではあるが、入力の微差に対して
/// 連続ではない）。`TILT_AMBIGUOUS` は「全向きで平ら」しか見ていないので、
/// ここは通ってしまう。
///
/// **`fill` がその穴を引き受ける。** 最小外接矩形が物の向きを語るのは、その物が
/// 実際に矩形に近いときだけである。包が矩形をどれだけ埋めているかを同じ包から
/// 測って返し、**角度を採るかどうかの判断は呼び出し側へ委ねる**——値そのものは
/// `info` が今までどおり配るので、ここで `None` に潰してはならない
/// （`TILT_SHAPE_MIN_FILL` 参照）。
///
/// 座標系は y 下向きなので、標準の回転行列がそのまま画面上の時計回りになる。
/// `kiri rotate` の「時計回りが正」と一致する。
fn level_tilt(rows: &[Option<(u32, u32)>]) -> Option<Tilt> {
    let mut points: Vec<(f64, f64)> = Vec::new();
    for (y, row) in rows.iter().enumerate() {
        let Some((lo, hi)) = *row else { continue };
        let fy = y as f64 + 0.5;
        points.push((f64::from(lo) + 0.5, fy));
        if hi != lo {
            points.push((f64::from(hi) + 0.5, fy));
        }
    }
    let hull = convex_hull(points);
    if hull.len() < 3 {
        return None;
    }

    let (mut best, mut lo_area, mut hi_area) = (0.0f64, f64::INFINITY, 0.0f64);
    for i in 0..hull.len() {
        let (ax, ay) = hull[i];
        let (bx, by) = hull[(i + 1) % hull.len()];
        let (dx, dy) = (bx - ax, by - ay);
        if dx.hypot(dy) <= f64::EPSILON {
            continue;
        }
        // 辺を x 軸へ寝かせる回転。**これがそのまま `--rotate` の値である**
        let angle = -dy.atan2(dx);
        let area = bbox_area(&hull, angle);
        if area < lo_area {
            lo_area = area;
            best = angle;
        }
        // **曖昧さの物差しには辺と無関係な向きも要る。** 最小は辺の向きからしか
        // 出ない（最小面積外接矩形の定理）が、最大は辺の上には無い。凸包が
        // ちょうど矩形なら 4 本の辺がすべて同じ面積を返すので、辺だけを見ると
        // 「どの角度でも面積が変わらない」＝円と同じ、と判じてしまう。
        // 正面から撮った箱がまさにそれで、測り切れているのに `None` になってしまう
        hi_area = hi_area.max(area).max(bbox_area(&hull, angle + FRAC_PI_4));
    }
    if !lo_area.is_finite() || lo_area <= 0.0 || hi_area <= 0.0 {
        return None;
    }
    if (hi_area - lo_area) / hi_area < TILT_AMBIGUOUS {
        return None;
    }

    // 90 度ごとに同じ矩形になるので、(-45, 45] へ畳む。**回すのは水平を出す
    // ためであって、商品を横倒しにするためではない**
    let mut deg = best.to_degrees() % 90.0;
    if deg > 45.0 {
        deg -= 90.0;
    } else if deg <= -45.0 {
        deg += 90.0;
    }
    // `-0.0` を返さない。JSON に出ると「負の傾き」に見えるうえ、丸めた値の
    // 符号がその場の浮動小数の端数で決まることになる
    Some(Tilt {
        rotation: deg + 0.0,
        // **分母は最小の面積である。** 最大（`hi_area`）で割ると、傾きの
        // 曖昧さと形の矩形らしさが同じ 1 つの値に混ざる。ここで言いたいのは
        // 「採ろうとしているその矩形が、形をどれだけ説明しているか」なので、
        // 採る矩形＝最小のものと比べる。上限は 1.0（包が矩形そのもの）
        fill: (hull_area(&hull) / lo_area).min(1.0),
    })
}

/// 凸包の面積（靴紐公式）。頂点の巡回順に依らないよう絶対値を採る。
fn hull_area(hull: &[(f64, f64)]) -> f64 {
    let mut twice = 0.0;
    for i in 0..hull.len() {
        let (ax, ay) = hull[i];
        let (bx, by) = hull[(i + 1) % hull.len()];
        twice += ax * by - bx * ay;
    }
    twice.abs() / 2.0
}

/// 凸包を `angle` だけ回したときの、軸並行の外接矩形の面積。
fn bbox_area(hull: &[(f64, f64)], angle: f64) -> f64 {
    let (sin, cos) = angle.sin_cos();
    let (mut x1, mut y1, mut x2, mut y2) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for &(px, py) in hull {
        let (rx, ry) = (px * cos - py * sin, px * sin + py * cos);
        x1 = x1.min(rx);
        y1 = y1.min(ry);
        x2 = x2.max(rx);
        y2 = y2.max(ry);
    }
    (x2 - x1) * (y2 - y1)
}

/// 単調連鎖法（Andrew）による凸包。反時計回り（y 下向きなので画面では時計回り）。
///
/// 同一直線上の点は落とす。残すと辺の数だけ同じ角度を測り直すことになる。
fn convex_hull(mut points: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    points.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let cross = |o: (f64, f64), a: (f64, f64), b: (f64, f64)| {
        (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
    };
    let mut hull: Vec<(f64, f64)> = Vec::with_capacity(points.len() * 2);
    for &p in points.iter() {
        while hull.len() >= 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0 {
            hull.pop();
        }
        hull.push(p);
    }
    let lower = hull.len() + 1;
    for &p in points.iter().rev() {
        while hull.len() >= lower && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0 {
            hull.pop();
        }
        hull.push(p);
    }
    hull.pop();
    hull
}

fn neighbors(x: u32, y: u32, w: u32, h: u32) -> impl Iterator<Item = (u32, u32)> {
    [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)]
        .into_iter()
        .filter_map(move |(dx, dy)| {
            let (nx, ny) = (x as i64 + dx, y as i64 + dy);
            if nx < 0 || ny < 0 || nx >= i64::from(w) || ny >= i64::from(h) {
                None
            } else {
                Some((nx as u32, ny as u32))
            }
        })
}

/// 正規化した矩形を各辺の外側へ `margin` だけ広げ、0.0-1.0 へ収める。
fn expand(bbox: [f64; 4], margin: f64) -> [f64; 4] {
    [
        (bbox[0] - margin).clamp(0.0, 1.0),
        (bbox[1] - margin).clamp(0.0, 1.0),
        (bbox[2] + margin).clamp(0.0, 1.0),
        (bbox[3] + margin).clamp(0.0, 1.0),
    ]
}

/// 正規化座標を原寸の画素座標へ戻す。
///
/// `x2` / `y2` は内包する端の画素を指す（`--bbox` の解釈と同じ）ので、
/// 幅を掛けた値から 1 を引き、`x1` を下回らせない。
///
/// 左上は画像の最後の画素より内側へ収める。`clamp` は下限が上限を超えると
/// panic する。`x1` が `w` に達すると
/// `clamp(x1 + 1, w)` の下限が上限を上回るため、**寸法の計算がここで落ちる。**
/// 現状 `bbox[0]` は 1.0 未満に収まるので到達しないが、`to_pixels` は
/// 座標変換の関数であって呼び出し側の性質を前提にしてよい理由が無い。
fn to_pixels(bbox: [f64; 4], w: u32, h: u32) -> [u32; 4] {
    let x1 = ((bbox[0] * f64::from(w)).floor().max(0.0) as u32).min(w.saturating_sub(1));
    let y1 = ((bbox[1] * f64::from(h)).floor().max(0.0) as u32).min(h.saturating_sub(1));
    let x2 = ((bbox[2] * f64::from(w)).ceil() as u32).clamp(x1 + 1, w.max(x1 + 1)) - 1;
    let y2 = ((bbox[3] * f64::from(h)).ceil() as u32).clamp(y1 + 1, h.max(y1 + 1)) - 1;
    [x1, y1, x2, y2]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cutout::background::{DEFAULT_BORDER, estimate_background};
    use image::Rgba;

    /// 背景色の上に矩形の商品を置いた画像を作る。
    fn scene(
        size: (u32, u32),
        bg: [u8; 3],
        product: [u8; 3],
        rect: (u32, u32, u32, u32),
    ) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(size.0, size.1, Rgba([bg[0], bg[1], bg[2], 255]));
        let (x1, y1, x2, y2) = rect;
        for y in y1..=y2 {
            for x in x1..=x2 {
                img.put_pixel(x, y, Rgba([product[0], product[1], product[2], 255]));
            }
        }
        img
    }

    fn detect(img: &RgbaImage) -> Option<SubjectHint> {
        let bg = estimate_background(img, DEFAULT_BORDER);
        detect_subject(img, &bg, DEFAULT_BORDER)
    }

    /// 外周を汚染するシーン。**縮小が走る 600px で作る。**
    ///
    /// 左端から x<210 までを灰色の物体が占め、上下左右のうち 3 辺に掛かるので
    /// 外周サンプルの 1 割を軽く超える。それとは別に、灰色よりずっと濃い
    /// 小さな四角を右下寄りに置く。汚染された閾値（灰色の ΔE）を越えられるのは
    /// この四角だけなので、主体候補は「大きいほうを外した小さいほう」になる。
    fn poisoned_scene() -> RgbaImage {
        let mut img = RgbaImage::from_pixel(600, 600, Rgba([250, 250, 248, 255]));
        for y in 0..600 {
            for x in 0..210 {
                img.put_pixel(x, y, Rgba([150, 150, 150, 255]));
            }
        }
        for y in 370..560 {
            for x in 370..560 {
                img.put_pixel(x, y, Rgba([40, 40, 44, 255]));
            }
        }
        img
    }

    /// 白背景の中央に商品、下端いっぱいに帯を敷いたシーン（800px）。
    ///
    /// 帯は外周に掛かるので外周 ΔE を跳ね上げるが、**主体の検出は成功している。**
    /// 「外周が荒れている」ことと「答えが主体を取りこぼしている」ことを
    /// 取り違えていないかを、この構図が測る。`band` は帯の明度で、
    /// 小さいほど背景から遠い（205 で ΔE 約 18）。
    fn band_scene(band: u8) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(800, 800, Rgba([250, 250, 248, 255]));
        for y in 770..800 {
            for x in 0..800 {
                img.put_pixel(x, y, Rgba([band, band, band - 2, 255]));
            }
        }
        for y in 250..550 {
            for x in 250..550 {
                img.put_pixel(x, y, Rgba([40, 40, 44, 255]));
            }
        }
        img
    }

    #[test]
    fn a_rectangular_product_on_white_is_boxed_with_high_confidence() {
        // 200x200 の中央に 80x80。面積比は 0.16 で下限 0.05 を上回る
        let img = scene(
            (200, 200),
            [252, 252, 250],
            [40, 40, 44],
            (60, 60, 139, 139),
        );
        let s = detect(&img).expect("中央の商品を見つけられていない");

        assert_eq!(s.confidence, Confidence::High, "{s:?}");
        // 1% の余白を足すので、正解 (0.30, 0.30)-(0.70, 0.70) の外側へ
        // わずかに広がる。狭すぎる側へ外していないことを確かめる
        assert!(
            s.normalized_bbox[0] <= 0.30 && s.normalized_bbox[1] <= 0.30,
            "{s:?}"
        );
        assert!(
            s.normalized_bbox[2] >= 0.70 && s.normalized_bbox[3] >= 0.70,
            "{s:?}"
        );
        assert!(
            s.normalized_bbox[0] > 0.25 && s.normalized_bbox[2] < 0.75,
            "広すぎる: {s:?}"
        );
        assert!(
            (s.area_ratio - 0.16).abs() < 0.02,
            "面積比がずれている: {s:?}"
        );
        assert!(s.capture_ratio > 0.95, "一つの塊のはず: {s:?}");
        assert!(!s.touches_edge, "端に接していない: {s:?}");
        assert!(s.delta_e > 50.0, "白と黒の色差が出ていない: {s:?}");
    }

    /// 背景しか写っていなければ「主体は無い」と答える。
    ///
    /// ここで最大の塊を無理に返すと、エージェントは存在しない商品の座標を
    /// 受け取ることになる。
    /// 白地に同じ大きさの商品を左右に 2 つ。800px で縮小の経路を踏む
    fn two_products() -> RgbaImage {
        let mut img = scene(
            (800, 800),
            [250, 250, 248],
            [40, 40, 44],
            (64, 280, 303, 519),
        );
        for y in 280..=519 {
            for x in 496..=735 {
                img.put_pixel(x, y, Rgba([40, 40, 44, 255]));
            }
        }
        img
    }

    #[test]
    fn two_products_are_both_listed_as_candidates() {
        let s = detect(&two_products()).unwrap();
        // 主体を 1 つに絞る問いでは Low のまま（判定は動かさない）
        assert_eq!(s.confidence, Confidence::Low);
        assert_eq!(s.low_reason(), Some(LowReason::NotOneBlob));
        assert_eq!(s.candidates.len(), 2, "{:?}", s.candidates);
        // 先頭は主体そのもの
        assert_eq!(s.candidates[0].bbox, s.bbox);
        assert_eq!(s.candidates[0].normalized_bbox, s.normalized_bbox);
        // 左と右を 1 つずつ指す
        let mut xs: Vec<f64> = s.candidates.iter().map(|c| c.normalized_bbox[0]).collect();
        xs.sort_by(f64::total_cmp);
        assert!(xs[0] < 0.1 && xs[1] > 0.6, "{xs:?}");
        for c in &s.candidates {
            assert!(c.area_ratio > 0.08 && c.area_ratio < 0.1, "{c:?}");
            assert!(!c.touches_edge);
        }
        assert_eq!(s.multiple_subjects().map(|v| v.len()), Some(2));
    }

    #[test]
    fn a_single_product_has_one_candidate_and_is_not_multiple() {
        let img = scene(
            (800, 800),
            [250, 250, 248],
            [40, 40, 44],
            (248, 248, 551, 551),
        );
        let s = detect(&img).unwrap();
        assert_eq!(s.confidence, Confidence::High);
        assert_eq!(s.candidates.len(), 1);
        assert_eq!(s.candidates[0].bbox, s.bbox);
        assert!(s.multiple_subjects().is_none());
    }

    /// 小道具（画像の 1.5%）は候補には載るが、商品の数には入らない
    #[test]
    fn a_small_prop_is_a_candidate_but_not_a_second_product() {
        let mut img = scene(
            (800, 800),
            [250, 250, 248],
            [40, 40, 44],
            (248, 248, 551, 551),
        );
        for y in 160..360 {
            for x in 0..48 {
                img.put_pixel(x, y, Rgba([120, 116, 110, 255]));
            }
        }
        let s = detect(&img).unwrap();
        assert_eq!(s.confidence, Confidence::High);
        assert_eq!(s.candidates.len(), 2, "{:?}", s.candidates);
        assert!(s.candidates[1].touches_edge);
        assert!(s.candidates[1].area_ratio < MIN_AREA_RATIO);
        assert!(s.multiple_subjects().is_none());
    }

    /// 散った雑音は 1 つも候補にならない
    #[test]
    fn scattered_noise_yields_no_candidates() {
        let mut img = RgbaImage::from_pixel(800, 800, Rgba([250, 250, 248, 255]));
        for gy in 0..40 {
            for gx in 0..40 {
                let (x0, y0) = (gx * 20 + 4, gy * 20 + 4);
                for y in y0..y0 + 8 {
                    for x in x0..x0 + 8 {
                        img.put_pixel(x, y, Rgba([40, 40, 44, 255]));
                    }
                }
            }
        }
        let s = detect(&img).unwrap();
        assert!(s.candidates.is_empty(), "{:?}", s.candidates);
        assert!(s.multiple_subjects().is_none());
    }

    /// 候補は上限で切る。面積の大きい順に並ぶ
    #[test]
    fn candidates_are_capped_and_sorted_by_area() {
        let mut img = RgbaImage::from_pixel(800, 800, Rgba([250, 250, 248, 255]));
        // 3x4 = 12 個の四角。大きさを少しずつ変える
        let mut k = 0u32;
        for gy in 0..3u32 {
            for gx in 0..4u32 {
                let side = 90 + k * 4;
                let (x0, y0) = (gx * 200 + 20, gy * 260 + 20);
                for y in y0..y0 + side {
                    for x in x0..x0 + side {
                        img.put_pixel(x, y, Rgba([40, 40, 44, 255]));
                    }
                }
                k += 1;
            }
        }
        let s = detect(&img).unwrap();
        assert_eq!(s.candidates.len(), MAX_CANDIDATES);
        assert!(
            s.candidates
                .windows(2)
                .all(|p| p[0].area_ratio >= p[1].area_ratio)
        );
        assert_eq!(s.candidates[0].bbox, s.bbox);
    }

    #[test]
    fn a_background_only_image_has_no_subject() {
        let img = RgbaImage::from_pixel(200, 200, Rgba([250, 250, 248, 255]));
        assert!(detect(&img).is_none());
    }

    /// 散った雑音は主体ではない。
    ///
    /// **面積だけで判定すると、粗い背景がいくらでも大きな塊を作る。**
    /// 捕捉率がこれを弾く。
    #[test]
    fn scattered_noise_is_reported_with_low_confidence() {
        let mut img = RgbaImage::from_pixel(200, 200, Rgba([250, 250, 248, 255]));
        // 画面全体に 4px 角の点を散らす。どれも繋がらない
        for gy in 0..24 {
            for gx in 0..24 {
                let (bx, by) = (10 + gx * 8, 10 + gy * 8);
                for y in by..by + 4 {
                    for x in bx..bx + 4 {
                        img.put_pixel(x, y, Rgba([30, 30, 30, 255]));
                    }
                }
            }
        }
        let s = detect(&img).expect("far 画素はあるので数値は返る");
        assert_eq!(s.confidence, Confidence::Low, "{s:?}");
        assert!(s.capture_ratio < MIN_CAPTURE_RATIO, "{s:?}");
    }

    /// 端で見切れている商品は `touches_edge` で分かる。
    #[test]
    fn a_product_running_off_the_frame_touches_the_edge() {
        // 下端まで届く商品。外周サンプルの 1 割を超えると p90 が商品そのものを
        // 指してしまうので、幅は 40px（外周サンプルの約 5%）に抑える
        let img = scene(
            (200, 200),
            [252, 252, 250],
            [40, 40, 44],
            (80, 120, 119, 199),
        );
        let s = detect(&img).expect("商品を見つけられていない");
        assert!(s.touches_edge, "{s:?}");
        assert!(s.normalized_bbox[3] >= 0.99, "下端まで伸びるはず: {s:?}");
    }

    /// 余白は狭すぎる側へは倒さない。bbox の外は色によらず背景と確定されるため、
    /// 1px でも足りなければ商品が削れる。
    #[test]
    fn the_box_is_widened_rather_than_tightened() {
        let raw = [0.30, 0.40, 0.60, 0.70];
        let out = expand(raw, BBOX_MARGIN);
        assert!(out[0] < raw[0] && out[1] < raw[1]);
        assert!(out[2] > raw[2] && out[3] > raw[3]);
    }

    #[test]
    fn the_expanded_box_never_leaves_the_image() {
        let out = expand([0.0, 0.0, 1.0, 1.0], BBOX_MARGIN);
        assert_eq!(out, [0.0, 0.0, 1.0, 1.0]);

        let px = to_pixels(out, 4284, 5712);
        assert_eq!(px, [0, 0, 4283, 5711]);
    }

    /// 行の左右端から `level_rotation` を組み立てる小道具。
    ///
    /// `far` を作って BFS を通すのではなく、**`level_rotation` が受け取る形を
    /// 直接作る**。測りたいのは角度の算術であって連結成分の走査ではない。
    fn rows_of(shape: impl Fn(f64, f64) -> bool, w: u32, h: u32) -> Vec<Option<(u32, u32)>> {
        (0..h)
            .map(|y| {
                let mut span: Option<(u32, u32)> = None;
                for x in 0..w {
                    if shape(f64::from(x) + 0.5, f64::from(y) + 0.5) {
                        span = Some(match span {
                            None => (x, x),
                            Some((lo, hi)) => (lo.min(x), hi.max(x)),
                        });
                    }
                }
                span
            })
            .collect()
    }

    /// 角度だけを見る小道具。**`level_tilt` は角度と充填率の対を返す**が、
    /// 下のいくつかの test が言いたいのは角度の算術だけである。
    fn level_rotation(rows: &[Option<(u32, u32)>]) -> Option<f64> {
        level_tilt(rows).map(|t| t.rotation)
    }

    /// 傾けた矩形を、傾けたぶんだけ戻す角度が返ること。
    ///
    /// **符号まで確かめる。** `--rotate` にそのまま渡せると謳う以上、
    /// 大きさだけ合っていても意味が無い。
    #[test]
    fn a_tilted_rectangle_reports_the_angle_that_levels_it() {
        for tilt in [-12.0f64, -5.0, -1.0, 0.0, 1.0, 5.0, 12.0] {
            // 画面上で時計回りに `tilt` 度傾いた 400x160 の矩形（y 下向き）
            let (sin, cos) = tilt.to_radians().sin_cos();
            let rows = rows_of(
                |x, y| {
                    let (dx, dy) = (x - 300.0, y - 300.0);
                    let u = dx * cos + dy * sin;
                    let v = -dx * sin + dy * cos;
                    u.abs() <= 200.0 && v.abs() <= 80.0
                },
                600,
                600,
            );
            let got = level_rotation(&rows).expect("細長い矩形なら測れる");
            assert!(
                (got + tilt).abs() < 0.6,
                "傾き {tilt} 度を戻す角として {got} を返した（期待は {}）",
                -tilt
            );
        }
    }

    /// **軸に揃った矩形は「測れない」ではなく 0 である。**
    ///
    /// 凸包がちょうど 4 点になると、4 本の辺がすべて同じ外接矩形を返す。
    /// 辺の向きだけで曖昧さを測ると、そこが円と区別できずに `None` へ
    /// 落ちる——正面から撮った箱・本・パッケージという、EC でいちばん
    /// ありふれた主体がそれである。
    #[test]
    fn an_axis_aligned_rectangle_reports_zero_rather_than_nothing() {
        for (w, h) in [(200.0f64, 75.0f64), (150.0, 150.0), (75.0, 200.0)] {
            let rows = rows_of(
                |x, y| (x - 300.0).abs() <= w && (y - 300.0).abs() <= h,
                600,
                600,
            );
            assert_eq!(
                level_rotation(&rows),
                Some(0.0),
                "{w}x{h} の軸並行な矩形が測り切れていない"
            );
        }
    }

    /// 充填率は「その最小外接矩形が形を describe しているか」を言う。
    ///
    /// **角度が出ていることと、その角度が信用できることは別である。** 取っ手の
    /// 生えた円は `TILT_AMBIGUOUS` を抜けて角度を答えてしまう——しかも答えは
    /// 真値（0 度）と無関係な値になる。充填率はそこを分ける。矩形は 1.0 で、
    /// 取っ手つきは 0.85 を大きく下回る
    #[test]
    fn the_fill_ratio_says_whether_the_rectangle_describes_the_shape() {
        let boxy = rows_of(
            |x, y| (x - 300.0).abs() <= 200.0 && (y - 300.0).abs() <= 80.0,
            600,
            600,
        );
        let square = level_tilt(&boxy).expect("矩形なら測れる");
        assert!(
            square.fill > 0.99,
            "軸並行の矩形の充填率が {}（1.0 のはず）",
            square.fill
        );

        // 円（半径 150）＋右へ伸びる細い帯。フライパンの断面
        let pan = rows_of(
            |x, y| {
                let (dx, dy) = (x - 300.0, y - 300.0);
                dx.hypot(dy) <= 150.0 || ((145.0..=360.0).contains(&dx) && dy.abs() <= 18.0)
            },
            600,
            600,
        );
        let handled = level_tilt(&pan).expect("取っ手が付くと面積に振れ幅が出て測れてしまう");
        assert!(
            handled.fill < TILT_SHAPE_MIN_FILL,
            "取っ手つきの円の充填率が {}（門 {TILT_SHAPE_MIN_FILL} 未満のはず）",
            handled.fill
        );
        // **角度そのものは返す。** 止めるのは `--rotate auto` の側であって、
        // `info` が配る値ではない
        assert!(
            handled.rotation.abs() > 1.0,
            "真値 0 度の形に {} を返した——この値が信用できないことこそ充填率が言う",
            handled.rotation
        );
    }

    /// 丸いものには答えない。**0 度と答えてはならない。**
    #[test]
    fn a_disc_has_no_level_rotation() {
        let rows = rows_of(|x, y| (x - 300.0).hypot(y - 300.0) <= 200.0, 600, 600);
        assert_eq!(level_rotation(&rows), None);
    }

    /// 90 度ごとに同じ矩形になるので、答えは (-45, 45] へ畳まれる。
    #[test]
    fn the_angle_is_folded_into_a_quarter_turn() {
        for tilt in [80.0f64, 91.0, 179.0, -95.0] {
            let (sin, cos) = tilt.to_radians().sin_cos();
            let rows = rows_of(
                |x, y| {
                    let (dx, dy) = (x - 300.0, y - 300.0);
                    let u = dx * cos + dy * sin;
                    let v = -dx * sin + dy * cos;
                    u.abs() <= 200.0 && v.abs() <= 80.0
                },
                600,
                600,
            );
            let got = level_rotation(&rows).expect("細長い矩形なら測れる");
            assert!(
                got > -45.0 && got <= 45.0,
                "畳めていない: {tilt} 度 → {got}"
            );
            // 畳んだ後も「回せば軸に揃う」ことは変わらない
            let residual = (got + tilt).rem_euclid(90.0);
            assert!(
                residual < 0.6 || residual > 89.4,
                "{tilt} 度の主体に {got} を当てても揃わない"
            );
        }
    }

    /// 潰れた成分では包が作れない。panic せずに `None` を返す。
    #[test]
    fn a_degenerate_component_has_no_level_rotation() {
        // 1 行だけの成分。包が 2 点に潰れる
        let single = rows_of(|_, y| (300.0..301.0).contains(&y), 600, 600);
        assert_eq!(level_rotation(&single), None);
        // 1 列だけの成分。行ごとに 1 点しか出ないので同じく潰れる
        let column = rows_of(|x, _| (300.0..301.0).contains(&x), 600, 600);
        assert_eq!(level_rotation(&column), None);
        // 画素が 1 つも無い
        let empty: Vec<Option<(u32, u32)>> = vec![None; 10];
        assert_eq!(level_rotation(&empty), None);
    }

    /// 座標変換は、呼び出し側の性質に頼らず単体で安全であること。
    ///
    /// `clamp` は下限が上限を超えると panic する。左上が画像の右下端に
    /// 達した矩形（`[1.0, 1.0, 1.0, 1.0]`）はいま到達しないが、**到達しない
    /// ことに寄りかかった算術は、上流が 1 行変わった日に panic で返ってくる。**
    #[test]
    fn a_degenerate_box_does_not_panic() {
        assert_eq!(to_pixels([1.0, 1.0, 1.0, 1.0], 100, 50), [99, 49, 99, 49]);
        // 1x1 の画像でも成り立つ
        assert_eq!(to_pixels([1.0, 1.0, 1.0, 1.0], 1, 1), [0, 0, 0, 0]);
    }

    /// 外周の帯に別の物が写り込むと、閾値がその物の色差を指して主体を追い出す。
    ///
    /// **そのとき何も残らないとは限らない。** 縮小が走るサイズでは Lanczos3 の
    /// リンギングが輪郭に 1px の帯を残し、それが `far` のほぼ全部になるので
    /// `capture_ratio` が 1.0 近くへ張り付く。誤検出を弾くはずの捕捉率が、
    /// この構図では誤検出を後押しする向きに反転する。
    ///
    /// このシーンで返る矩形は**左 35% を占める灰色の物体を完全に外し、小さい
    /// 暗い四角だけを囲む**。従えば大きいほうが丸ごと消える。
    /// **誤った助言は助言が無いより悪い。**
    ///
    /// 面積も捕捉率もこれを弾けない（どちらも汚染された閾値の上で測った値で、
    /// むしろ良く見える）。弾くのは `leftover_ratio` である——**返した矩形の外に、
    /// 画面の 35% を占める塊が残っている。**
    #[test]
    fn a_frame_filling_object_is_caught_by_what_it_leaves_outside() {
        let img = poisoned_scene();
        let s = detect(&img).expect("数値そのものは返してよい");

        // 前提：面積と捕捉率の 2 条件はどちらもこの構図を通してしまう
        assert!(
            s.capture_ratio > MIN_CAPTURE_RATIO,
            "前提が崩れている: {s:?}"
        );
        assert!(s.area_ratio > MIN_AREA_RATIO, "前提が崩れている: {s:?}");
        // 返る矩形は左の灰色の物体（x < 210 = 0.35）を完全に外している
        assert!(s.normalized_bbox[0] > 0.35, "前提が崩れている: {s:?}");

        assert!(
            s.leftover_ratio >= MAX_LEFTOVER_RATIO,
            "矩形の外に残った塊を見落としている: {s:?}"
        );
        assert_eq!(
            s.confidence,
            Confidence::Low,
            "主体を取りこぼした矩形を信用している: {s:?}"
        );
    }

    /// 検証のしきい値は**主体検出のしきい値より低くなければならない**。
    ///
    /// 汚染された `p90` をそのまま検証にも使うと、外に残った物体は「閾値を
    /// 超えない＝背景」と数えられ、`leftover_ratio` が 0 に落ちる。**汚染を
    /// 検出するのに汚染された物差しを使うことになる。** 上の poison シーンで
    /// 二つの物差しがどれだけ離れているかを直接押さえる。
    #[test]
    fn the_verification_threshold_is_lower_than_the_detection_one() {
        let img = poisoned_scene();
        let bg = estimate_background(&img, DEFAULT_BORDER);
        let detect_thr = bg.delta_e.p90.max(UNIFORM_DELTA_E);
        let verify_thr = bg.delta_e.p50.max(UNIFORM_DELTA_E);
        assert!(
            verify_thr < detect_thr,
            "検証が主体自身に汚染されている: p50={} p90={}",
            bg.delta_e.p50,
            bg.delta_e.p90
        );
        // 灰色の物体(150,150,150) は低いほうだけを超える
        let gray = delta_e_rgb([150, 150, 150], bg.rgb);
        assert!(gray > verify_thr && gray <= detect_thr, "ΔE {gray}");
    }

    /// 対照：外周に触れる帯があっても、主体を捉えられていれば High のまま。
    ///
    /// **この対照が無いと「疑わしきは Low」で規則が肥大し、機能そのものが
    /// 死ぬ。** 完全な無地背景では境界から遠すぎて何も確かめられないので、
    /// 下端に帯を敷いて `leftover_ratio` が数 % 出る構図で押さえる
    /// （帯は外周に掛かるので `far` にも残り、外周 ΔE も跳ねる）。
    #[test]
    fn a_band_touching_the_edge_still_earns_high_confidence() {
        for band in [205u8, 220] {
            let img = band_scene(band);
            let s = detect(&img).expect("中央の商品を見つけられていない");
            assert_eq!(s.confidence, Confidence::High, "band={band}: {s:?}");
            // 帯は残るが小さい。0.15 まで 3 倍以上の余裕がある
            assert!(
                s.leftover_ratio < 0.05,
                "band={band}: 帯が大きすぎる: {s:?}"
            );
            // 中央 250..549 / 800 = 0.3125..0.6875 を囲んでいる
            assert!(
                s.normalized_bbox[0] < 0.32 && s.normalized_bbox[2] > 0.68,
                "{s:?}"
            );
        }
    }

    /// 完全に無地の背景では、矩形の外に何も残らない。
    #[test]
    fn a_clean_studio_background_leaves_nothing_outside() {
        let img = scene(
            (600, 600),
            [250, 250, 248],
            [40, 40, 44],
            (180, 180, 419, 419),
        );
        let s = detect(&img).expect("中央の商品を見つけられていない");
        assert_eq!(s.confidence, Confidence::High, "{s:?}");
        assert!(s.leftover_ratio < 0.01, "{s:?}");
    }

    /// Low の理由は 3 つあり、呼び出し側は文面を分けられなければならない。
    ///
    /// **汚染由来の Low で「主体を特定できませんでした（面積 14.1%,
    /// 捕捉率 98.1%）」と言うと、自分の数値と矛盾する。**
    #[test]
    fn the_reason_for_low_confidence_is_reported() {
        let high = detect(&band_scene(205)).expect("商品を見つけられていない");
        assert_eq!(high.low_reason(), None, "{high:?}");

        let poisoned = detect(&poisoned_scene()).expect("数値は返る");
        assert_eq!(poisoned.low_reason(), Some(LowReason::LeftoverOutside));

        let mut small = high.clone();
        small.area_ratio = 0.004;
        small.confidence = Confidence::Low;
        assert_eq!(small.low_reason(), Some(LowReason::AreaTooSmall));

        let mut scattered = high.clone();
        scattered.capture_ratio = 0.5;
        scattered.confidence = Confidence::Low;
        assert_eq!(scattered.low_reason(), Some(LowReason::NotOneBlob));
    }

    /// 大きい画像でも縮小して測るので、成分の位置は原寸の座標で返る。
    #[test]
    fn a_large_image_is_measured_on_a_downscaled_copy() {
        let img = scene(
            (1200, 900),
            [250, 250, 248],
            [30, 30, 30],
            (300, 225, 899, 674),
        );
        let s = detect(&img).expect("商品を見つけられていない");
        assert_eq!(s.confidence, Confidence::High, "{s:?}");
        assert!(
            s.bbox[2] > 890 && s.bbox[2] < 930,
            "原寸へ戻せていない: {s:?}"
        );
        assert!(s.bbox[0] < 300, "余白を足した左端: {s:?}");
    }
}
