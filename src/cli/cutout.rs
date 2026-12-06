//! `kiri cutout` と `kiri batch` の引数。
//!
//! 長い説明の文面は `help.rs` に分けてある。

use std::path::PathBuf;

use clap::Args;

use crate::batch::SetPlacement;
use crate::color::normalize::NormalizeMode;
use crate::compliance::FailOn;
use crate::cutout::background::DEFAULT_BORDER;
use crate::cutout::edge_repair::EdgeRepairMode;
use crate::cutout::{BackgroundModel, Matting, OptimizeFixed};
use crate::preview::DEFAULT_PANEL;
use crate::profile::{ExplicitOptions, Profile};
use crate::transform::reflect::ReflectMode;
use crate::transform::shadow::ShadowMode;

use super::help::{
    alpha_trimap_help, alpha_trimap_long_help, cutout_rotate_long_help, edge_repair_long_help,
    edge_threshold_help, edge_threshold_long_help, exposure_long_help, fail_on_long_help,
    mask_help, mask_long_help, optimize_long_help, polygon_long_help, profile_long_help,
    reflect_long_help, shadow_long_help, trimap_help, trimap_long_help, white_balance_long_help,
};
use super::options::{ColorOpts, MANIFEST_HELP, OutputOpts, SegmentOpts};
use super::parse::{
    Polygon, RotateArg, RotateParser, non_negative, parse_bbox, parse_fail_on, parse_hex_color,
    parse_offset, parse_point, parse_polygon, parse_size, profile_parser, reflect_gap_px,
    reflect_height_px, shadow_blur_px, smooth_contour_px, unit_interval,
};

/// `batch --dry-run` の長いヘルプ。
///
/// **`batch` は `--preview` も `--debug-mask` も受けない**（数百点で画像を吐けば
/// 無駄な I/O になるため、救済の道具は `cutout` 側にある）。共通の文面を使うと、
/// この 2 つについての 2 段落がそのまま嘘になる。
const BATCH_DRY_RUN_HELP: &str = "1 件も書き出さずに全項目の結果だけ返す。成果物は 1 バイトも変わらない。\n\
     エンコードまでは実際に行うので、outputs[].bytes は見積もりではなく実測値である。\n\
     上書き検査はしない（書かないので壊しようがない）。ただし本番実行に --force が\
     要る項目は DRY_RUN_OUTPUT_EXISTS で知らせる。\n\
     数百点の spec を本番へ流す前に、警告の出る項目だけを洗い出せる";

const BATCH_STATE_HELP: &str = "項目ごとの記録を置くファイル（JSON Lines）。無ければ作る。\n\
     項目を書き終えるたびに 1 行足すので、途中で止まった実行も、同じ --state を付けて\
     流し直せば続きから再開する。\n\
     入力画像（と trimap などの指示の画像・モデル）の中身、defaults を重ねた後の設定、\
     出力先、kiri の版、set の目標と色の基準が前回と同じで、前回書いたファイルが\
     残っている項目は処理せず、前回の結果を results[] に返す（skipped: true）。\n\
     前回この記録の下で書き終えた出力先は --force が無くても上書きする。\n\
     set.align の目標を中央値で決める spec では、1 枚の差し替えで目標が動けば\
     セット全体がやり直しになる（揃えを保つため）";

/// `--seal` の上限。
///
/// 半径 N の測地的オープニングは走査量が N に比例し、1MP で `--seal 400` は
/// 1.5 秒かかる。塞ぐ対象は輪郭の破れ（数 px）なので、二桁の値に意味は無い。
pub const MAX_SEAL: u32 = 8;

/// `--cleanup` の上限。
///
/// 長辺 1000px 換算の半径なので、64 は面積 16,641px²（20MP なら 54 万px²）に
/// あたる。これを超えると商品そのものが「孤立ノイズ」になり、消す道具ではなく
/// 全消しの道具になる。上限を置くのは意味の話だけでなく、`2 * radius + 1` が
/// `u32::MAX` 付近で溢れるのを入口で断つためでもある。
pub const MAX_CLEANUP: u32 = 64;

/// 利用者が明示した項目を clap の `ValueSource` から読む。
///
/// **`main.rs` には置かない。** 置くと binary の中に閉じて単体テストから
/// 触れなくなり、**綴りを外しても誰も気づかない**——`value_source` は知らない
/// id に対して `None` を返すだけなので、`fill_ratio` を `fill-ratio` と書いた
/// 日から「明示しても profile が勝つ」が静かに始まる。引数の綴りを知って
/// いるのはここ（`CutoutArgs` の定義がある場所）なので、読み取りもここに置く。
///
/// **`OutputOpts` は `#[command(flatten)]` なので同じ `ArgMatches` にいる。**
/// `--format` などを親の `matches` から引くと、どの実行でも `None` になる。
pub fn explicit_options(matches: &clap::ArgMatches) -> ExplicitOptions {
    let said = |id: &str| matches.value_source(id) == Some(clap::parser::ValueSource::CommandLine);
    ExplicitOptions {
        canvas: said("canvas"),
        fill_ratio: said("fill_ratio"),
        format: said("format"),
        background: said("background"),
        flatten: said("flatten"),
        max_bytes: said("max_bytes"),
        quality: said("quality"),
    }
}

#[derive(Args, Debug, Clone)]
pub struct CutoutArgs {
    /// 入力画像（JPEG / PNG / WebP）
    pub input: PathBuf,

    /// 切り抜く範囲 x1,y1,x2,y2（左上原点）。この外側は無条件に背景とする
    ///
    /// 未指定なら全自動で判定する
    #[arg(long, value_parser = parse_bbox, allow_hyphen_values = false)]
    pub bbox: Option<[f64; 4]>,

    /// --bbox / --fg-seed / --fg-polygon / --bg-polygon の座標を 0.0-1.0 の正規化座標として解釈する
    #[arg(long)]
    pub normalized: bool,

    /// 「ここは必ず前景」と指定する座標 x,y。複数回指定できる
    #[arg(long = "fg-seed", value_parser = parse_point)]
    pub fg_seed: Vec<[f64; 2]>,

    /// 確定前景・確定背景・不明を輝度で表したグレー画像
    ///
    /// ヘルプの文言は `trimap_help` がしきい値の定数から組む
    #[arg(
        long,
        value_name = "PATH",
        help = trimap_help(),
        long_help = trimap_long_help()
    )]
    pub trimap: Option<PathBuf>,

    /// 切り抜き済み画像のアルファを指示として読む
    ///
    /// ヘルプの文言は `alpha_trimap_help` がしきい値の定数から組む
    #[arg(
        long = "alpha-trimap",
        value_name = "PATH",
        help = alpha_trimap_help(),
        long_help = alpha_trimap_long_help()
    )]
    pub alpha_trimap: Option<PathBuf>,

    /// 明るい画素を確定前景にするマスク画像
    ///
    /// ヘルプの文言は `mask_help` がしきい値の定数から組む
    #[arg(
        long,
        value_name = "PATH",
        help = mask_help("確定前景"),
        long_help = mask_long_help("確定前景")
    )]
    pub fg_mask: Option<PathBuf>,

    /// 明るい画素を確定背景にするマスク画像
    #[arg(
        long,
        value_name = "PATH",
        help = mask_help("確定背景"),
        long_help = mask_long_help("確定背景")
    )]
    pub bg_mask: Option<PathBuf>,

    /// 内部を確定前景にする多角形 x1,y1,x2,y2,...（3 点以上）。複数回指定できる
    #[arg(
        long = "fg-polygon",
        value_parser = parse_polygon,
        long_help = polygon_long_help("確定前景")
    )]
    pub fg_polygon: Vec<Polygon>,

    /// 内部を確定背景にする多角形 x1,y1,x2,y2,...（3 点以上）。複数回指定できる
    #[arg(
        long = "bg-polygon",
        value_parser = parse_polygon,
        long_help = polygon_long_help("確定背景")
    )]
    pub bg_polygon: Vec<Polygon>,

    /// 背景色との色差(ΔE)の許容量。大きいほど広く背景として飲み込む
    #[arg(long, default_value_t = 12.0, value_parser = non_negative)]
    pub tolerance: f64,

    /// 背景色推定に使う外周の幅(px)
    #[arg(long, default_value_t = DEFAULT_BORDER)]
    pub border: u32,

    /// 孤立ノイズ除去の半径(px)。長辺 1000px 換算で指定し、面積
    /// (2n+1)² × (長辺/1000)² 未満の連結成分を消す。0 で無効（上限 64）
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(0..=i64::from(MAX_CLEANUP)))]
    pub cleanup: u32,

    /// 境界の階調を色から決められなかった箇所で使うフェザリング半径(px)。0 で無効（--no-refine では境界全体に掛かる）
    #[arg(long, default_value_t = 1)]
    pub feather: u32,

    /// 1px あたりの輝度変化がこの値を超える輪郭でフィルを止める。0 で無効。
    ///
    /// ヘルプの文言は `edge_threshold_help` が既定値の定数から組む。
    /// doc コメントに直書きすると定数と食い違うため、ここには既定値を書かない
    #[arg(
        long,
        value_parser = non_negative,
        help = edge_threshold_help(),
        long_help = edge_threshold_long_help()
    )]
    pub edge_threshold: Option<f64>,

    /// 背景を広げる際に 1px あたりに許す色差(ΔE)。0 で無効
    ///
    /// なだらかな落ち影は越え、淡い商品の輪郭の段差では止まる
    #[arg(long, default_value_t = 2.2, value_parser = non_negative)]
    pub step_tolerance: f64,

    /// 落ち影として消す明度(L*)の落ち込みの上限。0 で無効
    ///
    /// 彩度が背景とほぼ同じで暗いだけの画素に限って適用される
    ///
    /// **実写に写っている影を消す側**であり、影を合成する --shadow とは向きが逆である
    #[arg(long, default_value_t = 35.0, value_parser = non_negative)]
    pub shadow_tolerance: f64,

    /// 切り抜いたアルファから落ち影を合成する（既定 off）。実写の影を消す --shadow-tolerance とは逆で、こちらは足す
    ///
    /// ヘルプの本文は `shadow_long_help` に置く。px@1000 の基準と合成順は、
    /// 指定の前に知っていないと出来上がりを予想できない
    #[arg(
        long,
        value_enum,
        default_value_t = ShadowMode::Off,
        long_help = shadow_long_help()
    )]
    pub shadow: ShadowMode,

    /// 影をずらす量 dx,dy(px、長辺 1000px 換算)。負値は上・左へ。--shadow synth のときだけ効く
    #[arg(
        long,
        value_parser = parse_offset,
        default_value = "0,12",
        allow_hyphen_values = true
    )]
    pub shadow_offset: [f64; 2],

    /// 影のぼかしの σ(px、長辺 1000px 換算)。0 でぼかさない（上限 1000）。--shadow synth のときだけ効く
    #[arg(long, default_value_t = 10.0, value_parser = shadow_blur_px)]
    pub shadow_blur: f64,

    /// 影の色 (例 #000000)。--shadow synth のときだけ効く
    #[arg(long, value_parser = parse_hex_color, default_value = "#000000")]
    pub shadow_color: [u8; 3],

    /// 影の不透明度 (0.0-1.0)。--shadow synth のときだけ効く
    #[arg(long, default_value_t = 0.25, value_parser = unit_interval)]
    pub shadow_opacity: f64,

    /// 切り抜いた商品の鏡像を下に敷く（既定 off）。影と違って画素をそのまま写す
    ///
    /// ヘルプの本文は `reflect_long_help` に置く。影との違いと合成順は、
    /// 指定の前に知っていないと出来上がりを予想できない
    #[arg(
        long,
        value_enum,
        default_value_t = ReflectMode::Off,
        long_help = reflect_long_help()
    )]
    pub reflect: ReflectMode,

    /// 反射の高さ(px、長辺 1000px 換算)。--reflect on のときだけ効く（上限 1000）
    #[arg(long, default_value_t = 150.0, value_parser = reflect_height_px)]
    pub reflect_height: f64,

    /// 反射の不透明度 (0.0-1.0)。商品に接する側の濃さで、足元へ 0 まで薄まる。--reflect on のときだけ効く
    #[arg(long, default_value_t = 0.25, value_parser = unit_interval)]
    pub reflect_opacity: f64,

    /// 商品と反射のあいだに空ける隙間(px、長辺 1000px 換算)。--reflect on のときだけ効く（上限 1000）
    #[arg(long, default_value_t = 0.0, value_parser = reflect_gap_px)]
    pub reflect_gap: f64,

    /// 幅 2N px 以下の隙間を通ってしか外周につながらない背景を前景へ戻す。0 で無効
    ///
    /// 輪郭の小さな破れからの浸水を止める（上限 8）
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(0..=i64::from(MAX_SEAL)))]
    pub seal: u32,

    /// 境界の色かぶり除去を行わない
    #[arg(long)]
    pub no_despill: bool,

    /// 境界のアルファの解き方。guided は射影のアルファを元画像に導かれて均す
    ///
    /// projection は近傍の前景色と背景色を各 1 色とみなし、観測色をその直線へ射影するだけで決める。きれいな素材ではこれが最も正確だが、背景が織り目で散らばる素材では散らばりがそのままアルファの雑音になる。
    ///
    /// guided は同じ射影のアルファを入力に、線形 RGB の元画像を案内としてカラー guided filter を帯に掛ける。均す強さは窓の中の背景の分散から決まるので、きれいな背景ではほぼ恒等になる。
    ///
    /// closed-form は帯だけを未知にした連立方程式として解く。柔らかい輪郭（8px 以上のぼけ、半透明の袋、毛羽）でだけ guided より正確になり、それ以外の素材では guided と同じか悪い。24.5MP で数十秒かかるので、指定したときだけ走る。
    #[arg(long, value_enum, default_value_t = Matting::Guided)]
    pub matting: Matting,

    /// 帯の中の二値輪郭に掛けるメディアンの半径(px)。長辺 1000px 換算。0 で無効（上限 16）
    ///
    /// 変わった画素のうち、色が変化に矛盾するものは元へ戻す。幅 3px のストラップ（商品色）はメディアンで消えても色の門で戻り、織り目の粒（背景色）は戻らない。
    ///
    /// 実際に効いた実寸の半径は結果の settings.smooth_radius_px に出る。長辺 1000px 換算の値なので、20MP では指定値の 5 倍前後になり、48px で頭打ちになる。
    #[arg(long, default_value = "2.0", value_parser = smooth_contour_px)]
    pub smooth_contour: f64,

    /// 帯の中の二値画素を局所の前景色・背景色で塗り直さない
    ///
    /// 塗り直しは mask.rim_contamination とまったく同じ 2 択で、前景なのに背景寄りの画素を背景へ、背景なのに前景寄りの画素を前景へ移す。切り分けのために切れるようにしてある。
    #[arg(long)]
    pub no_reclassify: bool,

    /// 輪郭の警告が名指した区間だけ、境界を解き直す（既定 off）
    ///
    /// ヘルプの本文は `edge_repair_long_help` に置く。何をどこまで変えるかは、
    /// 指定の前に知っていないと結果を読めない
    #[arg(
        long,
        value_enum,
        default_value_t = EdgeRepairMode::Off,
        long_help = edge_repair_long_help()
    )]
    pub edge_repair: EdgeRepairMode,

    /// 背景を 1 色で持つか、照明場 B(x, y) として持つか
    ///
    /// auto は background.uniformity が下限を切ったときだけ field を使う。均一な背景では 1 色のままで、出力は 1 バイトも変わらない。
    ///
    /// flat は常に外周の中央値 1 色で測る。紙や布に照明の勾配が乗った素材では、その勾配を飲むために --tolerance を大きく上げる必要があり、そこまで上げると淡い商品もまるごと飲む。
    ///
    /// field は常に照明場で測る。低周波の照明変動は場が吸うので、--tolerance は織り目や圧縮ノイズの振幅だけを受け持てばよくなる。実際に効いたモデルは settings.background_model に出る。
    #[arg(long, value_enum, default_value_t = BackgroundModel::Auto)]
    pub background_model: BackgroundModel,

    /// 背景を無彩色とみなして白点を正す（既定 off）。auto で背景から推定した対角ゲインを掛ける
    ///
    /// ヘルプの本文は `white_balance_long_help` に置く。**既定 off の理由**と
    /// 断る条件（中性でない背景・白飛び）は、指定の前に知っていないと
    /// 「渡したのに効かない」を読み違える
    #[arg(
        long = "white-balance",
        value_enum,
        default_value_t = NormalizeMode::Off,
        long_help = white_balance_long_help()
    )]
    pub white_balance: NormalizeMode,

    /// 背景をグレーカードとみなして露出を正す（既定 off）。auto で背景を狙いの明度へ運ぶ
    #[arg(
        long,
        value_enum,
        default_value_t = NormalizeMode::Off,
        long_help = exposure_long_help()
    )]
    pub exposure: NormalizeMode,

    /// 境界帯のアルファを画像の色から推定し直さず、マスクの形から作る旧方式に戻す
    ///
    /// 淡い色の商品で新方式が不安定なときの逃げ道
    #[arg(long)]
    pub no_refine: bool,

    /// tolerance / bbox / background-model の組を kiri 自身が総当たりして指標で選ぶ（既定 off）
    ///
    /// ヘルプの本文は `optimize_long_help` が定数から組む。試す数と時間は
    /// 指定の前に知っていないと選びようがない
    #[arg(long, long_help = optimize_long_help())]
    pub optimize: bool,

    /// 既定で切り、致命か品質の警告が出たときだけ --optimize の探索へ昇格して、最後に --edge-repair auto を掛ける（既定 off）
    ///
    /// **警告の出ない画像では何も足さない。** 探索は走らず、成果物は --auto 無しと 1 バイトも違わない。単色背景の速い経路はそのままなので、素材の質が分からないときは常に付けてよい。
    ///
    /// 昇格の条件は --optimize が「きれい」と呼ぶ集合と同じで、既定の切り抜きに NOT_SEPARABLE / FOREGROUND_TOO_SMALL / FOREGROUND_TOO_LARGE / SUBJECT_TOUCHES_EDGE / BBOX_RECOMMENDED / HALO_REMAINS / CONTOUR_ROUGH / RIM_CONTAMINATED のどれかが出たときに探索する。昇格した実行の成果物は（下の、致命の警告が残った場合を除いて）--optimize --edge-repair auto と同じで、既定の 1 回ぶんだけ遅い（24MP で 1 秒ほど）。
    ///
    /// 探索が走ったかは結果の optimize ブロックの有無が、解き直したかは edge_repair.repaired が言う。--tolerance などの明示した値は、昇格しても探索の軸から外れる（--optimize と同じ規約）。
    ///
    /// --tolerance / --bbox / --background-model を 3 つとも明示した実行は昇格しない（探索の軸が残っていない）。
    ///
    /// 探索の結果が既定の 1 回を上回らなかったときは採らず、既定の 1 回を返す（optimize.adopted が false）。致命の警告が残った探索（OPTIMIZE_NO_CLEAN_CANDIDATE）、商品を飲んだ探索、致命は無いがスコアが既定より良くない探索がこれに当たる。--auto は付けないより悪い結果を返さない。
    ///
    /// 探索しても致命の警告が残ったときは、さらにモデル（isnet）へ昇格する。モデルが示した範囲を既定の設定で切り、既定の 1 回より良ければそれを返す（settings.segment は指定値のまま settings.segment_ran が true になり、segment ブロックが現れる。成果物は --segment isnet --edge-repair auto と同じ）。この build に segment 機能が無い・モデルが置いていない・--segment off を明示した・モデルが既に走っている（--segment isnet）ときは昇格しない。モデルが壊れているなどで走らせられなかったときも実行は成功し、既定の 1 回を返す（警告の data.segment_error に code が載る）。どれを返したかは optimize.returned（search / segment / default）が言う。
    ///
    /// --optimize / --edge-repair とは併記できない。どちらも --auto が自分で決める。
    #[arg(long, conflicts_with_all = ["optimize", "edge_repair"])]
    pub auto: bool,

    /// 利用者が明示した軸。**引数ではない**——`main.rs` が clap の
    /// `ValueSource` を見て埋める。
    ///
    /// `--tolerance` は `default_value_t` を持つので、値だけでは「12 を明示した」と
    /// 「既定のまま」を区別できない。既定値を `Option` にして区別する手もあるが、
    /// それをやると `kiri schema` の `default` から 12 が消え、**指定しなくても
    /// 何が効くのかをエージェントが読めなくなる**。表示は変えずに、明示したか
    /// どうかだけを別経路で運ぶ
    #[arg(skip)]
    pub fixed: OptimizeFixed,

    /// `--segment` を利用者が明示したか。**引数ではない**（`fixed` と同じ作り）。
    ///
    /// `--auto` は、探索しても致命の警告が残ったときにモデルへ昇格する。
    /// `--segment off` を**書いた**実行は「モデルを使うな」という指定なので
    /// 昇格しない——既定値の off と区別できなければ、止める手段が無くなる
    #[arg(skip)]
    pub segment_fixed: bool,

    /// 切り抜いた後に時計回りへ回す角度(度)。負値は反時計回り。既定 0（回さない）。auto で subject.level_rotation を適用する
    ///
    /// ヘルプの本文は `cutout_rotate_long_help` に置く。順序（切り抜き →
    /// 回転 → キャンバス → 影）は指定の前に知っていないと結果を読み違える。
    /// `auto` の適用条件と分解能も同じ理由でそちらにある
    ///
    /// **`allow_hyphen_values` は `auto` を足しても要る。** 負値に意味がある
    /// （反時計回り）のは変わっていない
    #[arg(
        long,
        value_name = "DEG|auto",
        default_value = "0",
        allow_hyphen_values = true,
        value_parser = RotateParser,
        long_help = cutout_rotate_long_help()
    )]
    pub rotate: RotateArg,

    /// 規格の複合指定に名前を付けたもの（既定 off）。--canvas / --fill-ratio / --format / --background / --flatten / --max-bytes をまとめて決める
    ///
    /// ヘルプの本文は `profile_long_help` が表から組む。何を決めるかと
    /// 明示指定との勝ち負けは、指定の前に知っていないと結果を読み違える。
    ///
    /// **`convert` / `resize` / `rotate` には足さない。** profile は占有率
    /// （`--fill-ratio` と `--canvas`）を含む複合指定であり、それらのコマンドには
    /// 占有率を実現する手段が無い。受け付けて 6 項目のうち 4 つだけを効かせると、
    /// 「指定したのに効かない」が成果物を見るまで分からない形で残る——`cli.rs`
    /// 全体が避けてきた失敗そのものなので、入口ごと持たせない
    #[arg(
        long,
        value_name = "NAME",
        value_parser = profile_parser(),
        long_help = profile_long_help()
    )]
    pub profile: Option<&'static Profile>,

    /// 利用者が明示した項目。**引数ではない**——`main.rs` が clap の
    /// `ValueSource` を見て埋める。
    ///
    /// `fixed` とまったく同じ事情である。`--fill-ratio` は `default_value_t` を
    /// 持つので、解いた後の値からは「0.85 を明示した」と「既定のまま」を
    /// 区別できない。区別できなければ「明示 > profile」が成立しない——profile が
    /// 求めた 0.86 を既定の 0.85 が常に上書きするか、明示した 0.85 が常に
    /// 黙殺されるかのどちらかになる
    #[arg(skip)]
    pub explicit: ExplicitOptions,

    /// 切り抜いた商品を指定サイズのキャンバス中央に配置する
    ///
    /// 1000x1000 または 1000（正方形）の形式
    #[arg(long, value_parser = parse_size)]
    pub canvas: Option<(u32, u32)>,

    /// 商品がキャンバスの何割を占めるか (0.0-1.0)。--canvas 指定時のみ有効
    ///
    /// 既定の 0.85 は kiri が選んだ値で、規格の主張ではない。規格が求める占有率は --profile の表が持ち、条件と出典は kiri schema の profiles[] が配る
    #[arg(long, default_value_t = 0.85)]
    pub fill_ratio: f64,

    /// セット内でスケールと余白を揃える指定。**引数ではない**——`kiri batch` が
    /// spec の `set` と pass 1 の測りから埋める。
    ///
    /// **CLI からの入口を作らない。** `kiri cutout` は 1 枚を処理する
    /// コマンドで、揃える相手がその中に無い。「セットの代表寸法」を渡せる形に
    /// すると、利用者が自分で全点を測って同じ数を全コマンドへ書き写す運用が
    /// 生まれる——`--fill-ratio` を直接書くのと変わらないうえ、写し間違えても
    /// 誰も気づけない。
    ///
    /// **`fill_ratio` と同じ席を争う。** ここが `Some` の実行では
    /// `--fill-ratio` の値は読まれず、実際に効いた占有率は `canvas.fill_ratio`
    /// が返す（canvas ブロックは効いた値を語る規約）
    #[arg(skip)]
    pub set: Option<SetPlacement>,

    /// 指標がこの条件に触れたら exit 5 で返す。カンマ区切り (例 default,halo_ratio>0.05)
    ///
    /// ヘルプの本文は `fail_on_long_help` が指標と演算子の綴りから組む。
    /// 既定の条件と「測れなかったら落ちる」規約は、指定の前に知っていないと
    /// 返ってきた exit 5 を読み違える
    #[arg(
        long = "fail-on",
        value_name = "SPEC",
        value_parser = parse_fail_on,
        long_help = fail_on_long_help()
    )]
    pub fail_on: Option<FailOn>,

    /// 生成したマスクを書き出す（目視確認用）。形式は拡張子で決まる（png / webp / jpg）
    #[arg(long, value_name = "PATH")]
    pub debug_mask: Option<PathBuf>,

    /// 「元画像 | マスク | 結果」を1枚に並べた検証用画像を書き出す
    ///
    /// 原寸の出力は視覚モデルに渡せないため、AI に結果を見せて調整させるにはこれを使う
    #[arg(long, value_name = "PATH")]
    pub preview: Option<PathBuf>,

    /// --preview のパネル1枚あたりの長辺(px)。32-4096。
    ///
    /// 範囲を文面に書くのは、**clap の `range` が外から読めない**ためである。
    /// `kiri schema` は値の候補を返せるが範囲は返せず、外した値は exit 2
    /// （`--json` なら `INVALID_ARGUMENT_VALUE`）になる。ヘルプに書いておけば `summary` として schema に乗る
    #[arg(long, default_value_t = DEFAULT_PANEL, value_parser = clap::value_parser!(u32).range(32..=4096))]
    pub preview_size: u32,

    /// --preview の元画像パネルに 0.1 刻みの座標グリッドを重ねない
    ///
    /// グリッドは --bbox --normalized の値を読み取るためにある
    #[arg(long)]
    pub no_preview_grid: bool,

    #[command(flatten)]
    pub segment: SegmentOpts,

    #[command(flatten)]
    pub color: ColorOpts,

    #[command(flatten)]
    pub out: OutputOpts,
}

#[derive(Args, Debug)]
pub struct BatchArgs {
    /// 処理内容を記した JSON ファイル
    pub spec: PathBuf,

    /// 仕様ファイル中の相対パスを解決する基準ディレクトリ
    ///
    /// 既定では仕様ファイルのある場所
    #[arg(long, value_name = "DIR")]
    pub base_dir: Option<PathBuf>,

    /// 同時に処理する画像の枚数。0 で CPU 数に合わせる
    ///
    /// スレッド数ではなく枚数である。1 枚の切り抜きの中でも、画素ごとに独立な段は並列に走るので、--jobs 1 は「1 枚ずつ・全コアで」という意味になる。メモリは 1 枚ぶん × この枚数で決まるので、足りない環境ではこれを下げること
    #[arg(long, default_value_t = 0)]
    pub jobs: usize,

    /// 出力先が既に存在する場合に上書きする
    #[arg(long)]
    pub force: bool,

    /// 書いたものを列挙する JSON の出力先
    ///
    /// 実行全体で 1 つ。成功した項目だけが載り、失敗した項目があれば
    /// MANIFEST_PARTIAL が出る
    #[arg(long, value_name = "PATH", long_help = MANIFEST_HELP)]
    pub manifest: Option<PathBuf>,

    /// 1 件も書き出さずに全項目の結果だけ返す
    #[arg(long, long_help = BATCH_DRY_RUN_HELP)]
    pub dry_run: bool,

    /// 項目ごとの記録を置くファイル。入力と設定が前回から変わっていない項目を飛ばす
    #[arg(long, value_name = "PATH", long_help = BATCH_STATE_HELP)]
    pub state: Option<PathBuf>,
}
