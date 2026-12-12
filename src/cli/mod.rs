//! CLI の引数定義。
//!
//! AI エージェントが `--help` だけで正しく使えることを重視し、既定値と単位を
//! すべて明示する。曖昧な省略記法は導入しない。

pub mod arg_error;
mod compose;
mod cutout;
mod help;
mod lint;
mod options;
mod parse;

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::cutout::BackgroundModel;
use crate::cutout::background::DEFAULT_BORDER;
use crate::transform::FitMode;

pub use compose::ComposeArgs;
pub use cutout::{BatchArgs, CutoutArgs, MAX_CLEANUP, MAX_SEAL, explicit_options};
pub use lint::LintArgs;
pub use options::{ColorOpts, OutputOpts, SegmentOpts, parse_derive};
pub use parse::{
    MAX_SMOOTH_CONTOUR, Polygon, REFLECT_GAP_MAX, REFLECT_HEIGHT_MAX, ROTATE_AUTO, RotateArg,
    SHADOW_BLUR_MAX, finite, non_negative, parse_bbox, parse_fail_on, parse_free_margin,
    parse_hex_color, parse_max_bytes, parse_offset, parse_point, parse_polygon, parse_rect,
    parse_rotate, parse_size, reflect_gap_px, reflect_height_px, shadow_blur_px, smooth_contour_px,
    unit_interval,
};

#[derive(Parser, Debug)]
#[command(
    name = "kiri",
    version,
    about = "EC商品画像のための切り抜き・変換CLI",
    long_about = "単色背景のEC商品画像を対象に、背景透過の切り抜き・リサイズ・回転・\
                  キャンバス配置・Web配信形式への変換を行う。--json を付けると結果を\
                  機械可読な JSON で stdout に出力し、ログは stderr に分離する。\
                  オプションと code の一覧は kiri schema が返す。"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,

    /// 結果を JSON で stdout に出力する（ログは stderr に分離される）
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// 画像の寸法・EXIF・背景色推定を出力する
    Info(InfoArgs),
    /// 画像形式を変換する
    Convert(ConvertArgs),
    /// 画像をリサイズする
    Resize(ResizeArgs),
    /// 画像を回転する
    Rotate(RotateArgs),
    /// 矩形を切り出し、寸法を合わせて書く（透過は市松模様の上にも重ねられる）
    Crop(CropArgs),
    /// 切り抜きの結果を正解アルファと突き合わせ、欠けと漏れを測る
    Compare(CompareArgs),
    /// 背景を透過して商品を切り抜く
    //
    // **箱に入れているのは大きさのためである。** `CutoutArgs` は他のサブコマンドの
    // 4 倍あり、直に持つと enum 全体がその大きさになる。doc コメントではなく
    // 通常のコメントで書くのは、clap が doc コメントを `--help` の本文として
    // そのまま配るためである——実装の都合を利用者へ見せる場所ではない
    Cutout(Box<CutoutArgs>),
    /// 仕様ファイルに従って複数の画像を一括処理する
    Batch(BatchArgs),

    /// 切り抜いた素材と文字を spec から 1 枚へ組む
    ///
    /// **組版器ではなく合成器である。** どこに何を置くかは spec が決め、kiri は
    /// 置いて測って言う。収まらない文字を縮めることも、長い行を折り返すことも
    /// しない——どちらも spec に書いた指定が黙って消える向きの親切である。
    /// 組んだ結果の実測は layers[] に出る（置かれた矩形・行ごとの幅・はみ出し・
    /// コントラスト比・subject との重なり）
    Compose(ComposeArgs),

    /// 既にある画像が --profile の規格を満たすか検査する
    ///
    /// **何も書かない。** 満たしていなければ終了コード 5 で、内訳は checks[] に
    /// 出る（評価したものが全部、pass も）。書く側は cutout --profile が受け持つ
    //
    // **`Box` に入れない。** `Cutout` を箱に入れているのは他のサブコマンドの
    // 4 倍という大きさのためで、`LintArgs` は 6 つしか持たない
    Lint(LintArgs),

    /// セグメンテーションモデルの素性と置き場所を扱う
    ///
    /// **kiri はネットワークを触らない。** 取得は利用者の操作で、ここは
    /// 「どこに何を置けばよいか」と「置いたものは正しいか」だけを答える
    #[command(subcommand_required = true, arg_required_else_help = true)]
    Model(ModelArgs),

    /// オプションと code の一覧（契約）を出力する
    ///
    /// **エージェントはまずこれを読む。** README を読み込まずに、呼び方と
    /// 返ってきた code の意味を引ける。全体は大きいので、入口は
    /// `--summary`、続きは `kiri schema <command> --brief` で引く
    Schema(SchemaArgs),
}

/// `kiri schema` に渡せるコマンド名。**`Command` の綴りと同じでなければならない。**
///
/// clap に候補として持たせるために定数で置く（`PROFILE_NAMES` と同じ事情）。
/// `Command` に足してここを忘れた日は、`schema_accepts_every_command_name` が落ちる
pub const SCHEMA_COMMANDS: &[&str] = &[
    "info", "convert", "resize", "rotate", "crop", "compare", "cutout", "batch", "compose", "lint",
    "model", "schema",
];

/// `kiri schema` の引数。
///
/// **何も付けなければ契約の全体を返す。** 全体は 220KB あり、エージェントの
/// 文脈に載せると数万トークンを占める。呼ぶ前に要るのは使うコマンドの分だけ
/// なので、そこまで絞る入口を用意する
#[derive(Args, Debug)]
pub struct SchemaArgs {
    /// このコマンドの分だけ返す。commands[] と fields[] をこのコマンドのものに絞り、compose_spec は compose、lint_checks は lint のときだけ載せる。
    /// exit code・エラー・警告・規格は絞らない
    #[arg(
        value_name = "COMMAND",
        value_parser = clap::builder::PossibleValuesParser::new(SCHEMA_COMMANDS),
        conflicts_with = "summary"
    )]
    pub command: Option<String>,

    /// 長い説明を落とす（options[].detail と fields[].notes）。綴り・既定値・候補・しきい値は残る
    #[arg(long)]
    pub brief: bool,

    /// 入口だけ返す。コマンドの名前と説明、exit code、規格、全コマンド共通のオプションに限り、各コマンドのオプション・エラー・警告・値の読み方は載せない
    #[arg(long)]
    pub summary: bool,
}

#[derive(Args, Debug)]
pub struct ModelArgs {
    #[command(subcommand)]
    pub command: ModelCommand,
}

#[derive(Subcommand, Debug)]
pub enum ModelCommand {
    /// 既知のモデルの名前・URL・ダイジェスト・想定パス・ライセンスを出す
    ///
    /// 置いてあれば present: true になり、ダイジェストを突き合わせた結果が
    /// verified に出る（176MB を舐めるので数百 ms かかる）。置いていなければ
    /// hint が curl の 1 行を返す
    List,
}

#[derive(Args, Debug)]
pub struct InfoArgs {
    /// 入力画像（JPEG / PNG / WebP）
    pub input: PathBuf,

    /// 背景色推定に使う外周の幅(px)
    #[arg(long, default_value_t = DEFAULT_BORDER)]
    pub border: u32,

    /// 背景を 1 色で持つか、照明場 B(x, y) として持つか
    ///
    /// auto は background.uniformity が下限を切ったときだけ field を使う。flat は常に外周の中央値 1 色で測る。field は常に照明場で測る。
    ///
    /// info では「この画像なら cutout がどちらを使うか」を先に答えるために効く。指定したモデルは background.model と、cutout では settings.background_model にも出る。
    #[arg(long, value_enum, default_value_t = BackgroundModel::Auto)]
    pub background_model: BackgroundModel,

    #[command(flatten)]
    pub segment: SegmentOpts,

    #[command(flatten)]
    pub color: ColorOpts,
}

#[derive(Args, Debug)]
pub struct ConvertArgs {
    /// 入力画像（JPEG / PNG / WebP）
    pub input: PathBuf,

    #[command(flatten)]
    pub color: ColorOpts,

    #[command(flatten)]
    pub out: OutputOpts,
}

#[derive(Args, Debug)]
pub struct ResizeArgs {
    /// 入力画像（JPEG / PNG / WebP）
    pub input: PathBuf,

    /// 出力の幅(px)。height と併せて枠を指定する
    #[arg(long)]
    pub width: Option<u32>,

    /// 出力の高さ(px)。width と併せて枠を指定する
    #[arg(long)]
    pub height: Option<u32>,

    /// 枠への当てはめ方。width か height の一方だけを指定した場合は無視される
    #[arg(long, value_enum, default_value_t = FitMode::Contain)]
    pub fit: FitMode,

    /// 元画像より大きくすることを許す（画質は劣化する）
    #[arg(long)]
    pub allow_upscale: bool,

    #[command(flatten)]
    pub color: ColorOpts,

    #[command(flatten)]
    pub out: OutputOpts,
}

#[derive(Args, Debug)]
pub struct RotateArgs {
    /// 入力画像（JPEG / PNG / WebP）
    pub input: PathBuf,

    /// 時計回りに回す角度(度)。負値は反時計回り。
    ///
    /// ヘルプの本文は `angle_long_help` に置く。90 度単位が無劣化である
    /// ことと余白の扱いは、指定の前に知っていないと選びようがない
    #[arg(
        long,
        allow_hyphen_values = true,
        value_parser = finite,
        long_help = angle_long_help()
    )]
    pub angle: f64,

    #[command(flatten)]
    pub color: ColorOpts,

    #[command(flatten)]
    pub out: OutputOpts,
}

#[derive(Args, Debug)]
pub struct CropArgs {
    /// 入力画像（JPEG / PNG / WebP）
    pub input: PathBuf,

    /// 切り出す矩形 x1,y1,x2,y2（画素、両端を含む。EXIF の向きを適用した後の座標）。省くと画像全体。画像からはみ出す矩形は詰めずに断る
    #[arg(long, value_parser = parse_rect, value_name = "X1,Y1,X2,Y2")]
    pub rect: Option<[u32; 4]>,

    /// 切り出した後の幅(px)。height と併せて枠を指定する
    #[arg(long)]
    pub width: Option<u32>,

    /// 切り出した後の高さ(px)。width と併せて枠を指定する
    #[arg(long)]
    pub height: Option<u32>,

    /// 枠への当てはめ方。width か height の一方だけを指定した場合は無視される
    #[arg(long, value_enum, default_value_t = FitMode::Contain)]
    pub fit: FitMode,

    /// 切り出した範囲より大きくすることを許す（小さな範囲を拡大して見るとき）
    #[arg(long)]
    pub allow_upscale: bool,

    /// 透過を 8px の市松模様（白と薄い灰色）の上に重ね、不透明にする。切り抜きの縁に残った背景を目で確かめるためのもので、単色に重ねるなら--background と --flatten を使う
    #[arg(long, conflicts_with = "flatten")]
    pub checker: bool,

    #[command(flatten)]
    pub color: ColorOpts,

    #[command(flatten)]
    pub out: OutputOpts,
}

#[derive(Args, Debug)]
pub struct CompareArgs {
    /// 突き合わせる出力画像（cutout の結果。透過のある PNG / WebP）
    pub input: PathBuf,

    /// 正解アルファ（入力画像と同じ寸法のグレースケール。255 = 商品）
    #[arg(long, value_name = "PATH")]
    pub truth: PathBuf,

    /// 正解のうち出力に写った矩形 x1,y1,x2,y2（入力画像の画素、両端を含む）。cutout の結果の outputs[].source_rect をそのまま渡す
    #[arg(long, value_parser = parse_rect, value_name = "X1,Y1,X2,Y2")]
    pub source_rect: [u32; 4],

    /// source_rect が写った出力の矩形 x1,y1,x2,y2（出力画像の画素、両端を含む）。cutout の結果の outputs[].content_rect をそのまま渡す
    #[arg(long, value_parser = parse_rect, value_name = "X1,Y1,X2,Y2")]
    pub content_rect: [u32; 4],

    /// 誤差の太さを測る範囲 x1,y1,x2,y2（出力画像の画素、両端を含む）。何度でも渡せ、結果の regions[] に同じ順で並ぶ
    #[arg(long, value_parser = parse_rect, value_name = "X1,Y1,X2,Y2")]
    pub region: Vec<[u32; 4]>,

    /// 差分の合成画像（PNG）の書き出し先。市松模様の上に出力を薄く敷き、欠けを赤、漏れを青で重ねる。省けば測るだけ
    #[arg(short, long, value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// -o の書き出し先が既にあれば上書きする
    #[arg(long)]
    pub force: bool,
}

/// `--angle` の長いヘルプ。
///
/// **AI エージェントは `--help` を読んで判断する**ので、「90 度単位だけは
/// 無劣化」「それ以外は四隅に透過の余白が出る」をここに書いておかないと、
/// 出力寸法が入力と違うことを失敗と読み違える。
fn angle_long_help() -> String {
    "時計回りに回す角度(度)。負値は反時計回り。360 を超える値や負値は \
     [0, 360) へ正規化する。\n\
     90 / 180 / 270 は画素を入れ替えるだけで回すため無劣化で、寸法は縦横が\
     入れ替わるだけになる。それ以外の角度は Catmull-Rom で補間し直し、\
     出力は四隅を欠かさない外接矩形まで広がる（増えた余白はアルファ 0）。\n\
     EXIF の向きは読み込み時に適用済みなので、指定は「見えている絵を何度\
     回すか」を意味する"
        .to_string()
}

#[cfg(test)]
mod tests {
    use crate::profile::{ExplicitOptions, PROFILE_NAMES, Profile};

    use super::*;

    /// `--smooth-contour` の既定値の綴りが定数と食い違わないこと。
    ///
    /// **schema の `default` と結果の `smooth_contour` は同じ数でなければ
    /// ならない。** `default_value_t` に f64 を渡すと clap は `"2"` と綴り、
    /// 結果の JSON は `2.0` を出す。エージェントは 2 つの表記を突き合わせ
    /// られない。文字列で `"2.0"` と書く代わりに、定数との一致をここで守る。
    #[test]
    fn the_smooth_contour_default_matches_the_constant() {
        use clap::CommandFactory;
        let command = Cli::command();
        let cutout = command
            .get_subcommands()
            .find(|c| c.get_name() == "cutout")
            .expect("cutout がある");
        let arg = cutout
            .get_arguments()
            .find(|a| a.get_id() == "smooth_contour")
            .expect("--smooth-contour がある");
        let spelled = arg.get_default_values()[0].to_str().unwrap();
        assert_eq!(
            spelled.parse::<f64>().unwrap(),
            crate::cutout::DEFAULT_SMOOTH_CONTOUR,
            "--help の既定値 '{spelled}' が DEFAULT_SMOOTH_CONTOUR と食い違っている"
        );
        assert!(
            spelled.contains('.'),
            "schema の default '{spelled}' が結果の JSON（2.0）と別の綴りになる"
        );
    }

    #[test]
    fn verifies_the_cli_definition() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    /// `ExplicitOptions` の 1 項目ずつが、実際の引数列から拾えること。
    ///
    /// **引数の id を直接書いた表明にしない。** `value_source("fill-ratio")` は
    /// 綴りを外しても誤りにならず、ただ `None` を返す——つまり「明示しても
    /// profile が勝つ」が静かに始まる。**その綴りで clap を実際に通して、
    /// 対応する 1 つだけが立つことを見る**のが、id の誤りを捕まえる唯一の形で
    /// ある。`--flatten` を混ぜてあるのは、真偽のフラグでも `value_source` が
    /// 同じように効くことを一緒に固定するためで、ここが落ちると `--flatten` を
    /// 明示した実行が profile に黙って書き換えられる。
    #[test]
    fn every_explicit_option_is_detected_from_the_command_line() {
        use clap::CommandFactory;
        /// 引数列の断片と、それが立てるはずの 1 項目。
        type Case = (&'static [&'static str], fn(&ExplicitOptions) -> bool);
        let cases: [Case; 7] = [
            (&["--canvas", "1000"], |e| e.canvas),
            (&["--fill-ratio", "0.7"], |e| e.fill_ratio),
            (&["--format", "png"], |e| e.format),
            (&["--background", "#000000"], |e| e.background),
            (&["--flatten"], |e| e.flatten),
            (&["--max-bytes", "500k"], |e| e.max_bytes),
            (&["--quality", "60"], |e| e.quality),
        ];
        for (extra, said) in cases {
            let mut argv = vec!["kiri", "cutout", "a.jpg", "-o", "b.jpg"];
            argv.extend_from_slice(extra);
            let matches = Cli::command().get_matches_from(argv);
            let explicit = explicit_options(matches.subcommand_matches("cutout").unwrap());
            assert!(said(&explicit), "{extra:?} を明示として拾えていない");
        }
    }

    /// 何も書かなければ 1 つも立たない。
    ///
    /// **既定値を明示と取り違えないこと**が「明示指定 > profile > 既定」の
    /// 半分である。ここが崩れると、`--fill-ratio` の既定 0.85 が profile の
    /// 求める値を毎回押しのけ、`--profile` を渡した実行で PROFILE_OVERRIDDEN が
    /// 全項目に出る（そして profile は何も決められない）。
    #[test]
    fn a_default_run_says_nothing_was_explicit() {
        use clap::CommandFactory;
        let matches = Cli::command().get_matches_from(["kiri", "cutout", "a.jpg", "-o", "b.jpg"]);
        let explicit = explicit_options(matches.subcommand_matches("cutout").unwrap());
        assert_eq!(explicit, ExplicitOptions::default());
    }

    /// `--profile` は名前を表の行そのものへ解く。
    ///
    /// 綴りを外した指定は clap が候補を添えて断る（exit 2。`--json` なら
    /// `UNKNOWN_PROFILE` の JSON）。`error.rs` の宣言と、
    /// CLI 側の実際の振る舞いをここで突き合わせる。
    #[test]
    fn a_profile_name_resolves_to_the_row_in_the_table() {
        use clap::CommandFactory;
        let matches = Cli::command().get_matches_from([
            "kiri",
            "cutout",
            "a.jpg",
            "-o",
            "b.jpg",
            "--profile",
            PROFILE_NAMES[0],
        ]);
        let sub = matches.subcommand_matches("cutout").unwrap();
        let chosen = sub.get_one::<&'static Profile>("profile").unwrap();
        assert_eq!(chosen.name, PROFILE_NAMES[0]);

        assert!(
            Cli::command()
                .try_get_matches_from([
                    "kiri",
                    "cutout",
                    "a.jpg",
                    "-o",
                    "b.jpg",
                    "--profile",
                    "rakuten"
                ])
                .is_err(),
            "表に無い名前が通ってしまった"
        );
    }
}
