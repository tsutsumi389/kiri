//! stdout に出力する JSON の構造。
//!
//! 「実際に何が起きたか」を返すことを原則とする。AI エージェントが結果を検証し、
//! 次の手（座標やしきい値の調整）を打てるだけの情報を含める。

use serde::Serialize;
use serde_json::Value;

use crate::cli::RotateArg;
use crate::cutout::Confidence;
use crate::error::{Error, ErrorCode};
use crate::image_io::IccSignal;
use crate::warning::{Warning, WarningCode};

/// 結果 JSON の契約の版。
///
/// **キーが増えただけでは上げない。** 既存のキーの意味や型が変わったとき、
/// つまり今までの読み方が誤読になるときだけ上げる。エージェントは自分が知って
/// いる版と違えば、README を引き直すか、値の解釈を保留できる。
///
/// 版を名乗らないと、契約が動いたときに古い読み手が黙って誤読する。
/// **黙って間違えるのが最も高くつく**ので、成功にも失敗にも必ず添える。
///
/// # 2 である理由
///
/// **`outputs[]` は 1 要素とは限らない**（派生ごとに 1 要素）。型は
/// `Vec<OutputReport>` なので、`outputs[0]` だけを読むコードはコンパイルも実行も
/// 通る——通ったうえで 2 本目以降を黙って捨てる。キーが増えただけなら上げないのは、
/// 古い読み手が知らないキーを無視しても誤読にならないからである。ここは無視した
/// 結果が「成果物が 1 つしか無い」という誤った事実になるので、版で断る。
///
/// 版 2 には、単独では上げる理由にならない次の 2 つも含まれる（版を上げる回は
/// 1 回にまとめる）。
/// - `outputs[].role`（キーの追加）
/// - 派生に紐づく警告の `data.output`。`DRY_RUN_OUTPUT_EXISTS` もパスを
///   `data.path` ではなくこの `output` で言う（同じ意味のキーを 2 つ並べない）
pub const SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Serialize)]
pub struct ErrorReport {
    /// 契約の版。`SCHEMA_VERSION` を参照
    pub schema_version: u32,
    pub error: ErrorBody,
}

#[derive(Debug, Clone, Serialize)]
pub struct ErrorBody {
    pub code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl From<&Error> for ErrorBody {
    fn from(e: &Error) -> Self {
        ErrorBody {
            code: e.code,
            message: e.message.clone(),
            hint: e.hint.clone(),
        }
    }
}

impl From<&Error> for ErrorReport {
    fn from(e: &Error) -> Self {
        ErrorReport {
            schema_version: SCHEMA_VERSION,
            error: ErrorBody::from(e),
        }
    }
}

/// 外周サンプルの推定背景色からの色差の分布。
///
/// `uniformity` が低かったときに、その原因が「全体に薄いムラ」なのか
/// 「一部だけ大きく外れている」のかを区別するために使う。
#[derive(Debug, Serialize)]
pub struct PerimeterDeltaE {
    pub p50: f64,
    pub p90: f64,
    pub max: f64,
}

/// 外周の帯で測った勾配強度（1px あたりの輝度変化量）の分布。
///
/// `perimeter_delta_e` は「背景色からどれだけ離れているか」しか言わないので、
/// なだらかな照明ムラと、ざらついた織り目を区別できない。前者は tolerance で
/// 吸収できるが、後者は輪郭の堤防を誤発火させ、フィルが商品まで届かなくなる。
/// `p50` が `settings.edge_threshold` に達していれば、その背景は
/// 「堤防を張れない素材」である。`p90` だけが高い場合は背景ではなく、
/// **帯に写り込んだ物**（画面の端で見切れた柄物の商品など）を指している。
#[derive(Debug, Serialize)]
pub struct PerimeterTexture {
    pub p50: f64,
    pub p90: f64,
}

#[derive(Debug, Serialize)]
pub struct BackgroundReport {
    /// 外周の中央値 1 色。**照明場を使った場合もこの値は 1 色のまま**で、
    /// 場そのものは `field_range` が「どれだけ振れたか」として語る
    pub rgb: [u8; 3],
    /// 外周サンプルのうち、推定背景色から ΔE<=5 に収まる割合。
    /// 1.0 に近いほど単色背景で、切り抜きの成功率が高い。
    pub uniformity: f64,
    pub perimeter_delta_e: PerimeterDeltaE,
    pub texture: PerimeterTexture,
    /// 実際に効いた背景のモデル（"flat" / "field"）。
    ///
    /// `info` は「この画像なら `cutout` がどちらを使うか」を先に答える。
    /// `--background-model` を明示していなければ、`uniformity` が
    /// 下限を切ったときに `"field"` になる
    pub model: &'static str,
    /// 照明場が大域の 1 色からどれだけ離れているかの [最小, 最大] ΔE。
    /// **場が何を吸ったか**を 1 行で言う。`"flat"` なら [0, 0]
    pub field_range: [f64; 2],
    /// 外周サンプルの、**場に対する** ΔE 分布。
    ///
    /// `perimeter_delta_e` は 1 色に対する分布で意味を変えない。両者の差が
    /// そのまま「場が吸った量」である。`residual.p50` が小さいのに
    /// `perimeter_delta_e.p50` が大きい画像は、単色でないのではなく
    /// **単色に照明が乗っている**ので、照明場モデルで救える
    pub residual: PerimeterDeltaE,
}

/// 主体（商品）と思われる塊の位置。
///
/// **`background` と同じく `info` と `cutout` の両方が同じ形で返す。**
/// 片方にしか無いと、エージェントは「この画像では測れなかった」のか
/// 「このコマンドは報告しない」のかを区別できない。
///
/// 検出できなければ `null`。キー自体は常に出す（`separability` / `halo_ratio`
/// と同じ規約）。
///
/// **kiri はこの矩形を自分では適用しない。** bbox は構図の意思決定であり、
/// 複数商品や意図的な見切れでは人／AI が決めるべきものである。
///
/// **`--bbox` を指定して `cutout` を回したときも、ここは画像全体から測り直した
/// 矩形であって「適用した bbox」ではない。** 指定した矩形をそのまま返している
/// と読むと、指定が効いているかの確認に使えてしまう。効いたかどうかは
/// `mask.bbox` と `settings` を見ること。
#[derive(Debug, Serialize)]
pub struct SubjectReport {
    /// 原寸座標での外接矩形 [x1, y1, x2, y2]
    pub bbox: [u32; 4],
    /// `--bbox <これ> --normalized` にそのまま渡せる正規化座標
    pub normalized_bbox: [f64; 4],
    /// 最大連結成分が画像に占める割合
    pub area_ratio: f64,
    /// 閾値を超えた画素のうち最大連結成分が占める割合。
    /// まとまった塊なら高く、散った雑音なら低い
    pub capture_ratio: f64,
    /// 主体候補の代表色と背景色の色差(ΔE)。
    /// **信頼度の判定には使っていない**（誤検出でも大きく出るため）
    pub delta_e: f64,
    /// **この矩形の外**に残った「背景とは言えない画素」の、最大の塊が
    /// 画像に占める割合。大きければ、この矩形は主体を取りこぼしている。
    /// 0.15 以上で `confidence` は `"low"` になる
    pub leftover_ratio: f64,
    pub touches_edge: bool,
    /// 主体の最小外接矩形が軸に揃う回転角(度)。**`cutout --rotate` や
    /// `kiri rotate` にそのまま渡せる**（時計回りが正、範囲は (-45, 45]）。
    ///
    /// `normalized_bbox` と同じく「次の一手をそのまま書ける形」で返す。傾き
    /// そのもの（符号を反転して渡す値）にしないのは、符号を取り違える余地を
    /// 残さないためである。
    ///
    /// **自動では適用しない。** 傾きを直すかどうかは構図の判断で、`bbox` と
    /// 同じ扱いである。`confidence` が `"high"` のときだけ根拠にしてよいのも
    /// 同じ。
    ///
    /// どの角度でも外接矩形の面積が変わらない形（円、辺の多い多角形）では
    /// `null`。**0 ではない**——0 と報告すると「傾いていないと測り切った」に
    /// 読めるが、実際には測れていない。軸に揃った矩形は測り切れているので
    /// `0.0` を返す。
    ///
    /// **分解能は 0.1〜0.5 度。** 主体は縮小版で測るので、輪郭の量子化が
    /// そのまま角度の誤差になる。小数第 4 位まで出るが、**0.5 度を下回る差を
    /// 有意と読んではならない**（「0 になるまで回し直す」ループを組まないこと）。
    pub level_rotation: Option<f64>,
    /// 主体の凸包の面積 / 最小面積外接矩形の面積。**`level_rotation` を
    /// どれだけ信用してよいかを言う値である。**
    ///
    /// 1.0 に近いほど、最小外接矩形がその形を実際に describe している。長方形は
    /// 1.0、角丸で 0.98、取っ手つきの商品で 0.88 あたり、**円は π/4≈0.785 が
    /// 上限**である。
    ///
    /// **`cutout --rotate auto` はこれが 0.85 未満なら回さない**
    /// （`ROTATE_AUTO_SKIPPED` の `data.reason` が `not_rectangular`）。円に
    /// 取っ手が 1 本生えた形では最小外接矩形の位置が輪郭の量子化で決まり、
    /// 水平に置いたフライパン（真値 0 度）に `-21.7` 度が `"high"` で返る。
    /// **`level_rotation` を自分で読んで回す経路でも、同じ値で同じ判断を
    /// すること。**
    ///
    /// `level_rotation` が `null` なら、ここも `null`。同じ凸包から同時に出る
    /// 値なので、片方だけが埋まることは無い。
    pub level_fill_ratio: Option<f64>,
    /// 主体の統計を測った外周の帯の幅(px)。
    ///
    /// 既定では `settings.border` と同じ値になる。`--border` が短辺の 3% を
    /// 超えたときだけ、ここが頭打ちになって食い違う。**`--border` は背景色の
    /// 推定範囲を決める値であって、主体の較正のための値ではない**——帯を
    /// 半分の画像まで広げると、外周 ΔE の分布（主体を拾うしきい値そのもの）が
    /// 商品自身に汚染され、救えない画像が `"high"` と名乗り始める。
    pub border: u32,
    /// "high" のときだけ、この矩形を根拠にした助言を出してよい
    pub confidence: Confidence,
    /// この矩形が何から出たか（"colour" / "segment"）。
    ///
    /// `--segment` を渡さなければ `"colour"`（背景色から遠い画素の最大の塊）で、
    /// 渡してモデルが走ったときだけ `"segment"` になる。`area_ratio` や
    /// `confidence` の判定は**どちらでも同じもの**を通るので、2 つの
    /// `high` は同じ意味を持つ
    pub source: &'static str,
    /// 主体の候補。背景色から遠い画素の塊のうち画像の 1% 以上のものを、
    /// 面積の大きい順に最大 8 個。**先頭は主体そのもの**（`bbox` と同じ矩形）。
    ///
    /// 写真に商品が 2 つ以上あるとき、どれを残すかを選ぶための一覧である。
    /// 選んだ候補の `normalized_bbox` を `--bbox <値> --normalized` へ渡せば、
    /// その 1 つだけを切り抜ける。主体の塊が 1% に届かなければ空（キーは常に出す）
    pub candidates: Vec<SubjectCandidateReport>,
}

/// 主体の候補 1 つ（`subject.candidates[]`）。
///
/// **判定（`confidence`）は持たない。** 候補は「ここに何かがある」を言うだけで、
/// どれが商品か、どれを残すかは利用者が決める。
#[derive(Debug, Serialize)]
pub struct SubjectCandidateReport {
    /// 原寸座標での外接矩形 [x1, y1, x2, y2]
    pub bbox: [u32; 4],
    /// `--bbox <これ> --normalized` にそのまま渡せる正規化座標
    pub normalized_bbox: [f64; 4],
    /// この塊が画像に占める割合
    pub area_ratio: f64,
    /// この塊の平均色と背景色の色差(ΔE)
    pub delta_e: f64,
    /// この塊が画像の外周に接しているか
    pub touches_edge: bool,
}

/// モデルが走ったときだけ出る、推論そのものの報告。
///
/// **走らなかった実行ではキーごと現れない**（`constraints` と同じ規約）。
/// `null` を出すと「走ったが何も出なかった」と読めてしまう。走ったかどうかは
/// `settings.segment_ran` が真偽で言う。
#[derive(Debug, Serialize)]
pub struct SegmentReport {
    /// 実際に使ったモデルの名前（"isnet"）
    pub model: &'static str,
    /// モデルが受け取った正方形の一辺(px)。**モデルが決める値**で、
    /// 利用者は選べない（ISNet の ONNX は 1024 を graph に焼き込んでいる）
    pub input_size: u32,
    /// モデルの読み込みから確率マップまでの時間
    pub elapsed_ms: u128,
    /// 確定前景として置かれた画素の割合
    pub fg_ratio: f64,
    /// 確定背景として置かれた画素の割合
    pub bg_ratio: f64,
    /// どちらでもない帯の割合。**大きいほどモデルが迷っている**。
    /// 0.3 を超えると `SEGMENT_UNCERTAIN` が出る
    pub uncertain_ratio: f64,
    /// モデルの外形の内側で、色のフィルが食い込んだ窪みを埋め戻した面の割合。
    /// **0 なら埋め戻していない。** 埋め戻した面は確定前景として
    /// `constraints` にも数えられる。
    ///
    /// **`cutout` の報告にだけ出る。** `info` は切り抜かないので、埋め戻す
    /// 対象が無い
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filled_ratio: Option<f64>,
    /// 実際に読んだファイル
    pub model_path: String,
}

/// `kiri model list` が返す、既知のモデルの素性。
#[derive(Debug, Serialize)]
pub struct ModelReport {
    pub schema_version: u32,
    /// この build が推論できるか。false なら `--segment` は
    /// `SEGMENT_UNAVAILABLE` で断られる（一覧そのものは返る）
    pub segment_available: bool,
    pub models: Vec<ModelEntry>,
}

#[derive(Debug, Serialize)]
pub struct ModelEntry {
    /// `--segment <これ>` の綴り
    pub name: String,
    pub url: String,
    /// 配布元が名乗る MD5。**kiri は検証に使わない**（`md5` コマンドで
    /// 取得直後に確かめるために配る）
    pub md5: String,
    /// kiri が検証に使う SHA-256
    pub sha256: String,
    pub bytes: u64,
    pub license: String,
    /// モデルが受け取る正方形の一辺(px)
    pub input_size: u32,
    /// 探しに行く場所。`--model-path` を渡せばここは無視される
    pub path: Option<String>,
    pub present: bool,
    /// ダイジェストを突き合わせた結果。**置いていなければ `null`** で、
    /// 「検証していない」と「検証して駄目だった」を同じ形にしない
    pub verified: Option<bool>,
    /// 置いてある場合の実際のダイジェスト。合わなかったときに何が来たのかを示す
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_sha256: Option<String>,
    /// 想定と違う大きさだったときの実際のバイト数。
    ///
    /// **大きさが違う時点でダイジェストは計算しない。** 想定パスに巨大な
    /// 別ファイルが置かれていると、`kiri model list` がそれを際限なく舐める
    /// ことになる。違うと分かっているものを最後まで読む理由が無い
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_bytes: Option<u64>,
    /// そのまま貼れる取得の 1 行
    pub hint: String,
}

#[derive(Debug, Serialize)]
pub struct InfoReport {
    /// 契約の版。`SCHEMA_VERSION` を参照
    pub schema_version: u32,
    pub input: String,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub exif_orientation: u16,
    pub orientation_applied: bool,
    pub color_space: String,
    /// 埋め込み ICC 自身の名乗り。sRGB 相当と判定して素通ししたときも
    /// どのプロファイルが付いていたのかを残す（ICC が無ければ出さない）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_profile: Option<String>,
    /// 埋め込み ICC から sRGB へ実際に変換したか
    pub color_converted: bool,
    pub icc_profile: bool,
    pub has_alpha: bool,
    pub background: BackgroundReport,
    /// 主体候補。検出できなければ null（キーは常に出す）
    pub subject: Option<SubjectReport>,
    /// モデルが走ったときだけ出る。`--segment off`（既定）ではキーごと無い
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment: Option<SegmentReport>,
    /// 素材の出来。商品の領域は主体の矩形（信頼度 High のとき）か画像全体
    pub quality: QualityReport,
    pub warnings: Vec<Warning>,
}

/// 品質を結果 JSON と警告の `data` で同じ字面にする。
///
/// **同じ数が 2 通りに綴られてはいけない。** `serde` は `f32` を `33.3` と
/// 書くが、`serde_json::Value::from(33.3_f32)` は `f64` へ広げた
/// `33.29999923706055` になる。`outputs[].quality_used` と
/// `QUALITY_REDUCED` の `data.quality_used` は同じ値を指しているので、
/// エージェントが突き合わせたときに一致しなければならない。
///
/// 小数第 2 位で丸めるのは、`--quality` が刻む意味のある桁がそこまでだから
/// である（JPEG はそもそも整数へ丸まる。`OutputFormat::effective_quality`）。
pub fn quality_number(quality: f32) -> f64 {
    (quality as f64 * 100.0).round() / 100.0
}

/// 書き出した 1 本の素性。
///
/// **`outputs[]` は派生ごとに 1 要素である**（`SCHEMA_VERSION` 2）。`--derive` /
/// `--sizes` / `--formats` / `--naming` のどれも渡さない実行では 1 要素のままで、
/// そのときのパスは `--output` そのものになる。
#[derive(Debug, Clone, Serialize)]
pub struct OutputReport {
    pub path: String,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    /// 色空間をどう名乗ったか（embedded / nclx / none）。キーは常に出す——省くと
    /// 「古い版で走った」と「名乗っていない」が同じ形になる
    pub icc: IccSignal,
    /// 実際に使った品質（エンコーダが受け取った値。JPEG は整数へ丸めた後）。
    /// **キーは常に出す**（省くと「古い版で走った」と「品質を持たない形式
    /// だった」が同じ形になる）。PNG と WebP は無損失なので null。
    ///
    /// `f32` ではなく `quality_number` を通した `f64` を持つ。`f32` のまま
    /// `serde_json::Value` にすると `33.3` が `33.29999923706055` と綴られ、
    /// **同じ数が結果と警告の `data` で違う字面になる**
    pub quality_used: Option<f64>,
    /// エンコードした回数。`--max-bytes` が無ければ必ず 1
    pub attempts: u32,
    /// この派生の役目（`--derive` の `role`）。指定が無ければ null。
    ///
    /// **キーは常に出す**（`icc` / `quality_used` と同じ規約）。省くと
    /// 「古い版で走った」と「役目を付けなかった」が同じ形になる
    pub role: Option<String>,
    /// 入力のどの矩形がこの出力に写ったか（`[x1, y1, x2, y2]`、両端を含む）。
    /// 座標系は `applied_bbox` と同じ——EXIF の向きを適用した後、`--rotate` の
    /// 前の入力画素である。`content_rect` と組で読む
    ///
    /// **cutout だけが出す。** 警告の `data.regions` は入力の座標で場所を言うので、
    /// 出力の上に枠を描くには写像が要る。convert / resize / rotate は場所を
    /// 言う値を持たないので、写像を足す理由が無い（その JSON は 1 バイトも
    /// 動かない）。**`--rotate` で回した実行でも出さない**——0 度以外の回転は
    /// 矩形を矩形へ写さない（90 度刻みでも向きが入れ替わる）ので、2 つの
    /// 矩形の組では言えない。回したかどうかは `rotate` ブロックの有無が言う
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_rect: Option<[u32; 4]>,
    /// `source_rect` が写った出力の矩形（`[x1, y1, x2, y2]`、両端を含む、出力の画素）。
    ///
    /// 写像は軸ごとの一様な拡縮で、入力の画素 `x` は出力の
    /// `c.x1 + (x - s.x1) × (c.x2 - c.x1 + 1) / (s.x2 - s.x1 + 1)` に来る
    /// （`s` が `source_rect`、`c` がこれ。y も同じ）。端は外側へ丸めるので、
    /// 1px 未満の食い違いはありうる
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_rect: Option<[u32; 4]>,
}

/// `kiri compose` の結果。
///
/// **`ProcessReport` ではない。** あちらは「1 枚を読んで 1 枚を書く」形で
/// `input` と `source` を名乗るが、compose の入力は spec と N 個の素材である。
/// 無理に同じ型へ入れると `input` に何を入れるか（spec か、最初の素材か）が
/// 決まらず、どちらにしても嘘になる。`LintReport` が別の型である理由と同じ。
#[derive(Debug, Serialize)]
pub struct ComposeReport {
    /// 契約の版。`SCHEMA_VERSION` を参照
    pub schema_version: u32,
    /// 読んだ spec のパス
    pub spec: String,
    /// 当てた `--profile`。**渡さなければキーごと出さない**——`compliance` と
    /// 同じ扱いで、渡さない実行の結果を 1 バイトも動かさないためである
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<ComposeProfileRef>,
    pub canvas: ComposeCanvasReport,
    /// 実際に組むのに使った字体。文字のレイヤが無ければ null。
    ///
    /// **キーは常に出す。** 省くと「字体を使わなかった」と「古い版で走った」が
    /// 同じ形になる
    pub font: Option<crate::compose::font::ResolvedFont>,
    pub output: ComposeOutputReport,
    /// `--preview` が書いた縮小表示の絵。**渡さなければキーごと出さない**——
    /// `profile` と同じ扱いで、渡さない実行の結果を 1 バイトも動かさない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previews: Option<Vec<ComposePreviewReport>>,
    /// この実行が実際に書き出したか。`--dry-run` なら true で、
    /// `output.path` にファイルは無い（`ProcessReport::dry_run` と同じ約束）
    pub dry_run: bool,
    /// 層ごとの測り。**並びは spec の `layers` の並びそのもの**——重ねた順である
    pub layers: Vec<crate::compose::measure::LayerReport>,
    /// `--free-regions` が返す、文字を置ける空き矩形の候補（`compose::free`）。
    /// **渡さなければキーごと出さない**——`previews` と同じ扱いで、渡さない実行の
    /// 結果を 1 バイトも動かさない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_regions: Option<crate::compose::free::FreeRegionsReport>,
    /// `--fail-on` の合否。指定が無ければ null
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compliance: Option<crate::compose::gate::GateReport>,
    pub elapsed_ms: u128,
    pub warnings: Vec<Warning>,
}

/// compose が当てた規格の名乗り。
///
/// cutout の `ProfileRef` と違い**出典を添える。** 表示幅が note の公表値では
/// なく kiri の実測なので（`compose::profile` の doc）、どの規定に照らしたかを
/// 結果 1 つから辿れるようにしておく。寸法や表示幅そのものは載せない——
/// 表は `kiri schema` の `compose_profiles[]` が 1 度だけ配る。
#[derive(Debug, Serialize)]
pub struct ComposeProfileRef {
    pub name: &'static str,
    pub revision: &'static str,
    pub source: &'static str,
}

#[derive(Debug, Serialize)]
pub struct ComposeCanvasReport {
    pub width: u32,
    pub height: u32,
    /// spec が書いた下地。無指定なら null（透明のまま組んだ）
    pub background: Option<String>,
}

/// compose が書いた 1 枚。
///
/// **`OutputReport` を使わない。** あちらは `attempts` / `role` / `quality_used`
/// を持つが、どれも `--derive` と `--max-bytes` の概念である。compose には
/// どちらも無いので、載せれば必ず定数（1 / null）になる——**知らないことを
/// 知っているかのように出す**のが、この repo が最も避けている形である。
#[derive(Debug, Serialize)]
pub struct ComposeOutputReport {
    pub path: String,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

/// `--preview` が書いた 1 枚。**縮小の測りが見た絵そのもの**である
/// （`commands::compose` の doc）。
#[derive(Debug, Serialize)]
pub struct ComposePreviewReport {
    /// 表示の名前（`layers[].display[].name` と同じ綴り）
    pub display: &'static str,
    pub path: String,
    /// 表示の CSS px。拡大はしない
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Serialize)]
pub struct Dimensions {
    pub width: u32,
    pub height: u32,
}

/// 回転で実際に起きたこと。
///
/// 出力寸法だけでは「何度回ったか」も「補間し直したか」も分からない。
/// 90 度単位かどうかで画質の意味が変わる以上、両方を明示する。
#[derive(Debug, Serialize)]
pub struct RotateReport {
    /// 実際に適用した角度。`[0, 360)` へ正規化した時計回りの度数。
    /// 指定値をそのまま返さないのは、-90 と 270 が同じ操作だからである
    pub angle: f64,
    /// 画素を補間し直したか。90 度単位なら false で、色は 1 バイトも変わらない
    pub resampled: bool,
}

/// 色の正規化で実際に起きたこと。
///
/// **要求と結果の両方を返す。** `white_balance` / `exposure` は要求したモードで、
/// 実際に効いたかどうかは `status` と `gain` が言う——段ごとに落ちることがある
/// ので（色かぶりは直ったが露出は断った、など）、「auto を渡した」から
/// 「当たった」は導けない。落ちた理由は `warnings[]` の
/// `WHITE_BALANCE_SKIPPED` / `EXPOSURE_SKIPPED` が数つきで言う。
///
/// `status = "skipped"` でも `white_point` / `white_point_shift` は入る
/// （断った理由を数で言うため）。そのとき `gain` は (1,1,1) である。
#[derive(Debug, Serialize)]
pub struct ColorReport {
    /// 要求したモード（`auto` / `off`）
    pub white_balance: &'static str,
    pub exposure: &'static str,
    /// `applied`（画素が動いた） / `no_change`（すでに正しかった） /
    /// `skipped`（両段とも当てられなかった）
    pub status: &'static str,
    /// 白点をどこから測ったか。`field`（照明場の格子セルの中央値） /
    /// `flat`（外周の中央値 1 色）
    pub source: &'static str,
    /// 推定した白点（sRGB 8bit。`background.rgb` と同じ unit）
    pub white_point: [u8; 3],
    /// 白点と同輝度の無彩色との ΔE76。**当てる前**の値で、中性度の門が見た数そのもの
    pub white_point_shift: f64,
    /// 実際に掛けた合成ゲイン（線形、RGB の順）
    pub gain: [f64; 3],
    /// 露出で動かした段数（log2(k)）。当てなかったなら 0
    pub exposure_stops: f64,
    /// 正規化で**新たに**白へ飽和した（線形の 1.0 を超えた）画素の割合。
    ///
    /// 元から 255 だったチャンネルは数えない。8bit へ丸めた結果が 255 になった
    /// 画素とも厳密には一致しない（線形 0.9923 以上は丸めで 255 になる）
    /// ——守りたいのは「情報が失われた量」で、超えた分だけが戻らない
    pub clipped_ratio: f64,
}

/// セットの色合わせで、この項目に起きたこと。**`set.match_color` を書いた batch の
/// 項目にだけ出る。**
///
/// 数はすべて公開する桁に丸めてある（ΔE は小数第 2 位、ゲインと割合は第 4 位）。
#[derive(Debug, Serialize)]
pub struct MatchColorReport {
    /// この項目の役（`reference` / `item`）
    pub role: &'static str,
    /// 基準の項目の `input`
    pub reference: String,
    /// `reference`（基準そのもの） / `applied`（基準へ寄せた） / `no_change`（差が
    /// 小さく直すものが無い） / `skipped`（寄せなかった。理由は `reason`） /
    /// `measured`（`measure` なので測っただけ） / `not_measured`（商品の標本が足りない）
    pub status: &'static str,
    /// `skipped` の理由。`MATCH_COLOR_SKIPPED` の `data.reason` と同じ語。
    /// 見送っていなければ null
    pub reason: Option<&'static str>,
    /// 基準との色差（商品の平均色どうしの ΔE76）。当てる前。測れなければ null
    pub delta_e_before: Option<f64>,
    /// 同じ色差の、書き出す画素で測り直した値。当てていなければ `delta_e_before` と同じ
    pub delta_e_after: Option<f64>,
    /// 実際に掛けたゲイン（線形、RGB の順）。当てなかったなら (1,1,1)
    pub gain: [f64; 3],
    /// 実際に当てた階調の写像の指数（`v' = gain × v^gamma`、線形光）。
    /// 対角ゲインだけを当てたか、当てなかったなら 1
    pub gamma: f64,
    /// 実際に動かした露出（段）。当てなかったなら 0
    pub exposure_stops: f64,
    /// 基準へ寄せるのに要ると見積もった量。**当てたかどうかに関わらず出る**
    /// （基準と、測れなかった項目では null）
    pub estimate: Option<MatchColorEstimate>,
    /// 当てたことで新たに白へ飽和した商品の画素の割合
    pub clipped_ratio: f64,
    /// 商品の中まで不透明な画素のうち、元から白へ飛んでいた割合。測れなければ null
    pub source_clipped_ratio: Option<f64>,
    /// 商品の画素が、読み込んだ画像から出力までにどれだけ動いたか。
    /// 切り抜き（despill など）と色合わせの両方を含む
    pub shift: Option<ColorShiftReport>,
}

/// 基準へ寄せるのに要ると見積もった量と、当ててよいかの判断の材料。
#[derive(Debug, Serialize)]
pub struct MatchColorEstimate {
    /// 見積もったゲイン（線形、RGB の順）
    pub gain: [f64; 3],
    /// 見積もった写像の指数。対角ゲインなら 1（`tone.chosen` が true のときだけ 1 以外）
    pub gamma: f64,
    /// ゲインが商品の輝度を動かす量（段）
    pub exposure_stops: f64,
    /// 色かぶりの強さ（チャンネルのゲインの最大 / 最小）
    pub cast: f64,
    /// 明るさの順位の帯ごとの色差（ΔE76）の平均。当てる前
    pub residual_before: f64,
    /// 同じ数の、ゲインを当てた後の見込み（対角ゲインで説明できない分）
    pub residual: f64,
    /// 商品のゲインと背景のゲインの食い違い（log2）。背景が飛んでいて使えなければ null
    pub background_disagreement: Option<f64>,
    /// 階調の違いまで含めた突き合わせ（Phase 41）。商品の明るさの幅が狭くて
    /// 指数が決まらなければ null
    pub tone: Option<MatchColorTone>,
}

/// 階調の写像（`v' = gain × v^gamma`）で突き合わせた結果。**採ったかどうかに関わらず出る。**
#[derive(Debug, Serialize)]
pub struct MatchColorTone {
    pub gamma: f64,
    pub gain: [f64; 3],
    /// 帯ごとの色差の平均の、写像を当てた後の見込み
    pub residual: f64,
    /// 写像で背景の色を写した先と、基準の背景との食い違い（log2）
    pub background_disagreement: Option<f64>,
    /// 対角ゲインの代わりにこちらを採ったか（`estimate` の数はこの写像のものになる）
    pub chosen: bool,
}

/// 商品の中まで不透明な画素の、画素ごとの ΔE76。
#[derive(Debug, Serialize)]
pub struct ColorShiftReport {
    pub mean: f64,
    pub p95: f64,
    pub max: f64,
}

#[derive(Debug, Serialize)]
pub struct ProcessReport {
    /// 契約の版。`SCHEMA_VERSION` を参照
    pub schema_version: u32,
    pub input: String,
    pub source: Dimensions,
    pub outputs: Vec<OutputReport>,
    /// 入力で検出した色空間の名前
    pub color_space: String,
    /// 埋め込み ICC 自身の名乗り（ICC が無ければ出さない）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_profile: Option<String>,
    /// sRGB へ変換したか
    pub color_converted: bool,
    /// この実行が実際に書き出したか。`--dry-run` なら true で、`outputs[].path`
    /// にファイルは無い。**キーは常に出す。** 省いて「無ければ書いた」にすると、
    /// 古いバージョンで走った結果と書いた結果が同じ形になり、成果物が無いのに
    /// あるものとして次へ進む事故を防げない
    pub dry_run: bool,
    /// 回転した場合のみ出す。convert / resize は回さないのでキーごと現れない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotate: Option<RotateReport>,
    /// `kiri crop` だけが出す。ほかのコマンドではキーごと現れない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop: Option<CropReport>,
    pub elapsed_ms: u128,
    pub warnings: Vec<Warning>,
}

/// `kiri crop` が切り出したもの。
///
/// **見せるための画像を作る側が、元の座標へ戻すのに要る値を返す。** 切り出した
/// 矩形は `--rect` を省けば画像全体で、出力の寸法は `outputs[]` が言う
#[derive(Debug, Serialize)]
pub struct CropReport {
    /// 切り出した入力の矩形（`[x1, y1, x2, y2]`、両端を含む。EXIF の向きを適用した後の画素）
    pub rect: [u32; 4],
    /// 入力に不透明でない画素が 1 つでもあったか（`info` の `has_alpha` と同じ意味）
    pub source_has_alpha: bool,
    /// 透過を市松模様の上に重ねたか（`--checker`）
    pub checker: bool,
}

/// `kiri compare` の結果。
///
/// **`ProcessReport` ではない。** 読むのは 2 枚（出力と正解）で、書くのは
/// 任意の合成画像 1 枚である。`outputs[]` の形に入れると、測った値の置き場が無い
#[derive(Debug, Serialize)]
pub struct CompareReport {
    /// 契約の版。`SCHEMA_VERSION` を参照
    pub schema_version: u32,
    /// 突き合わせた出力画像
    pub input: String,
    /// 正解アルファ
    pub truth: String,
    /// 正解（入力画像の座標）のうち、出力に写った矩形。`--source-rect` の値
    pub source_rect: [u32; 4],
    /// `source_rect` が写った出力の矩形。`--content-rect` の値
    pub content_rect: [u32; 4],
    /// 欠け: 正解では商品なのに出力に無い量（正解の商品の面積に対する割合）
    pub missing: f64,
    /// 漏れ: 正解では背景なのに出力にある量（正解の商品の面積に対する割合）
    pub leak: f64,
    /// 正解の商品が出力画像に占める割合
    pub truth_area: f64,
    /// 太さを測った升の一辺（入力画像の px）
    pub cell_px: f64,
    /// `--region` ごとの誤差の太さ。渡した順に並ぶ。画像の外の範囲は null
    pub regions: Vec<Option<RegionError>>,
    /// 合成画像を書いた先（`-o`）。書かなければ null
    pub output: Option<String>,
    pub elapsed_ms: u128,
    pub warnings: Vec<Warning>,
}

/// 範囲 1 つの誤差の太さ（入力画像の px）
#[derive(Debug, Serialize)]
pub struct RegionError {
    pub missing_px: f64,
    pub leak_px: f64,
}

/// 素材そのものの出来（`kiri::quality`、Phase 38）。`info` と `cutout` が返す。
///
/// **測れなかった値は null で、キーは常に出す**（`mask.*` と同じ規約）。null は
/// 「問題が無かった」ではなく「測る材料が無かった」——エッジが 1 本も無い
/// 模様の無い商品、平らな所の無い画像、64px に満たない画像がそうなる。
/// 未測定を合格と混ぜないので、null のときは対応する警告も出ない。
#[derive(Debug, Clone, Serialize)]
pub struct QualityReport {
    /// 商品の領域をどこから取ったか（"mask" / "subject" / "alpha" / "image"）
    pub measured_on: &'static str,
    /// 立ち上がり幅を測ったエッジの本数
    pub edge_count: usize,
    /// 商品のエッジの 10–90% の立ち上がり幅の中位値（長辺 1000px 換算の px）
    pub edge_spread: Option<f64>,
    /// 同じ中位値を素材の px で
    pub edge_spread_px: Option<f64>,
    /// 測れたセルのうち、ぼけているセルの割合
    pub blurred_share: Option<f64>,
    /// 実効の長辺(px)。スペクトルの打ち切りから推定する
    pub effective_long_side: Option<u32>,
    /// 実効の長辺 / 実際の長辺
    pub effective_ratio: Option<f64>,
    /// JPEG の 8x8 格子の境の段差 / 格子の中の段差（平らな所だけで測る）
    pub jpeg_blocking: Option<f64>,
    /// 同じ 2 つの段差の差（輝度 0〜255）。比が大きくても段差が小さければ見えない
    pub jpeg_blocking_step: Option<f64>,
    /// スペクトルのナイキストの 3/4 より上の平均（低域に対する dB）。拡大の痕跡
    pub high_band_db: Option<f64>,
    /// キャンバスへ置いた中身の、実効解像度に対する倍率（`cutout` でキャンバスを
    /// 使ったときだけ出る。`canvas` ブロックと同じ規約）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_scale: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct MaskReport {
    /// 前景が画像全体に占める割合。極端な値は失敗の兆候
    pub foreground_ratio: f64,
    /// 前景の外接矩形 [x1, y1, x2, y2]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<[u32; 4]>,
    /// 前景が画像の外周に接しているか（商品の見切れ）
    pub touches_edge: bool,
    /// 切り抜き境界の内側で測った商品と背景の色差(ΔE)の中央値。
    /// 背景自身のばらつきを下回っていれば、その輪郭は色の違いではなく
    /// フィルの停止位置で決まっており、結果は信頼できない。
    ///
    /// 前景が無ければ null。キー自体は常に出す。null になるのは
    /// エージェントが最も知りたい失敗ケースであり、キーごと消えると
    /// 「値が無い」と「そもそも報告されていない」を区別できないため。
    pub separability: Option<f64>,
    /// 境界近傍で不透明なのに、元画素の色が局所背景と見分けがつかない画素の割合。
    /// `separability` は境界の内側を測るため、前景の外側に張り付いた背景色の縁を
    /// 検出できない。この値が大きいときは、白背景では見えなくても黒や色付きの
    /// 下地に載せた瞬間に輪郭が光る。
    ///
    /// 局所背景の参照は、**背景モデルと矛盾しない透明画素**だけから採る
    /// （許容 ΔE は外周の残差 p90 の 2 倍、下限 3）。門が無いと、輪郭の色差が
    /// `--tolerance` を下回る素材でフィルが食った商品の外縁が参照になり、
    /// 残った純粋な商品が「背景色のまま」と数えられる。詳細は
    /// `cutout::diagnostics::local_background`。
    ///
    /// 測る対象の境界が無ければ null。`separability` と同じく、キー自体は
    /// 常に出す。0 と報告すると「縁が残っていない」に見えてしまうが、
    /// それと「そもそも測れていない」はまったく別の状態である。
    pub halo_ratio: Option<f64>,
    /// 境界法線方向にアルファが 0.9 から 0.1 へ落ちるまでの幅(px)の中央値。
    /// 鮮鋭な輪郭では 1 前後、6 以上なら輪郭がぼやけている。
    /// 遷移を1本も追えなければ null
    pub edge_width: Option<f64>,
    /// 二値輪郭が、それを滑らかにした参照輪郭からどれだけ離れているかの平均
    /// （px、**長辺 1000px 換算**）。輪郭が輪郭に沿って蛇行していれば大きくなる。
    ///
    /// `edge_width` はアルファ遷移の**幅**しか見ないので、ギザギザには反応
    /// しない。実写（不織布の上のリモコン）では `halo_ratio` 0.001 /
    /// `separability` 54.7 と合格を返しながら上辺・下辺がギザギザになる。
    ///
    /// 測れる輪郭が無ければ null
    pub contour_roughness: Option<f64>,
    /// 境界の内側の帯にある不透明画素のうち、元の色が局所前景より局所背景に
    /// 近いものの割合。背景のテクスチャが縁に張り付いていれば大きくなる。
    ///
    /// `halo_ratio` は「局所背景と ΔE≤3」という絶対的な基準なので、繊維の
    /// ばらつきが ΔE 5〜10 ある不織布では張り付いた繊維が数から漏れる。
    ///
    /// 帯の半分以上で判定できなければ null。分母は判定できた画素なので、
    /// 判定不能が大半を占めたまま割合を返すと、残りについて「汚染されて
    /// いない」と言ったことになってしまう
    pub rim_contamination: Option<f64>,
    /// --debug-mask で書き出したマスク画像のパス
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug_mask: Option<String>,
}

/// 合成した落ち影が実際にどう効いたか。
///
/// **`--shadow synth` のときだけ出る**（`constraints` / `segment` と同じ規約）。
/// `--shadow off` でキーごと消すのは、`null` を出すと「合成したが影が残らなかった」
/// と読めてしまうためである。頼んだかどうかは `settings.shadow` が常に言う。
///
/// 数値はすべて**実際に効いた実寸の px**。指定は長辺 1000px 換算なので、
/// そのままでは「この画像で何 px ずらしたか」を語らない（`smooth_radius_px`
/// と同じ理由）。
#[derive(Debug, Serialize)]
pub struct ShadowReport {
    /// 実際にずらした量 [dx, dy]
    pub offset: [i32; 2],
    /// 実際に掛けたぼかしの σ
    pub blur: f64,
    pub opacity: f64,
    /// `#RRGGBB`
    pub color: String,
    /// 影のアルファが 0 より大きい画素の外接矩形 [x1, y1, x2, y2]。
    /// 1 画素も無ければ null
    pub bounds: Option<[u32; 4]>,
    /// 影の一部が画像（またはキャンバス）の外にあるか。
    ///
    /// **最終の影のアルファで決める。** ずらしただけで外へ落ちた画素があるか、
    /// 外周の 1 列・1 行に影が残っている（= その先へ続いていた）ときに真。
    ///
    /// **`bounds` が null でも真になりうる。** ずらし量が画像より大きければ
    /// 影は 1 画素も残らないが、それは「影を置かなかった」のではなく
    /// 「全部はみ出した」である。2 つを 1 つのキーに畳むと、指定が効かなかった
    /// 理由を追う手段が無くなる。`--shadow-opacity 0` は影を置かない指定
    /// なので必ず偽になる
    pub clipped: bool,
}

/// 合成した反射が実際にどう効いたか。
///
/// **`ShadowReport` と同型にしてある。** `--reflect on` のときだけ出て、
/// `off` ではキーごと消える（`null` を出すと「敷いたが反射が残らなかった」と
/// 読めてしまう）。頼んだかどうかは `settings.reflect` が常に言う。
///
/// `height` / `gap` は**長辺 1000px 換算の指定を実寸へ掛け戻した px**。
/// 指定値をそのまま返すと、長辺が違う素材のあいだで同じ数字が違う見た目を
/// 指すことになる（`ShadowReport` と `smooth_radius_px` と同じ理由）。
///
/// **`--reflect-color` に相当するキーは無い。** 反射は商品の画素をそのまま
/// 写すので、色は商品が決める（design.md 4.16）。
#[derive(Debug, Serialize)]
pub struct ReflectReport {
    /// 要求した高さを実寸へ掛け戻した px。
    ///
    /// **実際に敷いた行数ではない。** 写せる行は商品のアルファの下端より上に
    /// ある分しかなく、足元の数行は減衰が 8bit の丸めで 0 になる。**占めた
    /// 範囲は `bounds` で読む**（`bounds` が null なら 1 行も残っていない）
    pub height: u32,
    /// 要求した隙間を実寸へ掛け戻した px
    pub gap: u32,
    /// 商品に接する側の不透明度。足元へ 0 まで線形に薄まる
    pub opacity: f64,
    /// 反射のアルファが 0 より大きい画素の外接矩形 [x1, y1, x2, y2]。
    /// 1 画素も無ければ null
    pub bounds: Option<[u32; 4]>,
    /// 反射の一部が画像（またはキャンバス）の外にあるか。
    ///
    /// **最終の反射のアルファで決める。** インクの出る行が画像の外へ落ちたか、
    /// 外周の 1 列・1 行に反射が残っている（= その先へ続いていた）ときに真。
    ///
    /// **`bounds` が null でも真になりうる。** 隙間が画像より大きければ反射は
    /// 1 画素も残らないが、それは「反射を敷かなかった」のではなく「全部
    /// はみ出した」である。`ShadowReport::clipped` とまったく同じ規約で、
    /// `--reflect-opacity 0` と `--reflect-height 0` は敷かない指定なので
    /// 必ず偽になる
    pub clipped: bool,
}

/// `--edge-repair auto` が何をしたか。**指定したときだけ出る**（`optimize` と同じ規約）。
#[derive(Debug, Serialize)]
pub struct EdgeRepairReport {
    /// 解き直した窓の数。0 なら成果物は off と同じ（何もしていないか、解き直して戻した）
    pub repaired: usize,
    /// 解き直した窓（`[x1, y1, x2, y2]`、両端を含む入力の画素。`applied_bbox` と同じ座標系）
    pub windows: Vec<[u32; 4]>,
    /// 見送った理由の警告 code。見送っていなければ null
    pub gated_by: Option<WarningCode>,
    /// 解き直した結果が新たに出したので 1 回目へ戻した、その警告 code。
    /// 戻していなければ null
    pub reverted_by: Option<WarningCode>,
    /// 1 回目の指標
    pub before: EdgeRepairMetrics,
    /// 差し替えた後の指標（`mask.*` と同じ値）
    pub after: EdgeRepairMetrics,
}

/// 解き直しの前後で比べる指標。丸めは `mask.*` と同じ小数第 4 位。
#[derive(Debug, Serialize)]
pub struct EdgeRepairMetrics {
    pub halo_ratio: Option<f64>,
    pub contour_roughness: Option<f64>,
    pub rim_contamination: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct CanvasReport {
    pub width: u32,
    pub height: u32,
    pub fill_ratio: f64,
    /// キャンバス上に配置された商品の寸法
    pub content: [u32; 2],
    /// キャンバス左上からの配置位置
    pub offset: [u32; 2],
    /// 元の商品寸法に対する倍率。1.0 を超えていれば拡大している
    pub scale: f64,
}

/// 実際に効いた設定。
///
/// 結果が期待と違ったとき、エージェントが最初に確かめたいのは「自分の指定が
/// 効いたのか、既定のまま走ったのか」である。切り抜きの挙動を決める値は
/// `--json` だけで分かるようにしておく。バッチでは spec の継承（defaults →
/// item）が絡むので、なおさら結果側に答えが要る。
#[derive(Debug, Serialize)]
pub struct SettingsReport {
    /// 背景色との色差(ΔE)の許容量
    pub tolerance: f64,
    /// 1px あたりの輝度変化がこの値を超える輪郭でフィルを止める。0 で無効。
    /// 未指定のまま背景のテクスチャで自動調整された場合は、調整後の値が入り、
    /// `warnings` にその旨が 1 行出る
    pub edge_threshold: f64,
    /// 背景を広げる際に 1px あたりに許した色差(ΔE)。0 で 2 段階フィルは無効
    pub step_tolerance: f64,
    /// 落ち影として消した明度(L*)の落ち込みの上限。0 で影を残す
    pub shadow_tolerance: f64,
    /// 測地的オープニングの半径(px)。0 で無効
    pub seal: u32,
    /// 孤立ノイズ除去の半径(px)
    pub cleanup: u32,
    /// フェザリング半径(px)
    pub feather: u32,
    /// 境界の色かぶり除去を行ったか
    pub despill: bool,
    /// 境界帯のアルファを色から推定し直したか
    pub refine: bool,
    /// 境界のアルファの解き方（"projection" / "guided" / "closed-form"）
    pub matting: &'static str,
    /// 帯の中の二値輪郭に掛けたメディアンの半径(px, 長辺 1000px 換算)。0 で無効。
    /// **要求値である**（上限 16）。実際に効いた実寸の半径は `smooth_radius_px`
    pub smooth_contour: f64,
    /// 実際に効いた平滑化の半径(px)。**指定値からは読めない**——長辺 1000px
    /// 換算の値が解像度で掛け戻され、48px で頭打ちになる。`--no-refine` では
    /// 平滑化そのものが無いので現れない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smooth_radius_px: Option<u32>,
    /// 帯の中の二値画素を局所の色で塗り直したか
    pub reclassify: bool,
    /// 実際に効いた背景のモデル（"flat" / "field"）。**指定値ではない**——
    /// 既定の `auto` は背景の均一度を見てどちらかを選ぶ
    pub background_model: &'static str,
    /// 実際に効いた帯幅の下限(px)。**指定値からは読めない**——輪郭が粗ければ
    /// 粗さぶんだけ持ち上がる。`--no-refine` では帯そのものが無いので現れない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub band_min_radius: Option<u32>,
    /// `--optimize` を渡したか。**常に出す。**
    ///
    /// 出したのは、この 1 行が上の `tolerance` / `background_model` /
    /// `applied_bbox` の出所を変えるからである。true なら 3 つとも kiri が
    /// 探索して選んだ値で、何を試したかは `optimize.candidates[]` にある
    pub optimize: bool,
    /// `--auto` を渡したか。**常に出す。**
    ///
    /// true なら、探索するか・解き直すかを kiri が既定の切り抜きの警告から
    /// 決めている。実際に走ったかは `optimize` ブロックの有無と
    /// `edge_repair.repaired` が言う
    pub auto: bool,
    /// 落ち影を合成したか（"off" / "synth"）。**常に出す。**
    /// 実際に効いたずらし量とぼかしは `shadow` ブロックのほう
    pub shadow: &'static str,
    /// 反射を合成したか（"off" / "on"）。**常に出す。**
    ///
    /// `shadow` と同じ二段構えである。頼んだかどうかはここ、実際に効いた
    /// 高さと隙間は `reflect` ブロックが言う。**単一のノブなので `settings` に
    /// 置く**——`color` だけは要求値をブロックの中に持つが、
    /// あれは白点と露出の 2 段を 1 ブロックで語る必要があるためで、
    /// `--shadow` / `--rotate` / `--segment` と同じこちらが既定の形である
    pub reflect: &'static str,
    /// `--rotate` の**指定値**。**常に出す。数値か `"auto"` の union である。**
    ///
    /// `shadow` と同じ二段構えである。実際に効いた角度は `rotate.angle`
    /// （`[0, 360)` へ正規化したもの）で、回らなかった指定——`0` と `360`——
    /// では `rotate` ブロックごと現れない。**ここが無いと、`--rotate 360` を
    /// 渡した実行と渡さなかった実行の JSON が 1 バイトも違わない**
    ///
    /// **`auto` を 0 に潰さない**のも同じ理由である。潰すと「回さないと指定した」と
    /// 「測って決めろと指定したが、測れなくて回らなかった」が同じ JSON になる。
    /// 後者が起きたことは `ROTATE_AUTO_SKIPPED` が理由つきで言うので、ここは
    /// 指定をそのままの形で返し切る（数値を指定した実行の形は 1 バイトも動かない）
    pub rotate: RotateArg,
    /// `--segment` の**指定値**（"off" / "auto" / "isnet"）
    pub segment: &'static str,
    /// 実際にモデルが走ったか。**`auto` では指定値から読めない**——
    /// 色で解けると判断すれば走らない。`off` なら必ず false
    pub segment_ran: bool,
    /// `--profile` を渡したときだけ出る。渡さない実行の結果 JSON は
    /// **1 バイトも変わらない**ので `SCHEMA_VERSION` は据え置きである
    /// （`compliance` ブロックとまったく同じ論法。キーが増えるのは
    /// 新しい指定を書いた実行だけで、既存の読み手が見ている形は動かない）。
    ///
    /// **ここは指定値である。** profile が実際に何を決めたかは、同じ
    /// `settings` の `tolerance` や `canvas` ブロックが効いた値として語り、
    /// 明示指定に上書きされた項目は `PROFILE_OVERRIDDEN` が 1 件ずつ言う
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<ProfileRef>,
}

/// 効いた profile の名乗り。
///
/// **版を必ず添える。** モール規格は変わるので、名前だけでは「どの時点の規格で
/// 通ったのか」が結果から読めない。古い kiri が古い規格で合格を出すこと自体は
/// 避けられない以上、せめて鮮度を呼び出し側が判断できる形にしておく。
///
/// 条件そのもの（長辺・背景・占有率と出典の URL）は載せない。**同じ表を
/// 結果ごとに配ると、1 つの規格が実行の数だけ複製される**——表は
/// `kiri schema` の `profiles[]` が 1 度だけ配り、ここはその表のどの行かを指す。
#[derive(Debug, Serialize)]
pub struct ProfileRef {
    pub name: &'static str,
    pub revision: &'static str,
}

/// `--optimize` が何を試し、どう選んだか。**走ったときだけ出る。**
///
/// **選ばれなかった候補も見せる。** エージェントが「2 位のほうが自分の目的に
/// 合う」と判断して明示指定へ切り替えられるようにするためで、そのときは
/// `candidates[]` の値をそのまま `--tolerance` / `--bbox` / `--background-model`
/// へ写せばよい。
#[derive(Debug, Serialize)]
pub struct OptimizeReport {
    /// 探索段で使った長辺(px)。元がこれより小さければ元の長辺
    pub searched_at: u32,
    /// 全候補。**並びは探索段（縮小版）の順位のまま**である。原寸でも回した
    /// 候補は `stage` が `"final"` になり、数値は原寸のもので上書きしてある
    pub candidates: Vec<OptimizeCandidate>,
    /// 選ばれた候補。`candidates[]` の中の 1 つと同じ内容
    pub chosen: OptimizeCandidate,
    /// 成果物が `chosen` の候補で切ったものか。**`--auto` は、既定の 1 回を
    /// 上回らない探索の結果を採らない**（`optimize::search_beats_first`）ので、
    /// そのときだけ false。返すのは既定の 1 回か、致命の警告が残った探索では
    /// モデルの領域で切り直した結果（`settings.segment_ran`）である。
    /// false のとき `settings` / `mask` は返した結果のもので、`chosen` とは一致しない
    pub adopted: bool,
    /// 成果物の出所。**常に出す。**
    ///
    /// - `"search"`: `chosen` の候補（`adopted` が true）
    /// - `"segment"`: `--auto` がモデルへ昇格し、その領域を既定の設定で切った結果
    /// - `"default"`: 既定の設定で切った 1 回
    ///
    /// `settings.segment` / `settings.segment_ran` から推し量らせない——
    /// `--segment auto` の門が走らせなかった後に昇格した実行では、指定値は
    /// "auto" のままである
    pub returned: &'static str,
    /// 探索そのものに掛かった時間。結果全体の `elapsed_ms` の内数
    pub elapsed_ms: u128,
}

/// 1 候補の設定と、その設定で得られた指標。
#[derive(Debug, Clone, Serialize)]
pub struct OptimizeCandidate {
    pub tolerance: f64,
    /// **原寸の画素座標**。`stage` に関わらず原寸で表す（縮小版の座標を出しても
    /// `--bbox` へ写せない）。矩形を使わない候補は null
    pub bbox: Option<[u32; 4]>,
    /// `--background-model` の**要求値**（"auto" / "flat"）。`auto` が何を選んだかは、
    /// 選ばれた候補については `settings.background_model` が効いた値で答える
    pub background_model: &'static str,
    /// どの寸法で回したか（"search" = 縮小版だけ / "final" = 原寸でも回した）
    pub stage: &'static str,
    pub foreground_ratio: f64,
    pub touches_edge: bool,
    pub separability: Option<f64>,
    pub halo_ratio: Option<f64>,
    pub contour_roughness: Option<f64>,
    pub rim_contamination: Option<f64>,
    /// 出た警告の code だけ。文言は `warnings` の側にある
    pub warnings: Vec<String>,
    /// 同じ列（同じ bbox・同じモデル）で許容量を 1 段上げたときに、前景比率が
    /// 3 割を超えて落ちた候補か。**警告 code は持たない。**
    ///
    /// 商品ごと背景として飲まれた結果は、縁の残りと汚染が減った**良い数値**として
    /// 現れる。順位の上ではこれを致命的な警告 1 つと同じ重さで扱うが、
    /// `score.fatal`（出た警告の数）には足さない
    pub collapsed: bool,
    pub score: OptimizeScore,
    pub chosen: bool,
}

/// 候補の指標を順位の形へ畳んだ 4 つの値。
///
/// **2 つの段は別の並べ方をする。** 最終段（原寸）は `fatal + collapsed` →
/// `unmeasured` → `quality` → `separability` の辞書式だが、探索段（縮小・
/// `refine` 抜き）は `refine` に依らない量だけを見る——`NOT_SEPARABLE` /
/// `FOREGROUND_TOO_SMALL` / `FOREGROUND_TOO_LARGE` の数 + `collapsed` →
/// `separability` の順である。`stage` が `search` の候補で `quality` を
/// 読むときは、その数がその候補の順位に効いていないことに注意する。
#[derive(Debug, Clone, Copy, Serialize)]
pub struct OptimizeScore {
    /// 出た致命的な警告の数。少ないほど良い
    pub fatal: usize,
    /// 測れなかった診断値の数（0-3）。少ないほど良い
    pub unmeasured: usize,
    /// 品質の重み和（縁の残り・輪郭の粗さ・縁の汚染を警告しきい値で割った和）。
    /// 小さいほど良い
    pub quality: f64,
    /// 境界の色差。大きいほど良い。測れなければ 0
    pub separability: f64,
}

/// 空間的な指示（トライマップ・マスク画像・多角形・種）が何を占めたか。
///
/// **指定があったときだけ出す**（`rotate` と同じ規約で、無ければキーごと無い）。
/// `null` も出さないのは、「指示していない」と「指示したが空だった」を同じ形に
/// しないためである。後者は `sources` に名前が出ないうえ、比率が 0 になる。
///
/// `--bbox` はここに入れない。`settings` と `applied_bbox` が既に同じことを
/// 言っており、2 箇所で名乗ると別の指定が 2 つあるように読める。
#[derive(Debug, Serialize)]
pub struct ConstraintsReport {
    /// 効いた入口の名前（trimap / fg_mask / bg_mask / fg_polygon / bg_polygon /
    /// fg_seed）。**渡したのにここへ出ていなければ、その指示は 1 画素も
    /// 塗っていない**（空のマスク、画像の外だけを指す多角形など）
    pub sources: Vec<String>,
    /// 確定前景が画像に占める割合
    pub fg_ratio: f64,
    /// 確定背景が画像に占める割合
    pub bg_ratio: f64,
    /// どちらでもない画素の割合。トライマップの不明帯はここに入る
    pub unknown_ratio: f64,
    /// 確定前景として指示された画素数。
    ///
    /// **比率は桁落ちする。** `round4` は 12MP の 1000 画素を 0.0001 に落とし、
    /// 5712x4284 の 20x20 に至っては 0.0000 になる。`sources` に名前が出ている
    /// のに比率が 0.0 という結果を、エージェントは「効かなかった」としか
    /// 読めない。画素数なら 1 画素でも 1 と出る
    pub fg_pixels: u64,
    /// 確定背景として指示された画素数
    pub bg_pixels: u64,
}

#[derive(Debug, Serialize)]
pub struct CutoutReport {
    /// 契約の版。`SCHEMA_VERSION` を参照
    pub schema_version: u32,
    pub input: String,
    pub source: Dimensions,
    pub outputs: Vec<OutputReport>,
    /// 入力で検出した色空間の名前
    pub color_space: String,
    /// 埋め込み ICC 自身の名乗り（ICC が無ければ出さない）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_profile: Option<String>,
    /// sRGB へ変換したか
    pub color_converted: bool,
    /// この実行が実際に書き出したか。`--dry-run` なら true で、`outputs[].path`
    /// にファイルは無い。**キーは常に出す。** 省いて「無ければ書いた」にすると、
    /// 古いバージョンで走った結果と書いた結果が同じ形になり、成果物が無いのに
    /// あるものとして次へ進む事故を防げない
    pub dry_run: bool,
    pub background: BackgroundReport,
    /// 主体候補。検出できなければ null（キーは常に出す）
    pub subject: Option<SubjectReport>,
    /// 実際に効いた切り抜きの設定
    pub settings: SettingsReport,
    /// 実際に適用された bbox（未指定なら None）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied_bbox: Option<[u32; 4]>,
    /// 空間的な指示が何を占めたか。指示が無ければキーごと現れない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub constraints: Option<ConstraintsReport>,
    /// モデルが走ったときだけ出る。`--segment off`（既定）ではキーごと無い
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment: Option<SegmentReport>,
    /// 探索が走ったときだけ出る（`--optimize`、または `--auto` が昇格した実行）。
    /// 走らなければキーごと無い
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optimize: Option<OptimizeReport>,
    /// `--edge-repair auto` か `--auto` を渡したときだけ出る。off の実行の JSON は
    /// 1 バイトも動かない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge_repair: Option<EdgeRepairReport>,
    /// `--white-balance` / `--exposure` のどちらかに `auto` を渡したときだけ出る。
    /// 既定（どちらも off）ではキーごと無い——`optimize` / `shadow` /
    /// `compliance` と同じ規約で、**渡さない実行の結果 JSON は 1 バイトも
    /// 変わらない。**
    ///
    /// **`settings` には置かない。** 置けば既定の実行の JSON が変わり、
    /// 「既定 off なら 1 バイトも変わらない」が破れる。要求したモードは
    /// このブロックの `white_balance` / `exposure` が持つ——ブロックが現れる
    /// のは要求した実行だけなので、置き場所としてそこで足りる
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<ColorReport>,
    /// セットの色合わせ。**`set.match_color` を書いた batch の項目にだけ出る**
    /// （書かない実行ではキーごと現れない）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_color: Option<MatchColorReport>,
    /// `--rotate` で回したときだけ出る。既定（0 度）ではキーごと無い。
    /// **`mask` / `background` / `subject` の座標は回す前のもの**で、
    /// ここに出る角度はそれらを測った後に掛かった変換である
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotate: Option<RotateReport>,
    pub mask: MaskReport,
    /// 素材の出来。商品の領域は最終マスクの前景（座標は `mask` と同じ回す前の入力）
    pub quality: QualityReport,
    /// `--fail-on` を渡したときだけ出る。`optimize` / `segment` と同じ規約で
    /// キーごと現れない——**渡さない実行の結果 JSON は 1 バイトも変わらない。**
    ///
    /// 不合格でも結果 JSON は通常どおり全部返る（`outputs[]` も `mask` も
    /// `background` もある）。処理は成功していて成果物も存在するので、
    /// `ErrorReport` に差し替えると「何が不合格だったか」も「何が書かれたか」も
    /// 追えなくなる
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compliance: Option<ComplianceReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canvas: Option<CanvasReport>,
    /// 落ち影を合成したときだけ出る。`--shadow off`（既定）ではキーごと無い
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow: Option<ShadowReport>,
    /// 反射を合成したときだけ出る。`--reflect off`（既定）ではキーごと無い。
    /// **`shadow` の隣に置く**——層としては商品と影のあいだで、順序も
    /// 「下地 → 影 → 反射 → 商品」である
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reflect: Option<ReflectReport>,
    /// --preview で書き出した検証用画像のパス
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    pub elapsed_ms: u128,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Serialize)]
pub struct BatchItemReport {
    pub input: String,
    pub output: String,
    /// `"ok"` / `"rejected"` / `"error"`。**`rejected` も処理としては成功**
    /// している（成果物は書かれている）ので、`result` は通常どおり入る。
    ///
    /// `--state` で飛ばした項目は**前回の status をそのまま**名乗る（飛ばしたこと
    /// は `skipped` が言う）。飛ばすのは前回 `ok` か `rejected` で終わった項目だけ
    pub status: &'static str,
    /// `--state` で前回の結果を使い、この実行では処理しなかった。
    /// **処理した項目ではキーごと現れない**——`--state` を渡さない実行の結果 JSON は
    /// 1 バイトも変わらない
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<ItemResult>,
    /// spec の `compose` で組んだ 1 枚ずつ（Phase 49）。**spec に `compose` が
    /// 無い実行と、切り抜きに失敗した項目ではキーごと現れない**
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compose: Option<ItemCompose>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
}

/// batch の 1 項目で組んだ 1 枚（`results[].compose[]`）。
#[derive(Debug, Serialize)]
pub struct BatchComposeReport {
    /// spec の `compose[].name`
    pub name: String,
    /// 書いた先（置換と解決を済ませたパス）
    pub output: String,
    /// `"ok"` / `"rejected"` / `"error"` / `"planned"`（`--dry-run` で組まなかった）
    pub status: &'static str,
    /// `kiri compose --json` の結果そのもの
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Box<ComposeReport>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
}

/// `results[].compose`。飛ばした項目は前回の並びをそのまま返す（`ItemResult` と同じ理由）。
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ItemCompose {
    Fresh(Vec<BatchComposeReport>),
    Recorded(OrderedJson),
}

impl ItemCompose {
    pub fn to_json(&self) -> OrderedJson {
        match self {
            ItemCompose::Fresh(reports) => OrderedJson::of(reports),
            ItemCompose::Recorded(json) => json.clone(),
        }
    }

    /// 書いたファイルのパスと大きさ。**書けた 1 枚だけ**（失敗と `planned` は書いていない）
    pub fn output_files(&self) -> Vec<(String, u64)> {
        let json = self.to_json().to_value();
        json.as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let output = &c["result"]["output"];
                if c["result"]["dry_run"].as_bool() != Some(false) {
                    return None;
                }
                Some((
                    output["path"].as_str()?.to_string(),
                    output["bytes"].as_u64()?,
                ))
            })
            .collect()
    }

    pub fn has_warnings(&self) -> bool {
        self.to_json()
            .to_value()
            .as_array()
            .into_iter()
            .flatten()
            .any(|c| {
                c["result"]["warnings"]
                    .as_array()
                    .is_some_and(|w| !w.is_empty())
            })
    }
}

/// batch の 1 項目の `result`。
///
/// **飛ばした項目は前回の結果を JSON のまま持つ。** 記録から型へ読み戻すと、
/// 版の間で欄が増えたときに読めない記録が出る。記録は kiri の版を指紋に
/// 含めているので、飛ばせる記録は必ず今の版が書いたものだが、それでも
/// 「書いたとおりに返す」以上のことをする理由が無い。
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ItemResult {
    /// この実行で処理した
    Fresh(Box<CutoutReport>),
    /// `--state` の記録から取った前回の結果
    Recorded(OrderedJson),
}

/// 欄の並びを保ったままの JSON。
///
/// **欄の並びも契約である**（`outputs[]` の `path` → `format` → … の順は
/// マニフェストの試験がバイト列で見ている）。`serde_json::Value` は読み直すと
/// 欄を綴りの順に並べ替えるので、記録から返す結果がこの実行で処理した結果と
/// 違う並びになる。並びを保つ `preserve_order` は crate 全体の `Value` の振る舞いを
/// 変えるので入れず、要る所だけをこれで持つ。
#[derive(Debug, Clone, PartialEq)]
pub enum OrderedJson {
    Null,
    Bool(bool),
    Number(serde_json::Number),
    String(String),
    Array(Vec<OrderedJson>),
    Object(Vec<(String, OrderedJson)>),
}

impl OrderedJson {
    /// 型の値を、`Serialize` が出す並びのまま写す
    pub fn of<T: Serialize + ?Sized>(value: &T) -> OrderedJson {
        serde_json::to_string(value)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or(OrderedJson::Null)
    }

    /// 読むための `Value`（並びは要らない所で使う）
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    pub fn get(&self, key: &str) -> Option<&OrderedJson> {
        match self {
            OrderedJson::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

impl Serialize for OrderedJson {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            OrderedJson::Null => s.serialize_unit(),
            OrderedJson::Bool(b) => s.serialize_bool(*b),
            OrderedJson::Number(n) => n.serialize(s),
            OrderedJson::String(text) => s.serialize_str(text),
            OrderedJson::Array(items) => items.serialize(s),
            OrderedJson::Object(entries) => {
                let mut map = s.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

impl<'de> serde::Deserialize<'de> for OrderedJson {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = OrderedJson;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON の値")
            }
            fn visit_unit<E>(self) -> std::result::Result<OrderedJson, E> {
                Ok(OrderedJson::Null)
            }
            fn visit_none<E>(self) -> std::result::Result<OrderedJson, E> {
                Ok(OrderedJson::Null)
            }
            fn visit_some<D: serde::Deserializer<'de>>(
                self,
                d: D,
            ) -> std::result::Result<OrderedJson, D::Error> {
                serde::Deserialize::deserialize(d)
            }
            fn visit_bool<E>(self, v: bool) -> std::result::Result<OrderedJson, E> {
                Ok(OrderedJson::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> std::result::Result<OrderedJson, E> {
                Ok(OrderedJson::Number(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> std::result::Result<OrderedJson, E> {
                Ok(OrderedJson::Number(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> std::result::Result<OrderedJson, E> {
                Ok(serde_json::Number::from_f64(v).map_or(OrderedJson::Null, OrderedJson::Number))
            }
            fn visit_str<E>(self, v: &str) -> std::result::Result<OrderedJson, E> {
                Ok(OrderedJson::String(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> std::result::Result<OrderedJson, E> {
                Ok(OrderedJson::String(v))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<OrderedJson, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(OrderedJson::Array(items))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<OrderedJson, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry::<String, OrderedJson>()? {
                    entries.push(entry);
                }
                Ok(OrderedJson::Object(entries))
            }
        }
        d.deserialize_any(Visitor)
    }
}

/// `MatchColorReport` のうち、セット全体の報告を組むのに要る欄。
pub struct MatchColorView {
    pub role: String,
    pub status: String,
    pub reference: String,
    pub delta_e_before: Option<f64>,
    pub delta_e_after: Option<f64>,
}

impl ItemResult {
    pub fn fresh(report: CutoutReport) -> Self {
        ItemResult::Fresh(Box::new(report))
    }

    /// この実行で処理した結果。飛ばした項目では `None`
    pub fn as_fresh(&self) -> Option<&CutoutReport> {
        match self {
            ItemResult::Fresh(report) => Some(report),
            ItemResult::Recorded(_) => None,
        }
    }

    /// 記録へ残す形（欄の並びを保つ）
    pub fn to_json(&self) -> OrderedJson {
        match self {
            ItemResult::Fresh(report) => OrderedJson::of(report),
            ItemResult::Recorded(json) => json.clone(),
        }
    }

    pub fn has_warnings(&self) -> bool {
        match self {
            ItemResult::Fresh(report) => !report.warnings.is_empty(),
            ItemResult::Recorded(json) => json.to_value()["warnings"]
                .as_array()
                .is_some_and(|w| !w.is_empty()),
        }
    }

    pub fn has_warning(&self, code: WarningCode) -> bool {
        match self {
            ItemResult::Fresh(report) => report.warnings.iter().any(|w| w.code == code),
            ItemResult::Recorded(json) => json.to_value()["warnings"]
                .as_array()
                .is_some_and(|w| w.iter().any(|w| w["code"].as_str() == Some(code.as_str()))),
        }
    }

    /// 書いたファイルのパスと大きさ（`outputs[]` の順）
    pub fn output_files(&self) -> Vec<(String, u64)> {
        match self {
            ItemResult::Fresh(report) => report
                .outputs
                .iter()
                .map(|o| (o.path.clone(), o.bytes))
                .collect(),
            ItemResult::Recorded(json) => json.to_value()["outputs"]
                .as_array()
                .map(|outputs| {
                    outputs
                        .iter()
                        .filter_map(|o| {
                            Some((o["path"].as_str()?.to_string(), o["bytes"].as_u64()?))
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// `outputs[]` そのもの（マニフェストへ写す）
    pub fn outputs_json(&self) -> OrderedJson {
        match self {
            ItemResult::Fresh(report) => OrderedJson::of(&report.outputs),
            ItemResult::Recorded(json) => json
                .get("outputs")
                .cloned()
                .unwrap_or(OrderedJson::Array(Vec::new())),
        }
    }

    pub fn match_color(&self) -> Option<MatchColorView> {
        match self {
            ItemResult::Fresh(report) => report.match_color.as_ref().map(|m| MatchColorView {
                role: m.role.to_string(),
                status: m.status.to_string(),
                reference: m.reference.clone(),
                delta_e_before: m.delta_e_before,
                delta_e_after: m.delta_e_after,
            }),
            ItemResult::Recorded(json) => {
                let value = json.to_value();
                let m = value.get("match_color").filter(|m| m.is_object())?;
                Some(MatchColorView {
                    role: m["role"].as_str()?.to_string(),
                    status: m["status"].as_str()?.to_string(),
                    reference: m["reference"].as_str()?.to_string(),
                    delta_e_before: m["delta_e_before"].as_f64(),
                    delta_e_after: m["delta_e_after"].as_f64(),
                })
            }
        }
    }
}

#[derive(Debug, Serialize)]
pub struct BatchReport {
    /// 契約の版。`SCHEMA_VERSION` を参照
    pub schema_version: u32,
    pub spec: String,
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    /// `--fail-on` の条件に触れた項目の数。
    ///
    /// **不合格の項目も `succeeded` に数える。** 不合格でも処理は成功しており、
    /// 成果物は書かれている——`succeeded` は「書けた件数」である。ここは
    /// 「書けたが人が見るべき件数」を別に数える
    pub rejected: usize,
    /// 成功したが警告が付いた項目の数。目視確認の対象になる
    pub with_warnings: usize,
    /// `--state` の記録で前回の結果を使い、処理しなかった項目の数。
    ///
    /// **`succeeded` / `rejected` / `with_warnings` は飛ばした項目も数える**
    /// （前回の結果で）。数え上げは「この実行で何をしたか」ではなく「セットが
    /// 今どうなっているか」を言うので、飛ばしても同じ spec の答えは変わらない。
    /// `--state` を渡さない実行では常に 0
    pub skipped: usize,
    /// この実行が実際に書き出したか。項目ごとの結果にも同じものが入る
    pub dry_run: bool,
    /// セット統一が効いたときだけ出る。**`set` を書かない実行ではキーごと
    /// 現れない**——`compliance` / `optimize` と同じ規約で、渡さない実行の
    /// 結果 JSON は 1 バイトも変わらない。
    ///
    /// **1 点も測れずに効かなかった実行でも現れない。** ここが語るのは
    /// 「実際に何で揃えたか」であり、揃えていない実行に書く値が無い。
    /// 効かなかったことは `warnings` の `SET_NOT_MEASURED` が理由つきで言う
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set: Option<SetReport>,
    /// 実行**全体**に掛かる警告。項目ごとの警告は `results[].result.warnings`。
    ///
    /// いま入りうるのは `MANIFEST_PARTIAL` の 1 つだけ——batch は 1 件の失敗で全体を止めない
    /// 規約なので、失敗した項目があるのにマニフェストを書いたら、成功分だけを
    /// 載せたことをここで言う。**項目の警告に混ぜない**——どの項目の話でもない
    pub warnings: Vec<Warning>,
    pub elapsed_ms: u128,
    pub results: Vec<BatchItemReport>,
}

/// セット統一が実際に何で揃えたか。
///
/// **要求ではなく効いたものを返す。** 目標 T の出どころ（書かれた値か、
/// 測った中央値か）まで返すのは、同じ `fill_ratio` という数でも、次の一手が
/// そこで変わるためである——書いた値なら書き直せばよいが、中央値なら
/// **セットの構成を変えない限り動かない。**
#[derive(Debug, Serialize)]
pub struct SetReport {
    /// 大きさと余白の揃え。**`set.align` が効いた実行にだけ出る**——色だけを
    /// 揃えた実行では `align` から `clamped` までの 5 つがキーごと現れない
    #[serde(flatten)]
    pub placement: Option<SetPlacementReport>,
    /// 色の揃え。**`set.match_color` で基準を測れた実行にだけ出る**
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_color: Option<SetColorReport>,
}

/// `set.align` が実際に何で揃えたか。
#[derive(Debug, Serialize)]
pub struct SetPlacementReport {
    /// 何で揃えたか（"height" / "bbox"）
    pub align: &'static str,
    /// 効いた目標 T。**点ごとに実際に効いた占有率はこれではない**
    /// （`results[].result.canvas.fill_ratio` のほうが返す）
    pub fill_ratio: f64,
    /// T の出どころ（"specified" / "median"）
    pub source: &'static str,
    /// 代表寸法を測れた項目の数。`source` が "specified" なら 0
    /// （**測っていない**——書かれた T があるので pass 1 ごと省く）
    pub measured: usize,
    /// 占有率が 1.0 を超えて上限で止まった項目の数。
    /// 0 でない項目は `SET_SCALE_CLAMPED` を持つ
    pub clamped: usize,
}

/// `set.match_color` がセット全体で何をしたか。項目ごとの値は
/// `results[].result.match_color` が返す。
#[derive(Debug, Serialize)]
pub struct SetColorReport {
    /// 頼まれたこと（"measure" / "apply"）
    pub mode: &'static str,
    /// 基準の項目の `input`
    pub reference: String,
    /// 基準の出所（`specified` / `auto` / `first`）
    pub reference_source: &'static str,
    /// 自動で選ぼうとしたときの見込み。`specified` と、1 点も測れなかった `first` では null
    pub reference_selection: Option<ReferenceSelectionReport>,
    /// 基準と比べられた項目の数（基準そのものは数えない）
    pub measured: usize,
    /// 基準へ寄せた項目の数
    pub applied: usize,
    /// 寄せるよう頼まれたが寄せなかった項目の数（`MATCH_COLOR_SKIPPED` を持つ）
    pub skipped: usize,
    /// 基準から離れたままの項目の数（`SET_COLOR_MISMATCH` を持つ）
    pub mismatched: usize,
    /// 基準との色差（ΔE76）のセット内の最大と平均。揃える前
    pub delta_e_before: SpreadReport,
    /// 同じ数の、揃えた後（`measure` では前と同じ）
    pub delta_e_after: SpreadReport,
}

/// 色の基準を自動で選んだときの見込み（切り抜かずに測った値で数えたもの）。
#[derive(Debug, Serialize)]
pub struct ReferenceSelectionReport {
    /// 選んだ項目を基準にすると、寄せられるか寄せる必要が無いと見込んだほかの項目の数
    pub compatible: usize,
    /// 見込みを測れた項目の数（選んだ項目を含む）
    pub measured: usize,
}

/// セット内のばらつき（基準との ΔE76）。比べられた項目が無ければどちらも 0。
#[derive(Debug, Serialize)]
pub struct SpreadReport {
    pub max: f64,
    pub mean: f64,
}

/// `--fail-on` の判定。**`--fail-on` を指定したときだけ出る。**
///
/// **このブロックの形は `LintReport` が再利用する。** そのために
/// `expected` / `actual` を文字列へ畳まない——数値は数値のまま返す。
/// エージェントに正規表現を書かせないための決めである。
#[derive(Debug, Serialize)]
pub struct ComplianceReport {
    /// 利用者が書いた文字列をそのまま。**何を頼んだかが結果だけで分かる**
    pub fail_on: String,
    /// `checks[]` に `fail` も `unmeasurable` も 1 つも無いこと
    pub passed: bool,
    /// 不合格のときだけ名乗る code（`QUALITY_GATE_FAILED`）。合格なら null。
    ///
    /// **exit 5 は `ErrorReport` を返さない**ので、`kiri schema` の `errors[]` が
    /// 配る語彙と結果を突き合わせられる場所がここ以外に無い。エージェントは
    /// exit 5 を見てここを引けば、他の失敗とまったく同じ形で分岐できる
    pub code: Option<ErrorCode>,
    /// **評価したものを全部載せる**（`pass` も）。落ちたものだけを載せると、
    /// 「見た上で通った」と「そもそも見ていない」が区別できない。
    /// 並びは `compliance::Metric::ALL` の順で決定的
    pub checks: Vec<ComplianceCheck>,
}

/// 1 つの条件とその判定。
///
/// **キーは常に出し、当てはまらないところは `null`。** 省くと「条件が無い」と
/// 「報告していない」が同じ形になる。
#[derive(Debug, Serialize)]
pub struct ComplianceCheck {
    /// 見た指標。結果 JSON の `mask.*` のキーそのまま。
    ///
    /// **一意ではない。** `default` は指標ではなく code ごとに 1 行出すので、
    /// 同じ名前が 2 行並ぶことがある（一意なのは `code` のほう）
    pub name: &'static str,
    /// `"pass"` / `"fail"` / `"unmeasurable"`。
    ///
    /// **`default` の判定はここと `actual` で出どころが違う。** 合否は実際に
    /// 出た警告（生値で判定）から取り、`actual` は `round4` 済みの報告値なので、
    /// 4 桁目で両者がずれうる。明示のしきい値にはこのずれが無い
    pub status: &'static str,
    /// `lt` / `lte` / `gt` / `gte`（`fields[].warns[].operator` と同じ綴り）。
    /// 真偽の指標（裸のトークンで書く）と、固定のしきい値を持たない条件では null
    pub operator: Option<&'static str>,
    pub threshold: Option<Value>,
    /// 実測値。`mask.*` と同じ数である。測れなければ null
    pub actual: Option<Value>,
    /// 対応する警告 code。当てはまる警告が無ければ null
    pub code: Option<WarningCode>,
}

/// `kiri lint` の結果。**既にあるファイルを規格に照らしただけで、何も書かない。**
///
/// 形は `ComplianceReport` を写し取っている（`ComplianceReport` の doc が
/// 「このブロックの形は `LintReport` が再利用する」と宣言している）。
/// **同じ問い（この成果物は納品してよいか）に 2 つの形を持たせない**ためで、
/// `--fail-on` の結果を読める受け手は lint の結果もそのまま読める。
/// `expected` / `actual` を文字列へ畳まないのも同じ約束である。
///
/// `ComplianceReport` と違って `fail_on` の代わりに `profile` を持ち、検査した
/// ファイルそのものの事実（寸法・形式・バイト数）を並べる。lint には
/// `outputs[]` も `mask` も無いので、**ここが唯一それを言う場所**である。
#[derive(Debug, Serialize)]
pub struct LintReport {
    /// 契約の版。`SCHEMA_VERSION` を参照
    pub schema_version: u32,
    pub input: String,
    /// 照らした規格。条件そのものは `kiri schema` の `profiles[]` が配る
    pub profile: ProfileRef,
    pub file_size: u64,
    pub width: u32,
    pub height: u32,
    /// 実ファイルの形式（`jpeg` / `png` / `webp` / `avif`）。**拡張子ではない**
    pub format: String,
    /// `checks[]` が**すべて `pass`** であること。
    ///
    /// `fail` も `unmeasurable` も `skipped` も合格ではない
    /// （`compliance::FailOn::evaluate` とまったく同じ定義）。**exit 5 の意味は
    /// 「成果物はある。人が見る対象」**で、「検査できなかったので人が見てほしい」は
    /// まさにそれである。検査できなかったものを合格として数えると、AVIF を
    /// 渡した実行だけが構図を見ずに通り、利用者はそれを「見た上で通った」と読む
    pub passed: bool,
    /// 不合格のときだけ名乗る code（`PROFILE_VIOLATION`）。合格なら null。
    ///
    /// **exit 5 は `ErrorReport` を返さない**（検査は成功していて、対象の
    /// ファイルもそのままある）ので、`kiri schema` の `errors[]` が配る語彙と
    /// 結果を突き合わせられる場所がここ以外に無い。`compliance.code` と同じ役目
    pub code: Option<ErrorCode>,
    /// 検査したものを全部載せる（`pass` も）。落ちたものだけを載せると、
    /// 「見た上で通った」と「そもそも見ていない」が区別できない。
    /// **並びは決定的**で、`commands::lint::Check::ALL` の順に決まる
    pub checks: Vec<LintCheck>,
    pub warnings: Vec<Warning>,
}

/// `kiri lint` に 2 つ以上の入力かディレクトリを渡したときの結果。
///
/// **語彙は `BatchReport` から借りる。** `total` / `succeeded` / `failed` /
/// `rejected` / `with_warnings` と項目の `status` は、綴りも定義も batch と同じで
/// ある——同じ問い（この束の中で人が見るべきものはどれか）に 2 つの形を持たせない。
/// 項目の `result` は 1 枚の `kiri lint` が返す `LintReport` そのものである。
///
/// **所要時間を持たない。** 1 枚の `LintReport` も持っておらず、同じ入力を
/// 2 回検査した結果がバイト列として一致することを、束ねても崩さない
#[derive(Debug, Serialize)]
pub struct LintBatchReport {
    /// 契約の版。`SCHEMA_VERSION` を参照
    pub schema_version: u32,
    /// 照らした規格。項目すべてに共通する
    pub profile: ProfileRef,
    pub total: usize,
    /// 検査が成立した件数。**不合格（`rejected`）もここに数える**（batch と同じ）
    pub succeeded: usize,
    /// 読めない・辿れないファイルの件数。`status` が `"error"` の項目
    pub failed: usize,
    /// 検査が成立して、規格を満たさなかった件数
    pub rejected: usize,
    /// 検査が成立して、警告が付いた件数
    pub with_warnings: usize,
    /// 規格が規定する条件ごとの内訳。**読めなかった項目はどれにも数えない。**
    /// 並びは `commands::lint::Check::ALL` の順で決定的
    pub checks: Vec<LintCheckTally>,
    /// 入力の順（ディレクトリの中は名前のバイト順）。`--jobs` に依らない
    pub results: Vec<LintItemReport>,
}

/// 1 つの条件について、各 `status` を何件が取ったか。
#[derive(Debug, Serialize)]
pub struct LintCheckTally {
    /// `commands::lint::Check::as_str` の綴り（`checks[].name` と同じ）
    pub name: &'static str,
    pub pass: usize,
    pub fail: usize,
    pub unmeasurable: usize,
    pub skipped: usize,
}

/// 束の中の 1 件。形は `BatchItemReport` から `output` を除いたものである
/// （lint は何も書かない）。
#[derive(Debug, Serialize)]
pub struct LintItemReport {
    pub input: String,
    /// `"ok"` / `"rejected"` / `"error"`。**`rejected` も検査としては成功**
    /// している（`result` は通常どおり入る）
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<LintReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
}

/// 1 つの条件とその判定。
///
/// **キーは常に出し、当てはまらないところは `null`。** 省くと「条件が無い」と
/// 「報告していない」が同じ形になる（`ComplianceCheck` と同じ作法）。
#[derive(Debug, Serialize)]
pub struct LintCheck {
    /// 見た条件。`commands::lint::Check::as_str` の綴りで、**`checks[]` の中で
    /// 一意である**（`ComplianceCheck::name` とはそこが違う——あちらは
    /// `--fail-on default` が code ごとに行を出すので同じ名前が並ぶ）
    pub name: &'static str,
    /// `"pass"` / `"fail"` / `"unmeasurable"` / `"skipped"`。
    ///
    /// `unmeasurable` は「この画像では測れなかった」（主体を 1 つも検出できない）、
    /// `skipped` は「この形式では構造的に測れない」（AVIF の画素）。**次の一手が
    /// 違う**ので名前を分ける——前者は素材を、後者は形式を見ることになる
    pub status: &'static str,
    /// 規格が求めた値。条件ごとに形が違う（数値・真偽・許容する形式の配列・
    /// 上下限の組）。**文字列へ畳まない**
    pub expected: Option<Value>,
    /// 実測値。**測れなかったときだけ null** で、`skipped` は必ず null になる。
    ///
    /// `unmeasurable` でも値が入ることがある——AVIF の `color_space` は
    /// 「CICP は読めたが unspecified と書いてあった」という状態を取り、
    /// **読めた事実は返しつつ合否は名乗れない**。単色でない背景の
    /// `background` も同じで、`rgb` と `delta_e` は返る——「背景がベージュで
    /// 白から ΔE 40 外れている」は、均一と言えなくても人が次の一手を選ぶのに
    /// 要る事実である。`status` を見ずに `actual` の有無で合否を読まないこと。
    ///
    /// **測り方が 1 通りでない条件は、どう測ったかをここで名乗る**
    /// （`fill_ratio` の `source`）。並べた数だけでは、同じ 0.80 が
    /// アルファの外接矩形から出たのか色で見立てた主体から出たのか分からない
    pub actual: Option<Value>,
}

/// `--manifest` が書く JSON。
///
/// **時刻も所要時間も入れない。** 同じ入力から同じバイト列が出ることは kiri の
/// 中核の約束で、マニフェストは成果物と並べて版管理されうるものである。
/// `elapsed_ms` を持つ結果 JSON とは役目が違う——あちらは 1 回の実行の記録で、
/// こちらは**何が出来上がったか**の目録になる。
///
/// **パスは受け取った文字列をそのまま載せる。** 相対パスで呼べば相対パスが載り、
/// 成果物と並べて版管理できる。絶対パスで呼べば絶対パスが載る——ここで書き換えて
/// 相対へ寄せる実装にはしていない。`--output` も `--base-dir` も利用者が絶対パスで
/// 指せる以上、「何を基準に相対化するか」に正しい答えが無く、推測で畳めば
/// **目録のパスが実在しない場所を指す**ことになるためである。決定的な出力が
/// 欲しければ、kiri を相対パスで呼ぶ
#[derive(Debug, Serialize)]
pub struct Manifest {
    /// 契約の版。結果 JSON と同じ `SCHEMA_VERSION` を名乗る
    pub schema_version: u32,
    pub kiri_version: &'static str,
    /// convert / resize / rotate / cutout では必ず 1 要素。batch では
    /// **成功した項目 1 件につき 1 要素**（失敗分は載らず `MANIFEST_PARTIAL` が出る）
    pub items: Vec<ManifestItem>,
}

#[derive(Debug, Serialize)]
pub struct ManifestItem {
    pub input: String,
    /// 結果 JSON の `outputs[]` と同じ形・同じ順序。
    ///
    /// **JSON のまま（欄の並びを保って）持つ。** batch の `--state` で飛ばした
    /// 項目は、前回の `outputs[]` を記録から写すため
    pub outputs: OrderedJson,
}

/// `kiri schema` が返す契約そのもの。
///
/// 使い方の文書は README と `docs/commands/` に 4,000 行近くあり、エージェントの
/// 文脈に丸ごと載せられる長さではない（README を薄くしても、散っただけで減らない）。
/// **オプションの綴りと既定値、code の意味、exit code だけを機械可読で配る。**
/// 中身はすべて実装（clap のパーサと 2 つのカタログ）から組み立てるので、
/// 手で書いた表のように実装から離れることがない。
#[derive(Debug, Serialize)]
pub struct SchemaReport {
    pub schema_version: u32,
    pub kiri_version: &'static str,
    /// この build が `--segment` を走らせられるか（feature `segment` の有無）。
    ///
    /// **契約を 1 回引けば分かるようにする。** ここが無いと、エージェントは
    /// `--segment isnet` を渡して `SEGMENT_UNAVAILABLE` を踏むか、
    /// `kiri model list` をもう 1 度呼ぶまで判断できない。`commands[]` には
    /// `--segment` の綴りが feature の有無によらず並ぶので、**綴りが載って
    /// いることは走らせられることを意味しない**
    pub segment_available: bool,
    /// この返答がどこまでを含むか。**一部だけを返したことを本文で名乗る。**
    /// 名乗らないと、絞った返答の `commands[]` を「kiri のコマンドはこれで全部」と読まれる
    pub scope: SchemaScope,
    pub exit_codes: Vec<ExitCodeEntry>,
    /// `--summary` では載せない（以下 `None` の項目も同じ）。**空の配列にしない**——
    /// 空だと「この code は 1 つも無い」と読める
    #[serde(skip_serializing_if = "Option::is_none")]
    pub errors: Option<Vec<ErrorCodeEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnings: Option<Vec<WarningCodeEntry>>,
    /// 結果の値をどう読むか。しきい値と `null` の意味を配る
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<FieldEntry>>,
    /// `kiri lint` が見る条件の一覧。**`lint::Check::ALL` から組む。**
    ///
    /// `checks[].name` の綴りをエージェントが日本語の散文から抜き直さずに
    /// 済ませるために要る（`--fail-on` の指標が `accepts` で配られているのと
    /// 同じ役目である）。並びは `checks[]` に出る順そのもので決定的。
    ///
    /// **条件そのものは `profiles[]` が配る。** ここにあるのは「kiri が見る
    /// 項目の一覧」で、どの規格がどれを規定するかとは別である——規定の無い
    /// 条件は `checks[]` に 1 行も出ない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lint_checks: Option<Vec<LintCheckEntry>>,
    /// `--profile` / `kiri lint` が見る規格の表。**実装の定数から組む。**
    ///
    /// 並びは `profile::ALL` の順で決定的。ここが無いと、不合格の根拠
    /// （どの条件に触れたのか、その条件はどこの規定なのか）を利用者が
    /// 辿れる場所が kiri の外に 1 つも無い
    pub profiles: Vec<ProfileEntry>,
    /// `kiri compose --profile` が見る規格の表。**`compose::profile::ALL` から組む。**
    ///
    /// `profiles[]` と分けて配る。あちらは cutout / lint の表で、混ぜると
    /// `cutout --profile note` が書けるように読める（`compose::profile` の doc）。
    /// `--summary` でも載せる——規格の表は入口で引くものである（`profiles` と同じ）
    pub compose_profiles: &'static [crate::compose::profile::ComposeProfile],
    /// どのサブコマンドでも受けるオプション。**コマンド側には重複させない。**
    /// clap のグローバル引数はサブコマンドの引数一覧に現れないので、
    /// 素直に組むと schema から丸ごと落ちる
    pub global_options: Vec<ArgEntry>,
    pub commands: Vec<CommandEntry>,
    /// `kiri compose` の spec に書けるキー。**実装の表から組む。**
    ///
    /// `commands[]` は `--output` のような CLI の引数しか配れない。compose の
    /// 本体は spec のほうにあり、ここが無いと**エージェントは spec の形を
    /// 推測で書く**ことになる——未知のキーは `SPEC_UNKNOWN_FIELD` で断られるので、
    /// 推測が外れたことは分かるが、何が正しいかは分からない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compose_spec: Option<Vec<ComposeSpecEntry>>,
}

/// `kiri schema` の返答が含む範囲。何も指定しなければ全体である
#[derive(Debug, Serialize)]
pub struct SchemaScope {
    /// 絞り込んだコマンド。`null` なら全コマンド
    pub command: Option<String>,
    /// 長い説明（`options[].detail` / `fields[].notes`）を落としたか
    pub brief: bool,
    /// 入口だけを返したか
    pub summary: bool,
}

/// compose の spec の 1 階層。
#[derive(Debug, Serialize)]
pub struct ComposeSpecEntry {
    /// 階層の名前。`spec` が最上位、`layers[type=text]` のように条件を含む
    pub at: &'static str,
    /// そこに書けるキー。**並びは実装の表の順で決定的**
    pub keys: Vec<&'static str>,
    pub summary: &'static str,
}

/// `kiri lint` が見る条件 1 つ。
#[derive(Debug, Serialize)]
pub struct LintCheckEntry {
    /// `checks[].name` に出る綴り。**`checks[]` の中で一意である**
    pub name: &'static str,
    /// 画素を読まないと測れない条件か。
    ///
    /// **真なら AVIF では必ず `skipped` になる**（kiri は AVIF をデコード
    /// できない）。渡す前にどの項目が飛ぶかを予測できるので、構図まで見たい
    /// 呼び出し側は JPEG / PNG / WebP を選び直せる
    pub needs_pixels: bool,
}

/// 1 つのプリセット。**`profile::ALL` をそのまま機械可読にしたものである。**
///
/// 散文（`summary`）と出典（`source`）を除いて、中身は全部 `rules` の側にある。
/// 「長辺 500px 以上」のような条件を散文でだけ配ると、受け手はそれを正規表現で
/// 読むか、自分で書き写すことになる——**書き写した表は必ず実装から離れる**という、
/// `kiri schema` そのものが避けている失敗をここで作ることになる。
#[derive(Debug, Serialize)]
pub struct ProfileEntry {
    pub name: &'static str,
    /// kiri がこの規格を写し取った時点。結果 JSON の `settings.profile.revision`
    /// と同じ値で、呼び出し側はこれで鮮度を判断する
    pub revision: &'static str,
    pub summary: &'static str,
    /// この表が主張する規格の根拠。モール規格なら一次情報の URL、
    /// kiri 自身の定義ならそう名乗る文字列
    pub source: &'static str,
    pub rules: ProfileRules,
}

/// **触れたら不合格**になる条件。`null` は「規定なし」で、検査もしない。
///
/// `null` と 0 を混ぜないのがここの要点である。`longest_side_min` の 0 は
/// 「どんなに小さくても通る」という条件であり、「下限の規定が無い」とは別の
/// ことを言っている——受け手が両者を区別できないと、規定の無い項目に対して
/// 検査を書いてしまう。
#[derive(Debug, Serialize)]
pub struct ProfileRules {
    pub longest_side_min: Option<u32>,
    pub longest_side_max: Option<u32>,
    /// 総画素数の上限。**長辺の上限とは別の条件である**——長辺 20000px まで
    /// 許して 25MP で頭を打つ規格なら、20000x2000 は長辺を満たしたまま
    /// ここで落ちる。いまの shopify では長辺の上限（5000）から出る
    /// 25,000,000 がこの値と一致するので、**単独では落ちない**
    pub max_pixels: Option<u64>,
    pub square: bool,
    /// 要求される背景色。綴りは `background.rgb` と同じ `[r, g, b]` にしてある
    /// ——`"#FFFFFF"` で配ると、受け手は結果の側と突き合わせる前に綴りを
    /// 変換することになる
    pub background: Option<[u8; 3]>,
    pub fill_ratio_min: Option<f64>,
    /// ファイルサイズの上限。**これ以下が合格**である（「未満」で書かれた規格は
    /// 1 バイト引いた値がここに入る）
    pub max_bytes: Option<u64>,
    /// 許される出力形式。**空なら規定なし。** 綴りは `outputs[].format` と
    /// 同じ（"jpeg" / "png" / "webp" / "avif"）にしてあるので、書いたものが許容の中に
    /// あるかを綴りの変換なしに突き合わせられる。
    ///
    /// **kiri が書けない形式は並べない。** 規格が TIFF を許していても、
    /// 「この形式なら通る」と言った先に kiri の出口が無ければ案内にならない
    pub formats: Vec<&'static str>,
    pub alpha_allowed: bool,
    pub srgb_required: bool,
}

#[derive(Debug, Serialize)]
pub struct ExitCodeEntry {
    pub code: i32,
    pub meaning: &'static str,
}

#[derive(Debug, Serialize)]
pub struct ErrorCodeEntry {
    pub code: ErrorCode,
    /// この失敗で返る exit code。code から一意に決まる
    pub exit_code: i32,
    pub summary: &'static str,
}

#[derive(Debug, Serialize)]
pub struct WarningCodeEntry {
    pub code: WarningCode,
    pub summary: &'static str,
    /// 出たら何を試すか。**無ければキーごと消える**——直すものが無い警告である
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remedy: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct CommandEntry {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// 位置引数。並び順は指定する順序と同じ。`--summary` では載せない
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Vec<ArgEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<ArgEntry>>,
}

#[derive(Debug, Serialize)]
pub struct ArgEntry {
    /// 位置引数なら名前、オプションなら `--long` の形
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short: Option<String>,
    pub required: bool,
    /// 値を取るか。false ならフラグ
    pub takes_value: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_name: Option<String>,
    /// 既定値。**「未指定」と「明示」を区別する項目は null になる。**
    /// キーごと消さないのは、null と「既定値が無い」を同じ形にしないため
    pub default: Option<String>,
    /// 受け付ける値が決まっている項目の選択肢（`--format` など）。
    ///
    /// **綴りを外すと exit 2 で落ちる。** `--json` なら hint が候補を挙げるが、
    /// それは呼んで失敗した後のことなので、呼ぶ前に選択肢を知れる必要がある。
    /// 自由な値を取る項目ではキーごと消える。空配列を返すと「選択肢が無い」と
    /// 読めてしまうため
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepts: Option<Vec<String>>,
    /// 複数回指定できるか（`--fg-seed` など）
    pub repeatable: bool,
    /// どのサブコマンドでも受けるか（`--json`）
    pub global: bool,
    pub summary: String,
    /// 長い説明。**指定の前に知っていないと選びようがないこと**が書いてある
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// 結果 JSON の 1 項目の読み方。
///
/// **警告はしきい値を越えたときにしか出ない。** 越えていない値が良いのか悪いのかは、
/// しきい値を知らなければ判断できず、そこを知るために README を読ませるのでは
/// `kiri schema` が契約を配る意味が半分しか果たせない。
///
/// 数値（`warns` / `gates` のしきい値）は実装の定数から組み立てる。散文
/// （`summary` / `null_means` / `notes`）は手で書く。**最も動きやすいものを
/// 最も強く守る**という分け方で、較正のたびに動く数値は書き写す余地を残さない。
#[derive(Debug, Serialize)]
pub struct FieldEntry {
    /// 結果 JSON での位置。`mask.halo_ratio` のようにドットで辿る
    pub path: &'static str,
    /// この項目が現れるコマンド。`info` で取れない値を待たせないため
    pub appears_in: Vec<&'static str>,
    /// 値の種類。**語彙はこの一覧がすべてである**——`ratio` / `delta_e` /
    /// `gradient` / `px` / `px_at_1000` / `deg` / `deg_or_auto` / `ms` / `count` /
    /// `quality` / `gain` / `stops` / `factor` / `luma` / `db` / `bool` / `enum` / `path` /
    /// `text` / `list` / `normalized_bbox`。
    ///
    /// `factor` は**1 を超えるのが普通の比**である（`quality.jpeg_blocking` は境と
    /// 中の段差の比、`quality.output_scale` は中身の倍率）。`gain` と分けるのは、
    /// 画素へ掛ける量ではなく測った比だからである
    ///
    /// `db` は**低域の強さに対するデシベル**である（`quality.high_band_db`）。0 以下が
    /// 普通で、小さいほど高域が空である
    ///
    /// `luma` は**sRGB の符号値の上の輝度の差（0〜255）**である
    /// （`quality.jpeg_blocking_step`）。`delta_e` と分けるのは、色差ではなく
    /// 明るさの段差だからである
    ///
    /// `gain` は**線形 RGB へ掛ける倍率**である（`color.gain`）。`ratio` と
    /// 分けるのは値域が違うためで、1 を超える値が正常なものを 0-1 の割合と
    /// 同じ綴りにすると、受け手は 1.02 を 102% として読む
    ///
    /// `stops` は**2 の対数で数えた露出の段**である（`color.exposure_stops`）。
    /// `gain` と分けるのは、0 の意味が逆（`gain` の 1 が `stops` の 0）で、
    /// 負値が正常だからである
    ///
    /// `text` は**決まった選択肢を持たない文字列**である（`compliance.fail_on`）。
    /// `enum` と分けるのは、受け手が値を照合してよいかどうかがここで変わるため
    ///
    /// `deg_or_auto` は**数値か `"auto"` の union**である（`settings.rotate`）。
    /// `deg` と分けるのは、受け手が `as_f64()` で読んでよいかがここで変わるため
    ///
    /// schema はこれをそのまま配るので、綴りも契約である。増やすときはここと
    /// `every_published_unit_is_in_the_known_vocabulary` の両方を直す。
    /// 一覧を実態から外したまま放置すると、受け手は `unit` で分岐できなくなる
    pub unit: &'static str,
    pub nullable: bool,
    /// `null` が何を意味するか。**0 と混同させないために要る。**
    /// 0 と報告すると「縁が残っていない」という良い結果に見えてしまう
    #[serde(skip_serializing_if = "Option::is_none")]
    pub null_means: Option<&'static str>,
    /// 越えると出る警告。**単一のしきい値で決まるものだけを載せる。**
    /// 複合条件のものを載せると `threshold` が嘘になるので `notes` へ回す
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warns: Vec<FieldThreshold>,
    /// `subject.confidence` が `high` になるための条件（3 つすべての AND）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gates: Option<FieldGate>,
    pub summary: &'static str,
    /// しきい値では表せない読み方。複合条件の警告もここで述べる
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct FieldThreshold {
    pub code: WarningCode,
    /// `lt` / `lte` / `gt` / `gte`。値がこの関係を満たすと警告が出る
    pub operator: &'static str,
    pub threshold: f64,
}

#[derive(Debug, Serialize)]
pub struct FieldGate {
    /// 満たしたときに到達しうる信頼度
    pub confidence: &'static str,
    pub operator: &'static str,
    pub threshold: f64,
}
