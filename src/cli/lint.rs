//! `kiri lint` の引数。

use std::path::PathBuf;

use clap::Args;

use crate::cutout::background::DEFAULT_BORDER;
use crate::profile::{self, Profile};

use super::help::profile_list;
use super::options::ColorOpts;
use super::parse::profile_parser;

/// `kiri lint` の引数。
///
/// **書き出しに関わる指定を 1 つも持たない。** lint は既にあるファイルを見る
/// だけで、`--output` も `--dry-run` も意味を持たない。測り方に関わる指定
/// （`--border` / `--no-color-convert`）だけを `info` と同じ綴りで受ける
/// ——同じ画像について `info` が言う背景色と lint が照らす背景色は、
/// 同じ指定で同じ数になっていなければならない。
#[derive(Args, Debug)]
pub struct LintArgs {
    /// 検査する画像（JPEG / PNG / WebP / AVIF）かディレクトリ。いくつでも渡せる
    ///
    /// 1 つだけ渡し、それがディレクトリでなければ、結果は 1 枚の検査結果そのものになる。2 つ以上渡すか、ディレクトリを渡すと、項目ごとの結果を束ねた集計（total / succeeded / failed / rejected / checks[] / results[]。batch と同じ語彙）になる——形は引数の書き方で決まり、見つかった枚数では決まらない。ディレクトリからは拡張子が jpg / jpeg / png / webp / avif のファイルだけを、名前のバイト順に拾う（. で始まる名前は拾わない）。名指ししたファイルは拡張子に関わらず検査する。
    #[arg(required = true, num_args = 1.., value_name = "INPUT")]
    pub input: Vec<PathBuf>,

    /// ディレクトリの下の階層も辿る
    ///
    /// 既定では渡したディレクトリの直下だけを見る。シンボリックリンクのディレクトリは辿らない（循環を避ける）。
    #[arg(long)]
    pub recursive: bool,

    /// 同時に検査する画像の枚数。0 で CPU 数に合わせる
    ///
    /// 1 枚ぶんの画素 × この枚数のメモリを使う。変えても結果は 1 バイトも変わらない（並びは入力の順のまま）。
    #[arg(long, default_value_t = 0)]
    pub jobs: usize,

    /// 照らす規格。**必須**
    ///
    /// ヘルプの本文は `lint_profile_long_help` が表から組む
    #[arg(
        long,
        required = true,
        value_name = "NAME",
        value_parser = profile_parser(),
        long_help = lint_profile_long_help()
    )]
    pub profile: &'static Profile,

    #[command(flatten)]
    pub color: ColorOpts,

    /// 背景色推定に使う外周の幅(px)。lint では**下限**として効く
    ///
    /// lint が背景と主体を測る帯は max(短辺/33, --border) から始まり、その帯が単色と言えるまで半分ずつ（1/4 まで）狭めた幅になる。既定の 2 は切り抜きのための値で、そこから取った色は cutout では閾値の種にしかならないが、lint では外周の中央値がそのまま合否になる——1600px の画像の外周 2px は縁の 0.125% しかなく、白い縁 1 本で「背景は純白」と答えてしまう。広げる向きには効き、狭める向きには効かない（狭める向きに効かせると、その穴を指定 1 つで開け直せてしまう）。
    ///
    /// 実際に使った幅は checks[].actual.border_px が名乗る。kiri info --border にその値を渡せば、lint が見たのと同じ背景色が出る。
    #[arg(long, default_value_t = DEFAULT_BORDER)]
    pub border: u32,
}

/// `kiri lint --profile` の長いヘルプ。
///
/// **`profile_long_help` を使い回さない。** あちらが言っているのは「何を書くか」
/// で、ここが答えるのは「何を検査するか」である。同じ表を指しているが、
/// 指定の前に知っておくべきことが違う——特に **AVIF では画素の検査が飛ぶ**こと
/// は、lint を呼ぶ前に知らないと結果を読み違える。
fn lint_profile_long_help() -> String {
    format!(
        "照らす規格（必須）。指定できるのは {}。\n\
         検査するのは規格が**規定している項目だけ**である。規定の無い項目は \
         checks[] に出ない（shopify は構図を規定しないので background も \
         fill_ratio も検査しない）。表そのもの（条件・出典の URL・版）は \
         kiri schema の profiles[] が配る。\n\
         **checks[] が全部 pass のときだけ合格である。** status は {} の 4 語で、\
         pass 以外はどれも合格ではない——fail（条件に触れた）、\
         unmeasurable（この画像では測れなかった）、skipped（この形式では\
         構造的に測れない）。検査する項目の綴りは kiri schema の lint_checks[] が\
         機械可読で配る。不合格なら終了コードは {} で、\
         結果 JSON は通常どおり返る（検査した対象のファイルはそのまま）。\
         code には {} が出る。\n\
         **AVIF は画素を検査できない。** kiri は AVIF をデコードできないので、\
         コンテナから読める寸法・形式・透過・色の名乗りまでで、background と \
         fill_ratio は skipped になり {} が飛ばした項目を並べて出る。\
         **黙って合格にはしない**——skipped があれば passed は false である。\n\
         **背景色に完全一致は求めない。** JPEG の量子化とセンサーノイズで\
         純白は 255 のまま揃わないので、ΔE76 {} 以内を同じ色として扱う\
         （結果 JSON の checks[].expected.delta_e_max と同じ 1 つの値である）。\
         測った RGB と ΔE、そして測定に使った外周の帯幅 border_px は \
         checks[].actual がまとめて返す。**帯は --border そのものではなく \
         max(短辺/33, --border) から単色と言えるまで半分ずつ（1/4 まで）\
         狭めた幅**で、--border は下限として効く——1600px の\
         画像の外周 2px は縁の 0.125% しかなく、そこだけを見た合否を\
         「背景は純白だった」と名乗るわけにいかないためである。\
         狭めるのは逆の誤りを塞ぐためで、占有率が 0.939 を超えると主体が\
         その帯に入り、背景でない画素で背景の均一度を測ることになる。\n\
         **単色と言えなかったときも rgb と delta_e は返す。** status が \
         unmeasurable なので合格ではないが、白からどれだけ外れているかは\
         素材をどうするかを決める材料である。\n\
         **規格は変わる。** 版は kiri がその規格を写し取った時点であり、\
         古い kiri が古い規格で合格を出すことは避けられない。\
         profile.revision で鮮度を判断すること。",
        profile_list(),
        crate::commands::lint::CHECK_STATUSES.join(" / "),
        crate::error::ErrorKind::Compliance.exit_code(),
        crate::error::ErrorCode::ProfileViolation.as_str(),
        crate::warning::WarningCode::ProfileUncheckable.as_str(),
        // **結果 JSON と同じ綴りにする。** f64 の Display は 2.0 を "2" に
        // 落とすので、そのまま埋めるとヘルプが「2」と言い、結果の
        // expected.delta_e_max は 2.0 と出る——同じ 1 つの値を 2 通りに綴ると、
        // 読み手はそれが同じ値なのかを確かめる術を持たない
        serde_json::json!(profile::BACKGROUND_DELTA_E_TOLERANCE),
    )
}
