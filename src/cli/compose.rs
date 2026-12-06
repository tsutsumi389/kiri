//! `kiri compose` の引数。

use std::path::PathBuf;

use clap::Args;

use crate::image_io::{DEFAULT_EFFORT, DEFAULT_QUALITY};

use super::parse::{parse_free_margin, parse_hex_color};

/// `kiri compose` の引数。
///
/// **`OutputOpts` を使わない。** あちらは `--derive` / `--manifest` /
/// `--max-bytes` / 命名テンプレートまで含む「1 枚から N 本の派生を書く」ための
/// 束で、compose は 1 枚を組んで 1 枚を書く。使えない項目をヘルプに並べると、
/// **`kiri schema` が「指定できる」と言った先に出口が無い**ことになる
/// （profile の `formats` に書けない形式を並べないのと同じ理由）。派生が要るなら
/// 組んだ結果を `kiri convert` / `kiri resize` へ渡せばよい。
#[derive(Args, Debug)]
pub struct ComposeArgs {
    /// 組み立て方を書いた spec (JSON)
    ///
    /// 素材とフォントのパスは **spec からの相対**で解く
    ///
    /// 実行時の作業ディレクトリに依らせると、同じ spec が置き場所によって別のものを読む
    pub spec: PathBuf,

    /// 出力先。拡張子から形式を推論する
    #[arg(short, long)]
    pub output: PathBuf,

    /// 品質 (0-100)
    #[arg(long, default_value_t = DEFAULT_QUALITY)]
    pub quality: f32,

    /// AVIF のエンコード速度 (1-10)。小さいほど高品質・低速
    #[arg(long, default_value_t = DEFAULT_EFFORT)]
    pub effort: u8,

    /// 透過を保持できない形式へ出力する際の合成色 (例 #FFFFFF)
    #[arg(long, value_parser = parse_hex_color, default_value = "#FFFFFF")]
    pub background: [u8; 3],

    /// 透過を残さず --background の色で塗り潰す
    #[arg(long)]
    pub flatten: bool,

    /// 既存のファイルを上書きする
    #[arg(long)]
    pub force: bool,

    /// 画素を書かずに、組んだ結果の幾何だけを返す
    ///
    /// **エンコードまでは通す**
    ///
    /// バイト数を返さずに「書ける」と言うと、本番で初めて形式の制約に当たることになる
    #[arg(long)]
    pub dry_run: bool,

    /// 測りがこの条件に触れたら exit 5 で返す。カンマ区切り (例 default,text_contrast<4.5)
    ///
    /// **cutout の --fail-on とは指標が別である**
    ///
    /// あちらは mask.* を見る
    ///
    /// 同じ表に混ぜると cutout --fail-on text_overflow が書式として通り、文字が 1 つも無いので永久に発火しない門になる
    #[arg(long, value_parser = parse_compose_fail_on, long_help = compose_fail_on_long_help())]
    pub fail_on: Option<crate::compose::gate::FailOn>,

    /// 見出し画像の規格を当て、縮小表示での読みやすさを測る (例 note)
    ///
    /// ヘルプの本文は `compose_profile_long_help` が表から組む
    #[arg(
        long,
        value_parser = compose_profile_parser(),
        long_help = compose_profile_long_help()
    )]
    pub profile: Option<&'static crate::compose::profile::ComposeProfile>,

    /// 縮小表示の測りが見た絵を、出力の隣へ <出力の stem>.<表示名>.png で書く（--profile が要る）
    ///
    /// **測りが縮めた絵そのもの**を書く（透過は白か潰す色へ重ね、面積平均で縮め、8bit へ丸めた RGB）。大きさは表示の CSS px で、拡大しない
    ///
    /// 表示幅がキャンバスの幅以上の表示は測らないので書かない。出力とプレビューの先は描く前に全部確かめ、既存のファイルは --force が無ければ、ディレクトリは --force があっても断る。全部をエンコードしてから書き、書く途中で失敗したらこの実行が新しく作ったファイルを消す（--force で上書きしたファイルは戻せない）
    ///
    /// --dry-run とは併用できない（dry-run は 1 バイトも書かない約束である）
    #[arg(long, requires = "profile", conflicts_with = "dry_run")]
    pub preview: bool,

    /// 文字を置ける空き矩形の候補を free_regions に返す（商品の不透明な画素と既存の文字を避ける）
    ///
    /// **置くのは spec の仕事である。** kiri は候補を返すだけで、層を動かさない。rect を書く前に --dry-run --free-regions で引き、候補の 1 つを文字の rect に書けば、LAYERS_OVERLAP で書き直す往復が要らない
    ///
    /// 避けるのは decoration でない画像の不透明度が 0 でない画素（外接矩形ではない）と、全ての文字の placed の矩形。図形と decoration の画像は文字を載せる下地なので避けない。探す範囲は safe_area、無ければキャンバス全体。障害物を --free-margin だけ膨らませて 8px の格子へ保守的に畳み、極大な空き矩形を面積の大きい順に最大 8 個返す（既に返した 1 つに面積の 7 割以上が入るものは捨てる）
    ///
    /// 渡さなければ free_regions のキーごと出さない
    #[arg(long)]
    pub free_regions: bool,

    /// --free-regions が障害物から空ける距離(px)。既定は round(canvas の幅 × 24 / 1280)（1280 幅で 24px）
    ///
    /// 端数は切り上げる。--free-regions が要る。負・有限でない値と、キャンバスの辺の上限（16384）を超える値は断る。キャンバスの辺より広い値は切り詰めず、そのまま空ける（障害物が 1 つでもあれば候補は無い）
    #[arg(
        long,
        value_name = "PX",
        value_parser = parse_free_margin,
        requires = "free_regions"
    )]
    pub free_margin: Option<f64>,

    /// 文字の層ごとに、収まって読める size の範囲を layers[].size_range に返す
    ///
    /// **size を書き換えるのは spec の仕事である。** kiri は範囲を返すだけで、縮めも広げもしない。TEXT_OVERFLOW や TEXT_ILLEGIBLE_AT_DISPLAY の too_small が出たら --dry-run --size-range で引き、min 以上 max 以下の整数を size に書けば、はみ出しと too_small を交互に踏む往復が要らない
    ///
    /// max は rect に lines が収まる（text_overflow が 0 になる）最大の整数で、見積もった値を組み直して確かめてある。min は --profile の最も狭い表示で 11px に届く最小の整数（too_small の hint の N と同じ）で、--profile が無ければ null。範囲が空（min > max）でもそのまま返す。stroke.width 未満の size は書けない（min がそれを下回るときは stroke.width 以上を書く）
    ///
    /// 渡さなければ size_range のキーごと出さない
    #[arg(long)]
    pub size_range: bool,
}

/// `kiri compose --profile` の値を読む。**cutout / lint の `--profile` とは別の表**
/// （`compose::profile` の doc）を引くので、`--profile amazon` はここで断られる。
///
/// 候補を clap に持たせる理由は `profile_parser` と同じで、`kiri schema` の
/// `accepts` に綴りを載せるためである。
fn compose_profile_parser()
-> impl clap::builder::TypedValueParser<Value = &'static crate::compose::profile::ComposeProfile> {
    use clap::builder::TypedValueParser;
    clap::builder::PossibleValuesParser::new(crate::compose::profile::NAMES)
        .map(|name| crate::compose::profile::named(&name).expect("候補は named が引ける綴りだけ"))
}

/// `kiri compose --profile` の長いヘルプ。寸法も表示幅も表から組む。
fn compose_profile_long_help() -> String {
    let mut lines = vec![
        "見出し画像の規格を当て、縮小表示での読みやすさを測る。".to_string(),
        String::new(),
        format!(
            "spec に書いた値は profile より強い（明示 > profile）。canvas の width / height \
             と safe_area を spec で省くと profile の値を使い、canvas を書いた場合は比が {}% \
             以上外れると PROFILE_ASPECT_MISMATCH が出る。書いたバイト数が上限を超えると \
             PROFILE_MAX_BYTES_EXCEEDED が出る。",
            crate::compose::profile::ASPECT_TOLERANCE * 100.0
        ),
        String::new(),
        format!(
            "**原寸の測りに加えて、** 全層を重ねた絵を profile の表示幅へ面積平均で縮め、\
             文字の層ごとに表示上の大きさ（{}px 未満で too_small）・線の残り（strokes_lost）・\
             コントラスト（{} 未満で low_contrast）を layers[].display[] に返す。\
             読めなければ TEXT_ILLEGIBLE_AT_DISPLAY が出る。",
            crate::compose::display::MIN_DISPLAY_SIZE,
            crate::compose::measure::MIN_CONTRAST
        ),
        String::new(),
        "規格:".to_string(),
    ];
    for p in crate::compose::profile::ALL {
        let displays: Vec<String> = p
            .displays
            .iter()
            .map(|d| format!("{} {}px", d.name, d.width))
            .collect();
        lines.push(format!(
            "  {} ({}) — {}x{}、表示 {}",
            p.name,
            p.revision,
            p.canvas.0,
            p.canvas.1,
            displays.join(" / ")
        ));
    }
    lines.push(String::new());
    lines.push(
        "表そのもの（出典の URL・安全領域・上限）は kiri schema の compose_profiles[] が配る。"
            .to_string(),
    );
    lines.join("\n")
}

fn parse_compose_fail_on(spec: &str) -> std::result::Result<crate::compose::gate::FailOn, String> {
    crate::compose::gate::FailOn::parse(spec)
}

/// `--fail-on` の書き方を、**書ける指標の表そのものから**組む。
///
/// 手で書き写した一覧を増やさない（`profile::PROFILE_NAMES` と同じ作法）。
fn compose_fail_on_long_help() -> String {
    use crate::compose::gate::Metric;
    let mut lines = vec![
        "測りがこの条件に触れたら exit 5 で返す。".to_string(),
        String::new(),
        format!(
            "'{}' は較正済みのしきい値をまとめて当てる。個別に書くなら <指標><演算子><値> をカンマで並べる。",
            crate::compose::gate::DEFAULT_TOKEN
        ),
        String::new(),
        "指標:".to_string(),
    ];
    for metric in Metric::ALL {
        match metric.flag_meaning() {
            // 行末を `(...)` で閉じる。**日本語で終わる行の次に字下げした行が
            // 来ると、schema が配る文面では日本語の直後に空白が並ぶ**
            // （`the_published_prose_has_no_stray_spaces`）。真偽の指標が
            // 最後の行でなくなった（`display_*` を後ろに足した）ので要る
            Some(meaning) => lines.push(format!(
                "  {} — {meaning} (しきい値を取らない)",
                metric.as_str()
            )),
            None => lines.push(format!(
                "  {} — 演算子としきい値が要る (例 {}>0)",
                metric.as_str(),
                metric.as_str()
            )),
        }
    }
    lines.push(String::new());
    lines.push(format!(
        "演算子: {}",
        crate::compliance::Operator::SPELLINGS
            .iter()
            .map(|(spelling, _)| *spelling)
            .collect::<Vec<_>>()
            .join(" ")
    ));
    lines.join("\n")
}
