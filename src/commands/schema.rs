//! `kiri schema` — 契約そのものを返す。
//!
//! 使い方の文書は README と `docs/commands/` に 4,000 行近くある。**エージェントの
//! 文脈に丸ごと載せられる長さではない**し、載せたところでオプションの綴りと既定値は
//! 散文の中に埋まっている。**README を薄くしても事情は変わらない**——分量は
//! `docs/commands/` へ散っただけで、読む側が開く数が増える。必要なのは
//! 「どう呼ぶか」と「返ってきた code が何を意味するか」だけなので、それを
//! 1 コマンドで配る。
//!
//! **中身は実装から組み立てる。** オプションは clap のパーサそのものから、
//! code は `warning.rs` / `error.rs` のカタログから取る。手で書いた一覧は必ず
//! 実装から離れ、離れた一覧は「指定したのに効かない」という最も追いにくい
//! 失敗をそのまま招く。ここに書き写す余地を残さないことが要点である。
//!
//! **全体は大きい**（289KB ある）。呼ぶ前に要るのは使うコマンドの分だけ
//! なので、`<command>` で絞り、`--brief` で長い説明を落とし、`--summary` で
//! 入口だけを返せるようにする。絞っても組み立て方は同じで、全体から削るだけである。

use std::sync::LazyLock;

use clap::{ArgAction, CommandFactory};

use crate::cli::{Cli, SchemaArgs};
use crate::color::match_color;
use crate::commands::lint::{CHECK_STATUSES, Check};
use crate::cutout::{MAX_FOREGROUND_RATIO, MIN_FOREGROUND_RATIO, background, diagnostics, subject};
use crate::error::{ErrorCode, ErrorKind};
use crate::profile;
use crate::report::{
    ArgEntry, CommandEntry, ComposeSpecEntry, ErrorCodeEntry, ExitCodeEntry, FieldEntry, FieldGate,
    FieldThreshold, LintCheckEntry, ProfileEntry, ProfileRules, SCHEMA_VERSION, SchemaReport,
    SchemaScope, WarningCodeEntry,
};
use crate::warning::WarningCode;

pub fn run(args: &SchemaArgs) -> SchemaReport {
    let command = args.command.as_deref();
    let brief = args.brief || args.summary;

    let mut commands = commands();
    let mut fields = fields();
    let mut global_options = global_options();
    if let Some(name) = command {
        // `model` は葉の `model list` として並ぶので、語の区切りで前方一致を取る
        let leaf_prefix = format!("{name} ");
        commands.retain(|c| c.name == name || c.name.starts_with(&leaf_prefix));
        // **batch の結果の本体は項目ごとの cutout の結果である**（`results[].result`）。
        // `appears_in` に batch を持つのは `set.*` だけなので、batch だけで絞ると
        // 項目の値の読み方がすべて落ちる
        let reads: &[&str] = if name == "batch" {
            &["batch", "cutout"]
        } else {
            &[name]
        };
        fields.retain(|f| f.appears_in.iter().any(|a| reads.contains(a)));
    }
    if brief {
        let options = commands
            .iter_mut()
            .flat_map(|c| c.arguments.iter_mut().chain(c.options.iter_mut()).flatten())
            .chain(global_options.iter_mut());
        for option in options {
            option.detail = None;
        }
        for field in &mut fields {
            field.notes = None;
        }
    }
    if args.summary {
        for c in &mut commands {
            c.arguments = None;
            c.options = None;
        }
    }
    // 全体を返すとき、またはそのコマンドを引いたときだけ載せる。spec を書くのは
    // compose だけで、`lint_checks[]` の綴りが出るのは `kiri lint` の `checks[]` だけである
    // （cutout の `--profile` が返す `checks[]` は規格の表 `profiles[]` から読む）
    let wants_compose_spec = command.is_none_or(|name| name == "compose");
    let wants_lint_checks = command.is_none_or(|name| name == "lint");
    let full = !args.summary;

    SchemaReport {
        schema_version: SCHEMA_VERSION,
        kiri_version: env!("CARGO_PKG_VERSION"),
        // `kiri model list` と同じ 1 つの定数を見る。2 箇所で別々に
        // `cfg!` を書くと、片方だけが feature の綴りを取りこぼしても
        // コンパイルは通る
        segment_available: crate::commands::model::AVAILABLE,
        scope: SchemaScope {
            command: args.command.clone(),
            brief,
            summary: args.summary,
        },
        exit_codes: exit_codes(),
        errors: full.then(|| {
            ErrorCode::ALL
                .iter()
                .map(|&code| ErrorCodeEntry {
                    code,
                    exit_code: code.kind().exit_code(),
                    summary: code.summary(),
                })
                .collect()
        }),
        warnings: full.then(|| {
            WarningCode::ALL
                .iter()
                .map(|&code| WarningCodeEntry {
                    code,
                    summary: code.summary(),
                    remedy: code.remedy(),
                })
                .collect()
        }),
        fields: full.then_some(fields),
        lint_checks: (full && wants_lint_checks).then(lint_checks),
        profiles: profiles(),
        compose_profiles: crate::compose::profile::ALL,
        global_options,
        commands,
        compose_spec: (full && wants_compose_spec).then(compose_spec_entries),
    }
}

/// compose の spec の形を配る。**`compose` が持つ表をそのまま引く。**
///
/// 書き写すと、キーを 1 つ足した日に schema だけが古い形を配る
/// （`profiles` / `exit_codes` と同じ作法）。
fn compose_spec_entries() -> Vec<ComposeSpecEntry> {
    use crate::compose::keys;
    vec![
        ComposeSpecEntry {
            at: "spec",
            keys: keys::SPEC.to_vec(),
            summary: "最上位。layers は重ねる順に並べる。--profile を渡したとき、\
                      safe_area を省くか null と書くと profile の範囲を使う\
                      （null は書かなかったのと同じ）",
        },
        ComposeSpecEntry {
            at: "canvas",
            keys: keys::CANVAS.to_vec(),
            summary: "組む 1 枚の寸法と下地。background を省くと透明のまま組む。\
                      width / height は --profile を渡したときだけ省ける（profile の寸法になる）。\
                      渡さずに省くと SPEC_INVALID で断る",
        },
        ComposeSpecEntry {
            at: "font",
            keys: keys::FONT.to_vec(),
            summary: "既定の字体。文字の層が自分の font（layers[type=text].font）を持たなければ\
                      これで組む。自分の font を持たない文字の層が 1 つでもあれば要る。\
                      見つからなければ FONT_NOT_FOUND で断る（代替へ落ちない）",
        },
        ComposeSpecEntry {
            at: "layers[type=image]",
            keys: keys::IMAGE_LAYER.to_vec(),
            summary: "画像のレイヤ。rect は枠で、実際に置かれた矩形は結果の placed が返す。\
                      trim は当てはめる前の切り詰めで、既定の alpha は透過の余白\
                      （不透明度 0 の画素）を落としてから fit する。none は素材の\
                      キャンバスごと fit する（trim を足す前の振る舞い）",
        },
        ComposeSpecEntry {
            at: "layers[type=text]",
            keys: keys::TEXT_LAYER.to_vec(),
            summary: "文字のレイヤ。lines は行の配列で、kiri は折り返さない\
                      （行ごとの実測幅は結果の line_widths が返す）。weight は 100〜900 の 100 刻み\
                      （それ以外は SPEC_INVALID）。weight に合う face が\
                      字体に無ければ近い太さで描かれ、FONT_WEIGHT_UNAVAILABLE が言う\
                      （kiri は太さを合成しない）。stroke で縁取れる",
        },
        ComposeSpecEntry {
            at: "layers[type=text].stroke",
            keys: keys::STROKE.to_vec(),
            summary: "字の縁取り。color は #rrggbb（不透明のみ）、width は字の輪郭から外へ\
                      見える幅(px)で 1 以上 size 以下（見えない縁は断る）。**外側にだけ付く**（字は細らない）。\
                      placed・text_overflow・outside_safe_area・重なりと覆いは縁を含めて測り、\
                      text_contrast は塗りの色と縁の色の比と、塗りと地の比の良いほう。字は縁の幅\
                      だけ rect の内側へ寄せて組む（start は右へ、end は左へ、最初の行は下へ）。\
                      --profile の縮小表示では、縁が縮めても残れば縁と、潰れれば地と比べる\
                      （display[].against）",
        },
        ComposeSpecEntry {
            at: "layers[type=shape]",
            keys: keys::SHAPE_LAYER.to_vec(),
            summary: "図形のレイヤ（角を丸められる矩形）。文字の下に敷く帯や、札に使う。\
                      color は必須の #rrggbb、opacity は 0 < x ≤ 1（既定 1）、radius は 0 以上の px\
                      （既定 0。幅か高さの半分で止まる）。**role は書けない**（結果では decoration）。\
                      測りのキーは全部 null で、outside_safe_area も null。下に敷けば文字の\
                      コントラストの測りに入り、文字の上に不透明度 0.5 以上で置けば \
                      TEXT_OBSCURED が言う",
        },
        ComposeSpecEntry {
            at: "layers[type=text].font",
            keys: keys::FONT.to_vec(),
            summary: "この層だけの字体。書けば最上位の font より強く、書かなければ最上位を継ぐ。\
                      見出しを W8、補足を W4 にするように、1 ウェイトのファイルを層ごとに\
                      指して強弱を付ける。形と断り方は最上位の font と同じ",
        },
    ]
}

/// トップレベルの引数。`--json` がここにいる。
fn global_options() -> Vec<ArgEntry> {
    Cli::command()
        .get_arguments()
        .filter(|arg| !is_clap_builtin(arg))
        .map(arg_entry)
        .collect()
}

/// `--help` / `--version` は clap が全コマンドへ足すもので、契約として語る
/// 価値が無いうえに毎コマンド 2 行を占める。
fn is_clap_builtin(arg: &clap::Arg) -> bool {
    matches!(arg.get_id().as_str(), "help" | "version")
}

/// 0 は `ErrorKind` に無い。成功はエラーの分類ではないためである。
fn exit_codes() -> Vec<ExitCodeEntry> {
    let mut codes = vec![ExitCodeEntry {
        code: 0,
        meaning: "成功",
    }];
    codes.extend(ErrorKind::ALL.iter().map(|&kind| ExitCodeEntry {
        code: kind.exit_code(),
        meaning: kind.meaning(),
    }));
    codes
}

/// `kiri lint` が見る条件の一覧を配る。
///
/// **`Check::ALL` から組む。書き写さない**（`profiles` / `exit_codes` と同じ
/// 作法）。ここへ手で一覧を書くと、`Check` を 1 つ足したときに **lint が実際に
/// 並べる項目と、schema が「これが出る」と配った一覧が食い違う**——受け手は
/// 知らない `name` を受け取るか、来ない `name` を待つことになる。
///
/// `regulated`（どの規格がこれを規定するか）は載せない。それは条件の側では
/// なく規格の側の事実で、`profiles[].rules` が既に機械可読で配っている。
fn lint_checks() -> Vec<LintCheckEntry> {
    Check::ALL
        .into_iter()
        .map(|c| LintCheckEntry {
            name: c.as_str(),
            needs_pixels: c.needs_pixels(),
        })
        .collect()
}

/// `checks[].name` の綴りを定数から並べたもの。
///
/// **散文の中に一覧を打ち直さない。** `LazyLock` を通すのは `FieldEntry` の
/// 散文が `&'static str` だからで、静的に生きる `String` を借りれば同じ
/// 寿命になる——語を足せば散文のほうが自動で追随する。
static LINT_CHECK_NAMES: LazyLock<String> = LazyLock::new(|| Check::NAMES.join(" / "));

/// `checks[]` の読み方。名前の一覧だけを定数から差し込む。
static LINT_CHECKS_NOTE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "**規格が規定している条件だけが並ぶ。** 規定の無い条件は 1 行も出ない\
                 （shopify は構図を規定しないので background も fill_ratio も現れない）\
                 ——「規定なし」を pass として並べると、見ていないものを見たことにする。\
                 **見たものは全部載せる**（pass も）。name は {} で、**checks[] の中で\
                 一意である**（compliance.checks[] とはそこが違う）。綴りと、画素を要するか\
                 どうかの別は lint_checks[] が機械可読で配る。**並びは決定的**で、\
                 指定にも入力にも依らない。\
                 expected / actual は条件ごとに形が違う（数値・真偽・許容する形式の配列・\
                 上下限の組・測定値と出所の組）——**文字列へ畳まないので、数値は数値の\
                 まま読める**。expected は status が skipped でも出る（検査できなかった\
                 ことと、何を求められていたかは別の事実である）。actual は skipped では\
                 必ず null になるが、**unmeasurable でも値が入ることがある**——AVIF の \
                 color_space は「CICP は読めたが unspecified と書いてあった」を取り、\
                 background は「色も色差も測れたが、外周が揃っていないので\
                 『この画像の背景色』とは呼べない」を取るので、合否は actual の\
                 有無ではなく status で読むこと。\
                 background の actual は測った rgb と規格の色からの色差 delta_e に加えて、\
                 **測定に使った外周の帯幅 border_px** を返す——同じ delta_e 0.0 でも、\
                 2px を見た 0.0 と 48px を見た 0.0 は別のことを言っている。\
                 **完全一致は求めない**（JPEG の量子化で 255 は揃わない）。\
                 color_space の actual は color_named を返す——**偽なら ICC も EXIF の\
                 申告も無く、ファイルは何も名乗っていない**（このとき status は\
                 unmeasurable で、AVIF の CICP unspecified と同じ扱いである）。\
                 fill_ratio の actual は value と source を返す——source は \
                 alpha（透過の外接矩形。切り抜き済みの成果物ではこれが正しい）か \
                 colour（色で見立てた主体）で、**同じ 0.80 でも意味が違う**",
        *LINT_CHECK_NAMES
    )
});

/// `free_regions.margin` の読み方。既定の距離を定数から差し込む。
static FREE_MARGIN_NOTE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "既定は round(canvas の幅 × {} / 1280)（1280 幅で {}px）で、--free-margin で\
         上書きできる（端数は切り上げる。上限は {}px で、それを超える値は断る。\
         キャンバスの辺より広い値も切り詰めずにそのまま空け、ここに返す）。障害物を一辺 2 × margin + 1 の正方形で膨らませた\
         のと同じ距離で、チェビシェフ距離で margin 以下の画素を候補に含めない。\
         **候補の rect をそのまま文字の rect に書けば、文字が rect に収まる限り、この距離より商品に近づく\
         ことは無い**",
        crate::compose::free::MARGIN_AT_1280,
        crate::compose::free::default_margin(1280),
        crate::compose::MAX_CANVAS_SIDE
    )
});

/// `free_regions.min_size` の読み方。
static FREE_MIN_SIZE_NOTE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "高さは --profile があれば、最も狭い表示で {}px になる文字 1 行の高さ\
         （ceil({} × canvas の幅 / 表示幅)。note なら 98）、無ければ canvas の短辺の {}% \
         の切り上げ。幅は高さの 2 倍（2 文字を下回る幅に見出しは入らない）。\
         読めない大きさの文字しか入らない候補は、出しても使い道が無い",
        crate::compose::display::MIN_DISPLAY_SIZE,
        crate::compose::display::MIN_DISPLAY_SIZE,
        crate::compose::free::MIN_HEIGHT_PERCENT_OF_SHORT_SIDE
    )
});

/// `free_regions.regions[]` の読み方。上限と捨てる割合を定数から差し込む。
static FREE_REGIONS_NOTE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "**避けるのは decoration でない画像の不透明度が 0 でない画素と、全ての文字の \
         placed の矩形である。** 画像は外接矩形（opaque_rect）ではなく画素で避けるので、\
         外接矩形の内側の空きにも候補が出る。不透明度 1〜3 の Lanczos の裾も避ける。\
         **位置を決めたい文字の層は spec から抜いて引く**——残すとその文字自身が移動先を\
         塞ぐ。subject 以外の画像（ロゴなど）も避ける\
         （layer_overlap が subject だけを数えるのとは線引きが違う）。図形と decoration \
         の画像は文字を載せる下地なので避けない——背景の写真の上で読めるかは見ていない。\
         並びは面積の大きい順、同じなら (y, x) の小さい順、それも同じなら幅の小さい順\
         （同じ左上の縦長と横長は縦長が先）で、最大 {} 個。既に返した\
         候補のどれか 1 つに面積の {}% 以上が入るものは捨てる（角で重なる横長と縦長は\
         両方残る）。**kiri は置かない**——候補の 1 つを文字の rect に書くのは spec の側で\
         ある",
        crate::compose::free::MAX_REGIONS,
        crate::compose::free::MAX_CONTAINED * 100.0
    )
});

/// `layers[].size_range.min` の読み方。表示上の大きさの線を定数から差し込む。
static SIZE_RANGE_MIN_NOTE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "**--size-range を渡した実行の文字の層にだけ size_range のキーが出る**（画像と\
         図形の層には無い）。ceil({} × canvas の幅 / 最も狭い測る表示の幅)\
         （1280 幅の note なら 98）で、TEXT_ILLEGIBLE_AT_DISPLAY の too_small の hint が\
         「size を N 以上に」と言う N と同じ式・同じ丸めである。押さえるのは too_small \
         だけで、strokes_lost と low_contrast を消す size は言わない。role は問わない\
         （decoration の文字にも出す）。**stroke.width 未満の size は書けない**\
         （SPEC_INVALID）——min がそれを下回るときは、stroke.width 以上を書く",
        crate::compose::display::MIN_DISPLAY_SIZE
    )
});

/// `layers[].size_range.max` の読み方。見積もりの定数を差し込む。
static SIZE_RANGE_MAX_NOTE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "**書いたら確実に収まる整数である。** spec の size と max({} × size, {}) の 2 点で\
         4 辺のはみ出しを size の 1 次式として解いて見積もり、その値と + 1 を組み直して\
         確かめる（外れていれば 1 ずつ {} 回まで歩き、それでも決まらなければ二分探索で\
         詰める）。max で組めば text_overflow は 0、max + 1 で組めば 0 より大きい。\
         縁取りの幅は size に依らない定数として効き、stroke.width を下回る値は返さない\
         （spec に書けない）。**min > max でもそのまま返す**——size をいじっても解けない\
         ので、lines を割るか rect を広げる。max も limited_by も null なら、どの整数も\
         収まらない（rect が縁の幅の 2 倍に届かないなど）ので、rect を広げるか stroke を\
         細くする。今の size が範囲の中かどうかは spec の size と比べる。**はみ出しは size \
         について単調（大きくするほど減らない）という前提で探す**——placed の 4 辺は size \
         の 1 次式か、縁の矩形との入れ替わりでできる区分的な 1 次式である",
        crate::compose::size::S1_FACTOR,
        crate::compose::size::S1_FLOOR,
        crate::compose::size::STEPS
    )
});

/// `checks[].status` の語彙。4 語は `CHECK_STATUSES` が唯一の定義である。
static LINT_STATUS_SUMMARY: LazyLock<String> =
    LazyLock::new(|| format!("{} のいずれか", CHECK_STATUSES.join(" / ")));

/// 規格の表を配る。
///
/// **`profile::ALL` から組む。書き写さない**（`exit_codes` / `fields` と同じ作法）。
/// ここへ手で表を書くと、`--profile` が使う表と `kiri lint` が使う表と `kiri schema`
/// が配る表の 3 つが並ぶことになり、**不合格の根拠として配った条件が、実際に
/// 効いた条件と違う**という一番高くつく食い違いを作れてしまう。
///
/// `write_defaults`（profile が書く側で何を決めるか）は載せない。あれは規格
/// そのものではなく kiri の判断で、同じ表に並べると規定と好みが見分けられなく
/// なる——`Rules` に推奨を入れないのとまったく同じ線引きである。
fn profiles() -> Vec<ProfileEntry> {
    profile::ALL
        .iter()
        .map(|p| ProfileEntry {
            name: p.name,
            revision: p.revision,
            summary: p.summary,
            source: p.source,
            rules: ProfileRules {
                longest_side_min: p.rules.longest_side_min,
                longest_side_max: p.rules.longest_side_max,
                max_pixels: p.rules.max_pixels,
                square: p.rules.square,
                background: p.rules.background,
                fill_ratio_min: p.rules.fill_ratio_min,
                max_bytes: p.rules.max_bytes,
                formats: p.rules.formats.iter().map(|f| f.as_str()).collect(),
                alpha_allowed: p.rules.alpha_allowed,
                srgb_required: p.rules.srgb_required,
            },
        })
        .collect()
}

/// 実際に呼べるコマンドだけを並べる。
///
/// **入れ子のサブコマンドを持つものは、それ自身では呼べない。** `kiri model`
/// は `list` を要求するので、ここに `model` という行を出すと「引数を取らない
/// コマンドがある」と読めてしまう。葉だけを `"model list"` の形で並べる——
/// 綴りをそのまま繋げば実行できる並びである。
fn commands() -> Vec<CommandEntry> {
    let mut out = Vec::new();
    for sub in Cli::command().get_subcommands() {
        collect_command(sub, "", &mut out);
    }
    out
}

fn collect_command(command: &clap::Command, prefix: &str, out: &mut Vec<CommandEntry>) {
    let name = if prefix.is_empty() {
        command.get_name().to_string()
    } else {
        format!("{prefix} {}", command.get_name())
    };
    if command.has_subcommands() {
        for child in command.get_subcommands() {
            collect_command(child, &name, out);
        }
        return;
    }

    let (arguments, options): (Vec<_>, Vec<_>) = command
        .get_arguments()
        .filter(|arg| !is_clap_builtin(arg))
        .map(arg_entry)
        .partition(|entry| !entry.name.starts_with("--"));

    out.push(CommandEntry {
        name,
        about: command.get_about().map(|a| a.to_string()),
        arguments: Some(arguments),
        options: Some(options),
    });
}

fn arg_entry(arg: &clap::Arg) -> ArgEntry {
    // 値を取るのは Set / Append だけ。**フラグでも clap は value_name を
    // 自動で用意する**ので、num_args や value_name から判定すると
    // `--dry-run` のような真偽のフラグが「値を取る」と名乗ってしまう
    let takes_value = matches!(arg.get_action(), ArgAction::Set | ArgAction::Append);
    let defaults = arg.get_default_values();

    ArgEntry {
        name: match arg.get_long() {
            Some(long) => format!("--{long}"),
            None => arg.get_id().to_string(),
        },
        short: arg.get_short().map(|c| format!("-{c}")),
        required: arg.is_required_set(),
        takes_value,
        value_name: takes_value
            .then(|| arg.get_value_names())
            .flatten()
            .and_then(|names| names.first())
            .map(|name| name.to_string()),
        // 既定値を名乗らない項目がある。`--edge-threshold` は「未指定」と
        // 「8 を明示」を区別するため、clap の既定値を持たない。ここに 8 が
        // 現れると「指定しなくても 8 が効く」という誤った前提をそのまま渡す
        default: (!defaults.is_empty()).then(|| {
            defaults
                .iter()
                .map(|v| v.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(",")
        }),
        // 値を取らない項目に選択肢は無い。clap は bool のフラグにも
        // true / false を possible_values として持つが、`--flatten true` と
        // 書けるわけではないので、そのまま配ると受け付けない書き方を勧めてしまう
        accepts: takes_value
            .then(|| {
                let values: Vec<String> = arg
                    .get_possible_values()
                    .iter()
                    .map(|v| v.get_name().to_string())
                    .collect();
                (!values.is_empty()).then_some(values)
            })
            .flatten(),
        repeatable: matches!(arg.get_action(), ArgAction::Append),
        global: arg.is_global_set(),
        summary: arg.get_help().map(|h| h.to_string()).unwrap_or_default(),
        // 長いヘルプは「指定の前に知っていないと選びようがないこと」が
        // 置かれている場所なので、短い方で上書きせず両方返す
        detail: arg.get_long_help().map(|h| h.to_string()),
    }
}

/// 結果の値の読み方。
///
/// **警告が出ていない値をどう読むか**を配るための表である。しきい値は実装の
/// 定数をそのまま置く——`0.10` と書き写した瞬間に、較正で定数を動かしたときに
/// 嘘になる。
fn fields() -> Vec<FieldEntry> {
    let both = || vec!["info", "cutout"];
    let compose = || vec!["compose"];
    let mut out = vec![
        FieldEntry {
            path: "background.uniformity",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![FieldThreshold {
                code: WarningCode::LowUniformity,
                operator: "lt",
                threshold: background::MIN_UNIFORMITY,
            }],
            gates: None,
            summary: "外周サンプルのうち、推定背景色から ΔE≤5 に収まる割合",
            notes: Some(
                "下回れば単色背景ではない。bbox で救えるかどうかは subject.confidence が言う",
            ),
        },
        FieldEntry {
            path: "background.perimeter_delta_e.p50",
            appears_in: both(),
            unit: "delta_e",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "外周が推定背景色からどれだけ離れているかの中位値",
            notes: Some(
                "背景を 1 色で表したときのばらつき。**主体検出のしきい値はここから導く**——\
                 info の NOT_SEPARABLE は subject.delta_e をこれと比べる。切り抜き後の \
                 mask.separability が比べる相手は background.residual.p50 のほうである\
                 （model が flat なら両者は同じ値になる）",
            ),
        },
        FieldEntry {
            path: "background.model",
            appears_in: both(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に効いた背景のモデル（flat / field）",
            notes: Some(
                "--background-model の既定は auto で、background.uniformity が下限を切ったときだけ \
                 field になる。auto の cutout が field を選んだときだけ BACKGROUND_FIELD_USED が \
                 1 行出る（--background-model で明示したときと info では出ない）——**直すものが\
                 あるという意味ではない**（既定で正しく動いた報告で、hint も付かない）。\
                 field を求めても、外周の帯のうち背景として使えた割合が下限を切れば flat へ落ち、\
                 そのときは BACKGROUND_FIELD_SKIPPED が出る（info でも出る）。\
                 info が返す値は「この画像なら cutout がどちらを使うか」の予告である",
            ),
        },
        FieldEntry {
            path: "background.field_range",
            appears_in: both(),
            unit: "delta_e",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "照明場が大域の 1 色からどれだけ離れているかの [最小, 最大] ΔE",
            notes: Some(
                "**場が何を吸ったか**を 1 行で言う。model が flat なら [0, 0]。大きいほど\
                 「単色では表せない照明が乗っていた」ことを意味するが、それ自体は欠陥ではない\
                 ——吸えていれば residual が小さくなる",
            ),
        },
        FieldEntry {
            path: "background.residual.p50",
            appears_in: both(),
            unit: "delta_e",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "外周が**場**からどれだけ離れているかの中位値",
            notes: Some(
                "perimeter_delta_e.p50（1 色に対する分布）との差がそのまま「場が吸った量」である。\
                 residual が小さいのに perimeter_delta_e が大きい画像は、単色でないのではなく\
                 **単色に照明が乗っている**ので、照明場モデルで救える。芯の許容量と \
                 NOT_SEPARABLE の判定はこちらから導く（model が flat なら定義から \
                 perimeter_delta_e と同じ値になる）。**主体検出だけは 1 色に対する分布から導く**\
                 ——--background-model を変えても subject の判定は動かない",
            ),
        },
        FieldEntry {
            path: "background.texture.p50",
            appears_in: both(),
            unit: "gradient",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "外周の帯で測った 1px あたりの輝度変化量の中位値",
            notes: Some(
                "settings.edge_threshold に達していれば、その背景は輪郭の堤防を張れない素材で、\
                 cutout はしきい値を自動で引き上げる（EDGE_THRESHOLD_RAISED）",
            ),
        },
        FieldEntry {
            path: "subject.area_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: Some(FieldGate {
                confidence: "high",
                operator: "gte",
                threshold: subject::MIN_AREA_RATIO,
            }),
            summary: "背景色から遠い画素の最大の塊が、画像に占める割合",
            notes: None,
        },
        FieldEntry {
            path: "subject.capture_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: Some(FieldGate {
                confidence: "high",
                operator: "gte",
                threshold: subject::MIN_CAPTURE_RATIO,
            }),
            summary: "しきい値を超えた画素のうち、最大の塊が占める割合",
            notes: Some("まとまっていれば商品、散っていれば背景の粗さである"),
        },
        FieldEntry {
            path: "subject.leftover_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: Some(FieldGate {
                confidence: "high",
                operator: "lt",
                threshold: subject::MAX_LEFTOVER_RATIO,
            }),
            summary: "提案した矩形の外に残った、背景とは言えない画素の最大の塊の割合",
            notes: Some("大きければ、その矩形は主体を取りこぼしている"),
        },
        FieldEntry {
            path: "subject.confidence",
            appears_in: both(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "主体の推定をどれだけ信用できるか（high / low）",
            notes: Some(
                "high のときだけ subject.normalized_bbox を根拠に動いてよい。low で bbox を\
                 渡すと、商品ですらない領域へ切り抜きを誘導する",
            ),
        },
        FieldEntry {
            path: "subject.normalized_bbox",
            appears_in: both(),
            unit: "normalized_bbox",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "主体の外接矩形を 0.0-1.0 で表したもの [x1, y1, x2, y2]",
            notes: Some("--bbox <値> --normalized へそのまま渡せる並びになっている"),
        },
        FieldEntry {
            path: "subject.level_rotation",
            appears_in: both(),
            unit: "deg",
            nullable: true,
            null_means: Some(
                "どの角度でも最小外接矩形の面積が変わらない形（円など）で、傾きを測れなかった。\
                 0（傾いていない）ではない",
            ),
            warns: vec![],
            gates: None,
            summary: "主体の最小外接矩形が軸に揃う回転角(度、時計回りが正、範囲は (-45, 45])",
            notes: Some(
                "cutout --rotate <値> や kiri rotate --angle <値> へそのまま渡せる。傾きそのもの\
                 （符号を反転して渡す値）ではないので、符号を考え直さないこと。**自動では\
                 適用しない**——傾きを直すかどうかは bbox と同じく構図の判断である。\
                 subject.confidence が high のときだけ根拠にしてよいのも bbox と同じ。\
                 **分解能は 0.1〜0.5 度**（主体は縮小版で測る）。小数第 4 位まで出るが、\
                 0.5 度を下回る差を有意と読まないこと——0 になるまで回し直すループは組めない",
            ),
        },
        FieldEntry {
            path: "subject.level_fill_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: true,
            null_means: Some(
                "level_rotation が null のときは同じく null。角度と同じ凸包から出る値なので、\
                 片方だけが埋まることは無い",
            ),
            warns: vec![],
            // **`gates` が語るのは `confidence` の条件だけ**（doc がそう定めて
            // いる）なので、ここには載せない。0.85 が決めるのは
            // 「`--rotate auto` が角度を採るか」であって信頼度ではなく、
            // 混ぜると受け手は「これを満たせば high になる」と読む。
            // しきい値は `notes` が綴り、機械可読な形では
            // `ROTATE_AUTO_SKIPPED` の `data.min_fill_ratio` が配る
            gates: None,
            summary: "主体の凸包が最小外接矩形をどれだけ埋めているか（1.0 で矩形そのもの）",
            notes: Some(
                "**level_rotation をどれだけ信用してよいかを言う値である。** 1.0 に近いほど、\
                 最小外接矩形がその形を実際に describe している。長方形は 1.0、角丸で 0.98、\
                 取っ手つきで 0.88 あたり、**円は π/4≈0.785 が上限**。cutout --rotate auto は\
                 これが 0.85 未満なら回さず、ROTATE_AUTO_SKIPPED の data.reason が \
                 not_rectangular を言う（data.level_fill_ratio と data.min_fill_ratio に\
                 測った値としきい値が入る）。**level_rotation を自分で読んで kiri rotate へ\
                 渡す経路でも、同じ値で同じ判断をすること**——円に取っ手が 1 本生えた形では\
                 最小外接矩形の位置が輪郭の量子化で決まり、水平に置いたフライパン（真値 0 度）に \
                 -21.7 度が high で返る",
            ),
        },
        FieldEntry {
            path: "subject.border",
            appears_in: both(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "主体の統計を測った外周の帯の幅",
            notes: Some(
                "既定では --border と同じ値。--border が短辺の 3% を超えたときだけ、ここが\
                 頭打ちになって食い違う。**--border は背景色の推定範囲を決める値であって、\
                 主体の較正のための値ではない**——帯を画像の半分まで広げると外周 ΔE の分布\
                 （主体を拾うしきい値そのもの）が商品自身に汚染され、救えない画像が high と\
                 名乗り始める。area_ratio / capture_ratio / leftover_ratio / delta_e と\
                 level_rotation はこの帯で測った値で、background.rgb（--border の帯で測る）\
                 とは別の背景色を基準にすることがある",
            ),
        },
        FieldEntry {
            path: "subject.source",
            appears_in: both(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "この矩形が何から出たか（colour / segment）",
            notes: Some(
                "既定は colour（背景色から遠い画素の最大の塊）。info --segment でモデルが走った\
                 ときだけ segment になる。**判定（area_ratio / capture_ratio / leftover_ratio と \
                 confidence）はどちらでも同じもの**を通るので、2 つの high は同じ意味を持つ。\
                 cutout の subject は --segment を渡しても colour のまま——あちらは\
                 「切り抜きとは別に、色で見たらどこが商品か」を言う参考値である",
            ),
        },
        FieldEntry {
            path: "segment.model",
            appears_in: both(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に走ったモデルの名前（isnet）",
            notes: Some(
                "**モデルが走ったときだけ segment ブロックごと現れる。** 走ったかどうかは \
                 settings.segment_ran が真偽で言う（--segment auto は色で解けると判断すれば\
                 走らない）。この build に segment 機能が無ければ --segment off 以外は \
                 SEGMENT_UNAVAILABLE で断られる",
            ),
        },
        FieldEntry {
            path: "segment.input_size",
            appears_in: both(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "モデルが受け取った正方形の一辺",
            notes: Some(
                "**利用者は選べない。** ISNet の ONNX は 1024 を graph に焼き込んでいるので、\
                 別の寸法を渡すとグラフの解析そのものが通らない。kiri model list の \
                 input_size が同じ値を返す",
            ),
        },
        FieldEntry {
            path: "segment.elapsed_ms",
            appears_in: both(),
            unit: "ms",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "モデルの読み込みから確率マップまでの時間",
            notes: Some(
                "結果全体の elapsed_ms の内数である。1024x1024 は M4 Pro で 1.3 秒前後\
                 （読み込み 0.1 秒 + 推論 1.2 秒）で、既定の切り抜きとは桁が違う",
            ),
        },
        FieldEntry {
            path: "segment.fg_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "モデルが確定前景として置いた画素の割合",
            notes: Some(
                "確率が 0.9 以上の領域を、長辺 1000px 換算で 8px 収縮したもの。**輪郭の\
                 位置はモデルが決めない**——確定領域のあいだの帯は今までどおり色と\
                 連結性とマッティングが決める。利用者の空間的な指示と重なれば\
                 指示のほうが勝つので、constraints.fg_ratio とは一致しないことがある",
            ),
        },
        FieldEntry {
            path: "segment.bg_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "モデルが確定背景として置いた画素の割合",
            notes: Some(
                "確率が 0.03 以下で外周から届く領域を、長辺 1000px 換算で 2px 収縮したもの。\
                 確定前景（8px）より狭くしか削らない",
            ),
        },
        FieldEntry {
            path: "segment.uncertain_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![FieldThreshold {
                code: WarningCode::SegmentUncertain,
                operator: "gt",
                threshold: crate::segment::SEG_UNCERTAIN_WARN,
            }],
            gates: None,
            summary: "モデルがどちらとも言わなかった帯の割合",
            notes: Some(
                "3 つの比率の和は 1 になる。大きいほどモデルが対象を掴めておらず、結果は \
                 --segment off に近づく。しきい値を超えたら、同じモデルを回し直すより \
                 --trimap で直接教えるほうが早い",
            ),
        },
        FieldEntry {
            path: "segment.filled_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "モデルの外形の内側に食い込んだ窪みを埋め戻した面の割合（0 なら埋め戻していない）",
            notes: Some(
                "モデルが外形は捉えたが内側を言い切れない商品（segment.uncertain_ratio が大きい）では、\
                 不明の帯を色が決めるので、色の近い場所でフィルが狭い口から商品の内側へ食い込む。\
                 その窪み（切り抜きでは背景になった・口が長辺の 4% より狭い・モデルの外形の内側）を\
                 確定前景として足し、同じ設定で切り直している。足した面は constraints の fg にも\
                 数えられる。致命的な警告が新しく出る切り直しは採らない（そのとき 0）。値は確率マップの\
                 格子で数えた窪みの割合で、利用者の指示が上から戻した画素も含む。モデルが背景と\
                 言い切った穴（囲まれていても）と、画像の端に沿った帯は埋めない。\
                 **mask.contour_roughness は埋め戻しで増えることがある**——あの値は細かいギザギザを\
                 測る量で、えぐれを見ていない。info の segment ブロックには無い（切り抜かないので）",
            ),
        },
        FieldEntry {
            path: "segment.model_path",
            appears_in: both(),
            unit: "path",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に読んだ ONNX のパス",
            notes: Some(
                "--model-path を渡していなければ $KIRI_MODEL_DIR > $XDG_CACHE_HOME/kiri/models > \
                 OS 既定のキャッシュの順に探した結果である。置き場所と取得手順は \
                 kiri model list が返す",
            ),
        },
        FieldEntry {
            path: "settings.segment",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--segment の指定値（off / auto / isnet）",
            notes: Some("**実際に走ったかは settings.segment_ran のほう**を読むこと"),
        },
        FieldEntry {
            path: "settings.segment_ran",
            appears_in: vec!["cutout"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際にモデルが走ったか",
            notes: Some(
                "auto では指定値から読めない——background.uniformity が下限を切っていて、かつ \
                 NOT_SEPARABLE になるか subject.confidence が low のときだけ走る。off なら\
                 必ず false で、そのときの成果物の画素は --segment を足す前と 1 バイトも\
                 変わらない（報告 JSON には subject.source / settings.segment / \
                 settings.segment_ran の 3 つが増える。schema_version は据え置き）。\
                 **例外は --auto で、指定が off（または門が走らせなかった auto）のまま true に\
                 なることがある**——探索しても致命的な警告が残ったとき、--auto が自分でモデルへ\
                 昇格した実行である（optimize.returned が segment。--segment off を明示すれば\
                 昇格しない）",
            ),
        },
        FieldEntry {
            path: "settings.profile",
            appears_in: vec!["cutout"],
            // 値は {name, revision} の組だが、**この項目が答えているのは
            // 「どの profile か」の 1 つである**（revision はその行を一意に
            // する版であって、別の測定値ではない）。list にすると受け手は
            // 要素の並びを数えにきて、text にすると照合してよいものを
            // 照合できないと読む
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "効いた profile の名前と版 {name, revision}",
            notes: Some(
                "--profile を渡したときだけキーごと現れる。渡さない実行の結果 JSON は \
                 --profile を足す前と 1 バイトも変わらない（schema_version は据え置き）。\
                 **条件そのものはここに無い**——長辺・背景・占有率・出典の URL は \
                 kiri schema の profiles[] が name で引ける形で 1 度だけ配る。\
                 **これは指定値である。** profile が実際に決めた値は settings の他の項目と \
                 canvas ブロックが効いた値として語り、明示指定が上書きした項目は \
                 PROFILE_OVERRIDDEN が 1 件ずつ「profile が求めた値」と「実際に効いた値」を\
                 並べて言う。revision は kiri がその規格を写し取った時点で、\
                 **規格が変わっても古い kiri は古い条件で合格を出す**——鮮度はここで判断する",
            ),
        },
        FieldEntry {
            path: "settings.optimize",
            appears_in: vec!["cutout"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--optimize を渡したか",
            notes: Some(
                "true なら settings.tolerance / settings.background_model / applied_bbox は\
                 kiri が探索して選んだ値である（渡した値ではない）。何を試したかは \
                 optimize.candidates[]、選ばれた理由は optimize.chosen.score が言う。\
                 **明示した軸は探索しない**——--tolerance 30 --optimize なら候補の \
                 tolerance は全部 30 になる。false のときの成果物の画素は --optimize を\
                 足す前と 1 バイトも変わらない。--auto が探索へ昇格した実行では false のまま \
                 optimize ブロックが現れる（settings.auto を参照）",
            ),
        },
        FieldEntry {
            path: "settings.auto",
            appears_in: vec!["cutout"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--auto を渡したか",
            notes: Some(
                "true なら、探索するか・解き直すかを kiri が既定の切り抜きの警告から決めている。\
                 既定の結果に致命の警告（NOT_SEPARABLE / FOREGROUND_TOO_SMALL / \
                 FOREGROUND_TOO_LARGE / SUBJECT_TOUCHES_EDGE / BBOX_RECOMMENDED）か品質の警告\
                 （HALO_REMAINS / CONTOUR_ROUGH / RIM_CONTAMINATED）が出たときだけ --optimize の\
                 探索へ昇格し、最後に --edge-repair auto を掛ける。**探索が走ったかは optimize \
                 ブロックの有無が、解き直したかは edge_repair.repaired が言う**（settings.optimize \
                 は指定値なので false のまま）。--tolerance / --bbox / --background-model を 3 つとも\
                 明示した実行は、探索の軸が残っていないので昇格しない。警告の出ない画像の成果物は --auto 無しと \
                 1 バイトも違わず、昇格した実行の成果物は --optimize --edge-repair auto と同じである。\
                 **探索の結果が既定の 1 回を上回らなかったときだけは探索の結果を採らず、\
                 既定の 1 回を返す**（optimize.adopted が false）。致命の警告が残った探索\
                 （OPTIMIZE_NO_CLEAN_CANDIDATE）では、さらにモデル（isnet）へ昇格する——\
                 モデルが示した範囲を既定の設定で切り、既定の 1 回より良ければそれを返す\
                 （settings.segment_ran が true になる。成果物は --segment isnet --edge-repair auto \
                 と同じ）。segment 機能の無い build・モデルが置いていない・--segment off を明示した・\
                 モデルが既に走っている実行では昇格しない。どれを返したかは \
                 optimize.returned（search / segment / default）が言う",
            ),
        },
        FieldEntry {
            path: "optimize.candidates",
            appears_in: vec!["cutout"],
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "試した全候補。並びは探索段（縮小版）の順位のまま",
            notes: Some(
                "**探索が走ったときだけ optimize ブロックごと現れる。** 各候補の \
                 tolerance / bbox / background_model はそのまま --tolerance / --bbox / \
                 --background-model へ写せる（bbox は原寸の画素座標）。2 位のほうが\
                 目的に合うなら、その値を明示指定して回し直せばよい",
            ),
        },
        FieldEntry {
            path: "optimize.candidates[].stage",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "その候補をどの寸法で回したか（search / final）",
            notes: Some(
                "search は縮小版（optimize.searched_at px）を境界処理（refine）抜きで\
                 回した候補で、final は原寸・利用者の設定そのままで回し直した候補である\
                 （指標は原寸の値に上書きされる）。\
                 **search の halo_ratio / contour_roughness / rim_contamination / \
                 touches_edge は参考値で、順位には使っていない**——refine を抜くと縁に\
                 背景が残るため、実測で rim が 4〜6 倍、粗さが 3〜5 倍に膨らみ、しかも\
                 倍率が候補ごとに違う（寸法の換算では戻せない）。外周接触も同じ理由で\
                 search でだけ出る。search の順位を決めるのは NOT_SEPARABLE / \
                 FOREGROUND_TOO_SMALL / FOREGROUND_TOO_LARGE の数 + collapsed と、\
                 refine にも寸法にもほとんど依らない separability だけである。\
                 **2 つの stage の数値を直接比べないこと。** 原寸どうしの比較は final の\
                 候補どうしでだけ成り立つ",
            ),
        },
        FieldEntry {
            path: "optimize.chosen.score.fatal",
            appears_in: vec!["cutout"],
            unit: "count",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "選ばれた候補に残った致命的な警告の数",
            notes: Some(
                "数えるのは NOT_SEPARABLE / FOREGROUND_TOO_SMALL / FOREGROUND_TOO_LARGE / \
                 SUBJECT_TOUCHES_EDGE / BBOX_RECOMMENDED の 5 つ。最後の 2 つは\
                 「前景が外周に接している」という同じ事実の別の読み方なので、同じ重さで数える。\
                 **最終段（stage=final）の順位を決める第 1 項はこの数 + \
                 optimize.candidates[].collapsed** で、崩れは警告 code を持たないぶん\
                 ここには現れない（少ないほど良い）。探索段はこのうち refine に依らない\
                 3 つだけを数える（optimize.candidates[].stage を参照）。\
                 **0 でなくても OPTIMIZE_NO_CLEAN_CANDIDATE が出るとは限らない。** \
                 残ったのが BBOX_RECOMMENDED だけなら出ない——あちらが矩形つきで\
                 次の一手を言っているので、重ねて「撮り直せ」とは言わない。警告が\
                 数えるのは残り 4 つで、その code は warnings[].data.remaining に出る",
            ),
        },
        FieldEntry {
            path: "optimize.candidates[].collapsed",
            appears_in: vec!["cutout"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "同じ列で許容量を 1 段上げたときに、前景比率が 3 割を超えて落ちた候補か",
            notes: Some(
                "列は「同じ bbox・同じ background_model」で、その中を tolerance の昇順に見る。\
                 **淡い色の商品が背景ごと飲まれた候補を捕まえるためにある**——飲まれた結果は \
                 halo_ratio と rim_contamination が減った良い数値として現れ、警告は 1 つも出ない。\
                 順位の上では致命的な警告 1 つと同じ重さで扱うが、score.fatal には足さない",
            ),
        },
        FieldEntry {
            path: "optimize.chosen.score.quality",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "品質の重み和。小さいほど良い（最終段で fatal と unmeasured が同数のときに比べる）",
            notes: Some(
                "rim_contamination / contour_roughness / halo_ratio を、それぞれの警告\
                 しきい値で割って足したもの。**3.0 が「3 つとも警告ちょうど」**にあたり、\
                 0 に近いほど良い。測れなかった項（null）はしきい値ちょうど（1.0）として\
                 数える——0 と扱うと、測れなかった候補が最良として勝ってしまう。\
                 **ただし 1.0 でも足りないので、重み和より先に score.unmeasured\
                 （測れなかった項の数、0-3）を見る。** 診断が 3 つとも null になるのは\
                 たいてい測る対象の境界が無いからで、そういう候補が重み和 2〜3 で\
                 中位に紛れ込む（前景比率 0.0001 のほぼ空のマスクが実際に上位へ来ていた）。\
                 境界を測れる候補は測れない候補に勝つ。同点なら separability（大きいほど\
                 良い）、さらに同点なら小さい tolerance、bbox 無し、auto の順で選ぶ。\
                 **この順序は最終段のもので、探索段は separability だけを見る**\
                 （optimize.candidates[].stage を参照）",
            ),
        },
        FieldEntry {
            path: "optimize.searched_at",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "探索段で使った長辺(px)",
            notes: Some(
                "全候補はこの寸法で、境界処理（refine）抜きに回す。元の長辺がこれより\
                 小さければ元の寸法がそのまま入る。上位の候補だけを原寸で回し直すので、\
                 stage が final の候補の指標は原寸のものである",
            ),
        },
        FieldEntry {
            path: "optimize.adopted",
            appears_in: vec!["cutout"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "成果物が optimize.chosen の候補で切ったものか",
            notes: Some(
                "--optimize の実行では常に true。--auto が昇格した探索の勝者が既定の 1 回を\
                 上回らなかったときだけ false になる。上回らないとは、勝者に致命的な警告が\
                 残った（OPTIMIZE_NO_CLEAN_CANDIDATE）か、商品を飲んだ（collapsed）か、\
                 致命は無いがきれいでもなく、score（fatal → unmeasured → quality → \
                 separability）が既定の 1 回より良くないことを言う。false のときの成果物は\
                 既定の設定で切ったもの（に --edge-repair auto を掛けたもの）で、致命的な警告が\
                 残った探索では、モデル（isnet）が示した範囲を敷いて切ったものになりうる\
                 （settings.segment_ran を参照）。きれいな候補が\
                 無いとき致命の警告どうしの順位は当てにならず、選ばれた候補が 1 回目より\
                 商品を削っていることがあるので、--auto は付けないより悪い結果を返さない。\
                 false のとき settings / applied_bbox / mask は返した結果のもので、\
                 optimize.chosen とは一致しない。探索が選んだ候補を見たければ \
                 --optimize を自分で渡す",
            ),
        },
        FieldEntry {
            path: "optimize.returned",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "成果物の出所（search / segment / default）",
            notes: Some(
                "search は optimize.chosen の候補（optimize.adopted が true）。segment は、\
                 --auto がモデル（isnet）へ昇格し、その範囲を既定の設定で切った結果\
                 （settings.segment_ran が true。成果物は --segment isnet --edge-repair auto \
                 と同じ）。default は既定の設定で切った 1 回。--optimize の実行では常に search。\
                 **settings.segment から推し量らないこと**——--segment auto の門が走らせなかった\
                 後に昇格した実行では、指定値は auto のままである。昇格するのは、探索の結果を\
                 採らず、かつ返す 1 回目に致命的な警告が残るときだけ。default で終わった理由\
                 （モデルを試していない・試したが良くならなかった・走らせられなかった）は \
                 OPTIMIZE_NO_CLEAN_CANDIDATE の data.segment_tried / data.segment_error が言う",
            ),
        },
        // `edge_repair` ブロックは `--edge-repair auto` か `--auto` を渡した実行にしか
        // 現れない（`optimize` と同じ規約）。off の実行の JSON は 1 バイトも動かない
        FieldEntry {
            path: "edge_repair.repaired",
            appears_in: vec!["cutout"],
            unit: "count",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--edge-repair auto / --auto が解き直した窓の数（0 なら成果物は 1 回目のまま）",
            notes: Some(
                "1 回目の切り抜きで CONTOUR_ROUGH か RIM_CONTAMINATED が出たときだけ、その\
                 data.regions を広げた窓で 2 回目を切って差し替える。0 のときの成果物は\
                 --edge-repair off と 1 バイトも違わない——警告が出なかったか、gated_by の\
                 警告が出ていて見送ったか、解き直した結果を reverted_by の警告で\
                 戻したかのどれかである",
            ),
        },
        FieldEntry {
            path: "edge_repair.windows",
            appears_in: vec!["cutout"],
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "解き直した窓（[x1, y1, x2, y2]、両端を含む入力の画素）の並び",
            notes: Some(
                "座標系は applied_bbox と data.regions と同じ（EXIF の向きを適用した後、\
                 --rotate の前の入力画素）。窓は regions の矩形を長辺 1000px 換算で 8px\
                 広げたもので、重なりうる。窓の外の画素は 1 回目のまま、窓の縁から内へ\
                 換算 4px かけて 2 回目へ移る",
            ),
        },
        FieldEntry {
            path: "edge_repair.gated_by",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: true,
            null_means: Some(
                "見送っていない（解き直したか、解き直して reverted_by で戻したか、直す区間が無かった）",
            ),
            warns: vec![],
            gates: None,
            summary: "解き直しを見送らせた警告の code",
            notes: Some(
                "HALO_REMAINS / BBOX_RECOMMENDED / NOT_SEPARABLE / FOREGROUND_TOO_SMALL / \
                 FOREGROUND_TOO_LARGE / SUBJECT_TOUCHES_EDGE のどれか。どれも縁の位置では\
                 なく切り抜きそのものが外れていることを言い、帯を解き直しても直らない\
                 （ベンチでは解き直すと悪化した）。先にその警告の remedy を当てること",
            ),
        },
        FieldEntry {
            path: "edge_repair.reverted_by",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: true,
            null_means: Some("戻していない（解き直しを採ったか、解き直していない）"),
            warns: vec![],
            gates: None,
            summary: "解き直した結果が新たに出したので 1 回目へ戻した、その警告の code",
            notes: Some(
                "gated_by と同じ 6 つの code のどれか。解き直した結果がそれを出すなら、\
                 解き直しが切り抜きを外したことになるので採らない（色で分かれない商品では、\
                 輪郭の内側の帯が背景へ倒れて商品が欠ける）。このとき repaired は 0、\
                 windows は空、after は before と同じで、成果物は --edge-repair off と\
                 1 バイトも違わない。次の手は面の指示（--trimap / --fg-polygon）",
            ),
        },
        FieldEntry {
            path: "edge_repair.before.contour_roughness",
            appears_in: vec!["cutout"],
            unit: "px_at_1000",
            nullable: true,
            null_means: Some("測れる輪郭が無かった（mask.contour_roughness と同じ）"),
            warns: vec![],
            gates: None,
            summary: "1 回目の切り抜きの contour_roughness",
            notes: Some(
                "before と after はどちらも halo_ratio / contour_roughness / rim_contamination\
                 の 3 つを mask.* と同じ定義・同じ丸めで持つ。after は mask.* そのもので、\
                 before は解き直す前の 1 回目の値である",
            ),
        },
        FieldEntry {
            path: "edge_repair.after.contour_roughness",
            appears_in: vec!["cutout"],
            unit: "px_at_1000",
            nullable: true,
            null_means: Some("測れる輪郭が無かった（mask.contour_roughness と同じ）"),
            warns: vec![],
            gates: None,
            summary: "差し替えた後の contour_roughness（mask.contour_roughness と同じ値）",
            notes: None,
        },
        FieldEntry {
            path: "settings.shadow",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "落ち影を合成したか（off / synth）",
            notes: Some(
                "**--shadow-tolerance とは向きが逆である。** あちらは実写に写っている影を背景として\
                 消す側で、こちらは消した後のアルファから影を作り直す側になる。off（既定）なら\
                 成果物の画素は --shadow を足す前と 1 バイトも変わらず、shadow ブロックも現れない\
                 （schema_version は据え置き）。実際に効いたずらし量とぼかしは shadow.offset / \
                 shadow.blur のほう",
            ),
        },
        FieldEntry {
            path: "settings.reflect",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "商品の鏡像を下に敷いたか（off / on）",
            notes: Some(
                "**--shadow とは写すものが違う。** 影は最終アルファを --shadow-color で塗る段だが、\
                 反射は商品の画素（RGB も）をそのまま写す段で、色を指定するノブは無い。\
                 off（既定）なら成果物の画素は --reflect を足す前と 1 バイトも変わらず、\
                 reflect ブロックも現れない（schema_version は据え置き）。実際に効いた高さと\
                 隙間は reflect.height / reflect.gap のほう。併用すると層は\
                 「下地 → 影 → 反射 → 商品」の順で、反射の材料は商品だけである\
                 （影を写した反射にはならない）",
            ),
        },
        FieldEntry {
            path: "settings.rotate",
            appears_in: vec!["cutout"],
            // **数値か "auto" の union である。** 受け手が値を照合してよいかが
            // ここで変わるので、deg のまま配ると「必ず数値」と読まれる
            unit: "deg_or_auto",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--rotate の指定値（度、または auto）",
            notes: Some(
                "**指定値である。** 実際に効いた角度は rotate.angle のほうで、回らなかった指定\
                 （0 と 360、それに適用しなかった auto）では rotate ブロックごと現れない。\
                 auto は subject.level_rotation をそのまま適用する指示で、subject.confidence が \
                 high、level_rotation が測れ、かつ subject.level_fill_ratio が 0.85 以上の\
                 ときだけ効く。効かなかったときは 0 度のまま \
                 ROTATE_AUTO_SKIPPED が出て、data.reason が no_subject / low_confidence / \
                 not_measurable / not_rectangular のどれかを言う。**分解能は 0.1〜0.5 度で、0.5 度を下回る差を\
                 有意と読んではならない**（kiri rotate --angle に auto は無い——切り抜きを\
                 通らないので subject を測っていない）",
            ),
        },
        FieldEntry {
            path: "shadow.offset",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "影を実際にずらした量 [dx, dy]",
            notes: Some(
                "**指定値ではない。** --shadow-offset は長辺 1000px 換算で、基準は最終画像の長辺\
                 （--canvas があればキャンバスの長辺、無ければ --rotate まで済ませた画像の長辺。\
                 --rotate を渡さなければ元画像の長辺と同じ）である。24.5MP の素材に既定の \
                 0,12 を渡すと 0,69 になる。負値は上・左へ出したことを意味する",
            ),
        },
        FieldEntry {
            path: "outputs[].path",
            appears_in: vec!["convert", "resize", "rotate", "cutout"],
            unit: "path",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "この派生を書き出した先（--dry-run ならファイルは無い）",
            notes: Some(
                "**outputs[] は派生ごとに 1 要素である**（schema_version 2）。--derive / \
                 --sizes / --formats / --naming のどれも渡さない実行では 1 要素で、値は \
                 --output そのものになる。順序は指定した順で、--sizes と --formats を\
                 併せたときは size が外・format が内の直積になる（--naming の {index} と\
                 同じ番号）。\
                 **派生ごとに出うる警告は、どれも data.output で「どの出力の話か」を名乗る**\
                 ——ALPHA_FLATTENED / QUALITY_REDUCED / MAX_BYTES_UNREACHABLE / \
                 ICC_NOT_EMBEDDED / UPSCALED / DRY_RUN_OUTPUT_EXISTS の 6 つで、\
                 1 実行に複数回出うるので、どの出力の話かはその値で引く。\
                 値は outputs[].path か、--manifest のパスである——目録も\
                 上書きの規約に従うので、--dry-run で既にあれば \
                 DRY_RUN_OUTPUT_EXISTS がそのパスを名乗る。\
                 UPSCALED だけは data.output を持たないことがある。\
                 **持たないものは出どころが違う**——kiri resize --allow-upscale \
                 そのものの拡大は最終画像に起きたことで、派生ごとの事象ではない。\
                 派生のリサイズで出たものは持つので、data.output の有無が\
                 そのまま出どころの区別になる",
            ),
        },
        FieldEntry {
            path: "outputs[].role",
            appears_in: vec!["convert", "resize", "rotate", "cutout"],
            unit: "enum",
            nullable: true,
            null_means: Some("この派生に --derive の role を書かなかった（役目を付けていない）"),
            warns: vec![],
            gates: None,
            summary: "この派生の役目（--derive の role にそのまま書いた文字列）",
            notes: Some(
                "kiri は中身を解釈しない。配信側が outputs[] のどれを使うかを選ぶための札で、\
                 thumb / hero のような綴りを自由に置ける。--naming の {role} で\
                 ファイル名にも使える（役目を持たない派生があるのに書くと \
                 INVALID_NAMING_TEMPLATE で断る）。**キーは常に出す**ので、null は\
                 「役目を付けなかった」を意味し、キーが無ければ schema_version 1 の\
                 古い kiri で走ったことを意味する",
            ),
        },
        FieldEntry {
            path: "outputs[].icc",
            appears_in: vec!["convert", "resize", "rotate", "cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "出力が色空間をどう名乗っているか（embedded / nclx / none）",
            notes: Some(
                "**outputs[] は派生ごとに 1 要素である**（schema_version 2）。名乗りは形式で\
                 変わるので、AVIF と PNG を同時に書く実行ではここが要素ごとに違う。\
                 embedded は PNG の iCCP、JPEG の APP2、WebP の ICCP のどれかに sRGB の ICC を埋めた。nclx は AVIF で、\
                 ICC ではなく AV1 の色情報（BT.709 の原色と sRGB の転送特性）で sRGB を名乗る——\
                 colr ボックスは既定値と同じなので省かれ、コンテナには現れない。none は何も名乗って\
                 いない。--no-color-convert で画素を sRGB へ変換しなかったときだけこうなり、\
                 ICC_NOT_EMBEDDED が理由を言う（AVIF はそのときも nclx のまま）。--dry-run でも\
                 実際にエンコードした結果を言う",
            ),
        },
        FieldEntry {
            path: "outputs[].quality_used",
            appears_in: vec!["convert", "resize", "rotate", "cutout"],
            // 0-100 の品質は既存のどの綴りでもない。`ratio` と名乗ると 0.0-1.0 に
            // 読めてしまうので、`delta_e` / `px_at_1000` と同じく専用の綴りを置く
            unit: "quality",
            nullable: true,
            null_means: Some(
                "PNG と WebP（kiri は lossless のみ書く）は無損失で品質を持たない（--quality も --max-bytes も効かない）",
            ),
            // **しきい値では出ない警告なので warns には載せない。**
            // ここは「この値がいくつを超えたら鳴るか」を配る欄で、
            // QUALITY_REDUCED / MAX_BYTES_UNREACHABLE はどちらも
            // 「--max-bytes に収まったか」で決まる。notes で名指しする
            warns: vec![],
            gates: None,
            summary: "実際に使った品質（--quality の指定値、--max-bytes で落としたならその段）",
            notes: Some(
                "**outputs[] は派生ごとに 1 要素である**（schema_version 2）。--derive で\
                 派生ごとに quality / max_bytes を変えれば、ここも要素ごとに違う値になる。\
                 --max-bytes が無ければ --quality の指定値がそのまま出る。収まらなかったときは\
                 固定の梯子 85 / 75 / 65 / 55 / 45 / 35 / 25 のうち --quality より小さい段を\
                 上から試し、最初に収まった段がここに出て QUALITY_REDUCED が落とした事実を言う。\
                 **下限まで降りても届かなければ要求品質のものを書く**ので、ここは --quality の\
                 指定値に戻り、MAX_BYTES_UNREACHABLE が未達を言う（成果物は残り、終了コードも\
                 変わらない）。段は時刻にもタイムアウトにも依存しないので、同じ入力からは\
                 毎回同じ値が出る。--dry-run でも実際にエンコードした結果である",
            ),
        },
        FieldEntry {
            path: "outputs[].attempts",
            appears_in: vec!["convert", "resize", "rotate", "cutout"],
            unit: "count",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "この出力をエンコードした回数",
            notes: Some(
                "**outputs[] は派生ごとに 1 要素で、ここはその 1 本ぶんの回数である**\
                 （schema_version 2）。実行全体の費用を見るなら全要素の和を取ること。\
                 --max-bytes が無ければ必ず 1 である。探索が走ると、要求品質の 1 回に\
                 降りた段の数が積む（既定の --quality 90 なら降りる段は 85 から下の 7 つで\
                 最大 8 回。既定が梯子の最上段 85 より上にあるので、**これが上限でもある**\
                 ——--quality 100 でも 8 回を超えない）。PNG と WebP は品質を持たず\
                 段を降りないので --max-bytes を渡しても 1 のまま。**時間の見積もりに使える\
                 唯一の値**で、24.5MP の AVIF では 1 回あたり数秒かかる。\
                 --optimize と併せても掛け算にはならない——候補はマスクの指標で選ばれ、\
                 エンコードするのは決まった 1 枚だけなので、この回数は探索の後ろに 1 度だけ積む",
            ),
        },
        FieldEntry {
            path: "outputs[].source_rect",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "入力のどの矩形がこの出力に写ったか（[x1, y1, x2, y2]、両端を含む入力の画素）",
            notes: Some(
                "content_rect と組で読む。座標系は applied_bbox と警告の data.regions と同じ\
                 （EXIF の向きを適用した後、--rotate の前の入力画素）なので、regions の\
                 矩形を出力の上に描くのに使う。キャンバスが無ければ入力の全面、あれば\
                 キャンバスへ載せるために切り詰めた範囲で、派生のリサイズが cover で\
                 切り取った分はここも詰める。**--rotate で回した実行ではキーごと出ない**\
                 ——0 度以外の回転は矩形を矩形へ写さないので、2 つの矩形の組では言えない\
                 （回したことは rotate ブロックが言う）。--manifest の目録の outputs[] にも\
                 同じ値が載る（目録の要素は結果 JSON とまったく同じ）",
            ),
        },
        FieldEntry {
            path: "outputs[].content_rect",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "source_rect が写った出力の矩形（[x1, y1, x2, y2]、両端を含む出力の画素）",
            notes: Some(
                "写像は軸ごとの一様な拡縮で、入力の画素 x は出力の \
                 c.x1 + (x - s.x1) × (c.x2 - c.x1 + 1) / (s.x2 - s.x1 + 1) に来る\
                 （s が source_rect、c がこれ。y も同じ）。キャンバスでは canvas.offset から\
                 canvas.content の寸法の矩形で、派生のリサイズはその上に掛かる。端は外側へ\
                 丸めるので 1px 未満の食い違いはありうる。出ない条件は source_rect と同じ",
            ),
        },
        // `color` ブロックは `--white-balance` / `--exposure` のどちらかに
        // `auto` を渡した実行にしか現れない（`optimize` / `shadow` と同じ規約）。
        // **要求したモードもここが持つ**——`settings` へ足すと、正規化を
        // 使わない既定の実行の JSON にまで項目が増える
        FieldEntry {
            path: "color.white_balance",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "要求した白点の正し方（auto / off）",
            notes: Some(
                "**要求値であって効いた値ではない。** 効いたかどうかは status と gain が言う\
                 ——段ごとに落ちることがあるので（色かぶりは直ったが露出は断った、など）、\
                 auto を渡したことから当たったことは導けない。off でもこのブロックが出るのは、\
                 --exposure auto だけを渡した実行があるためである",
            ),
        },
        FieldEntry {
            path: "color.exposure",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "要求した露出の正し方（auto / off）",
            notes: Some("color.white_balance と同じ規約で、要求値である"),
        },
        FieldEntry {
            path: "color.status",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            // **warns には載せない。** `skipped` は「しきい値をまたいだ」結果では
            // なく 4 通りの理由（`data.reason`）の総称で、`threshold` に書く数が無い
            warns: vec![],
            gates: None,
            summary: "applied（画素が動いた） / no_change（すでに正しかった） / skipped（当てられなかった）",
            notes: Some(
                "**no_change と skipped は別である。** no_change は背景がすでに中性で狙いの\
                 明るさだったということで、直すものが無い（警告も出ない）。skipped は門が\
                 閉じたということで、WHITE_BALANCE_SKIPPED / EXPOSURE_SKIPPED が理由を言う。\
                 **片方の段だけが落ちた実行は applied である**——絵は変わっているので、\
                 落ちた段は警告のほうで読む",
            ),
        },
        FieldEntry {
            path: "color.source",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "白点をどこから測ったか（field / flat）",
            notes: Some(
                "field は照明場の格子セルの線形 RGB のチャンネル中央値、flat は外周の\
                 中央値 1 色。**background.model と食い違うことがある**（異常ではない）\
                 ——こちらは正規化**前**の画素から測った見立て、あちらは正規化**後**の\
                 画素から測り直した見立てで、--background-model auto の分岐は\
                 background.uniformity で決まる。対角ゲインは Lab 距離を変えるので、\
                 分岐の境目にいる素材では前後で裏返りうる。どちらのモデルが切り抜きに\
                 効いたかは background.model のほうが言う",
            ),
        },
        FieldEntry {
            path: "color.white_point",
            // 3 要素の数の並びに対して既存の語彙が持っているのは `list` である。
            // **`srgb` を新設しない**——この 1 項目のためだけに 3 つ目の新しい
            // 綴りを契約へ足すことになり、値の読み方は notes で足りる
            appears_in: vec!["cutout"],
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "推定した白点 [R, G, B]（sRGB 8bit。background.rgb と同じ形）",
            notes: Some(
                "**status が skipped でも入る。** 断った理由を数で言うためで、\
                 どんな色を白として測ったのかが分からないと次の一手が決まらない。\
                 当てた実行では、この色が (Y,Y,Y) の無彩色へ移る",
            ),
        },
        FieldEntry {
            path: "color.white_point_shift",
            appears_in: vec!["cutout"],
            unit: "delta_e",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "白点と同輝度の無彩色との ΔE76（当てる前）",
            notes: Some(
                "**中性度の門が見た数そのものである**（Lab の C* と同じ値になる——同輝度の\
                 無彩色は a*=b*=0 で L* が白点と一致するため）。これが上限を超えると\
                 WHITE_BALANCE_SKIPPED（reason=not_neutral）になる。小さいほど背景が\
                 もともと無彩色だったということで、0 に近ければ白点を当てても絵は変わらない",
            ),
        },
        FieldEntry {
            path: "color.gain",
            appears_in: vec!["cutout"],
            // **新しい unit である。** 線形 RGB へ掛ける倍率で、ratio（0-1 の
            // 割合）とも quality とも値域が違う。同じ綴りへ寄せると、受け手は
            // 「1.02」を割合として読んで 102% と解釈する
            unit: "gain",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に掛けた合成ゲイン [R, G, B]（線形）",
            notes: Some(
                "白点のゲインと露出のスカラーを掛け合わせた 1 つの対角ゲインである。\
                 当てなかったなら [1, 1, 1]。**3 つの積から露出が効いたかは読めない。**\
                 白点が保つのは輝度（係数つきの重み付き和）であって積ではないので、\
                 白点だけを当てた実行でも積は 1 から離れる。露出が効いたかは\
                 color.exposure_stops が 0 かどうかで見ること",
            ),
        },
        FieldEntry {
            path: "color.exposure_stops",
            appears_in: vec!["cutout"],
            // **新しい unit である。** 2 の対数なので、px でも ratio でもない。
            // 0 が「動かしていない」を意味する点も他の語彙と違う
            unit: "stops",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "露出で動かした段数（log2(k)）",
            notes: Some(
                "正なら明るくした、負なら暗くした。0 は「当てなかった」か「すでに狙いに\
                 乗っていた」のどちらかで、どちらかは EXPOSURE_SKIPPED が出ているかで分かる。\
                 **背景の明度が狙いより高い素材では負になる**——正規化は持ち上げるだけの\
                 段ではない",
            ),
        },
        FieldEntry {
            path: "color.clipped_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "正規化で新たに白へ飽和した（線形の 1.0 を超えた）画素の割合",
            notes: Some(
                "数えるのは**線形値が 1.0 を超えた**画素で、8bit へ丸めた結果が 255 になった\
                 画素とは厳密には一致しない（線形 0.9923 以上は丸めで 255 になる）。\
                 守りたいのは「情報が失われた量」で、超えた分は二度と戻らないのに対し、\
                 丸めで 255 に乗った画素は元の値をまだ保っている。\
                 **元から 255 だったチャンネルも数えない**——張り付きは元の露出の結果で、\
                 正規化の責任ではない（数えると白飛びした素材では門が常に閉じて色かぶりも\
                 直せなくなる）。これが予算を超えるゲインは当てずに WHITE_BALANCE_SKIPPED / \
                 EXPOSURE_SKIPPED（reason=would_clip）を返すので、**ここに出るのは予算内に\
                 収まった値だけ**である（断られた量は警告の data.clipped_ratio のほう）",
            ),
        },
        FieldEntry {
            path: "rotate.angle",
            // `kiri rotate` と `cutout --rotate` が同じブロックを返す。
            // 順序を固定したいなら後者を使う
            // （`docs/commands/05-5-finishing.md` の「切り抜いた後に回す」）
            appears_in: vec!["cutout", "rotate"],
            unit: "deg",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に適用した時計回りの角度",
            notes: Some(
                "**指定値ではない。** -90 と 270 と 630 は同じ操作なので [0, 360) へ正規化した\
                 値が入る。回らない指定（0 と 360）では rotate ブロックごと現れない——\
                 渡した値は settings.rotate のほうが常に持つ。cutout では mask / background / \
                 subject の座標は**回す前**のものである",
            ),
        },
        FieldEntry {
            path: "rotate.resampled",
            appears_in: vec!["cutout", "rotate"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "画素を補間し直したか",
            notes: Some(
                "90 度単位なら false で、色は 1 バイトも変わらない（入れ替えだけで回る）。\
                 true なら Catmull-Rom で引き直しており、四隅に透過の余白が出る",
            ),
        },
        FieldEntry {
            path: "shadow.blur",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "影に実際に掛けたぼかしの σ",
            notes: Some(
                "shadow.offset と同じく長辺 1000px 換算からの掛け戻し。0 ならぼかしていない。\
                 箱型フィルタ 3 回の近似なので、値をいくつにしても所要時間は変わらない",
            ),
        },
        FieldEntry {
            path: "shadow.bounds",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: true,
            null_means: Some("影が 1 画素も残らなかった。矩形が空（面積 0）ではない"),
            warns: vec![],
            gates: None,
            summary: "影のアルファが 0 より大きい画素の外接矩形 [x1, y1, x2, y2]",
            notes: Some(
                "商品ではなく影の占める範囲である。--shadow-opacity 0 や、ずらし量が画像より\
                 大きいときに null になる。どちらだったかは shadow.clipped が分ける\
                 （前者は false、後者は true）",
            ),
        },
        FieldEntry {
            path: "shadow.clipped",
            appears_in: vec!["cutout"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "影の一部が画像（またはキャンバス）の外にあるか",
            notes: Some(
                "**最終の影のアルファで決める。** ずらしただけで画像の外へ落ちた画素があるか、\
                 外周の 1 列・1 行に影が残っている（= その先へ続いていた）ときに true になる。\
                 ぼかしの台が縁を跨いだかどうかでは決めない——箱型の台は約 3σ あるので、\
                 裾が丸めで消えている場合まで true になってしまう。\
                 **shadow.bounds が null でも true になりうる**——ずらし量が画像より大きければ\
                 影は 1 画素も残らないが、それは「影を置かなかった」のではなく「全部はみ出した」\
                 である。--shadow-opacity 0 は影を置かない指定なので必ず false。\
                 true のときに影を収めたければ --canvas を広げるか、--shadow-offset / \
                 --shadow-blur を小さくする——**商品は影のために動かさない**ので、kiri が\
                 勝手に縮めることはない",
            ),
        },
        FieldEntry {
            path: "reflect.height",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "要求した反射の高さを実寸へ掛け戻した px",
            notes: Some(
                "**指定値でも、実際に敷いた行数でもない。** --reflect-height は長辺 1000px 換算で、\
                 基準は最終画像の長辺（--canvas があればキャンバスの長辺、無ければ --rotate まで\
                 済ませた画像の長辺）。ここに出るのはその掛け戻しである。\
                 **実際に占めた範囲は reflect.bounds で読むこと**——写せる行は商品のアルファの\
                 下端より上にある分しかなく、足元の数行は減衰が 8bit の丸めで 0 になるので、\
                 bounds の高さはこれより小さいのが普通である（収まりきらなければ \
                 reflect.clipped も true になる）",
            ),
        },
        FieldEntry {
            path: "reflect.gap",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "要求した隙間を実寸へ掛け戻した px",
            notes: Some(
                "reflect.height と同じく長辺 1000px 換算からの掛け戻し。0 なら商品の真下から\
                 続く。隙間が画像の外まで届けば反射は 1 画素も残らず、reflect.bounds が null で\
                 reflect.clipped が true になる",
            ),
        },
        FieldEntry {
            path: "reflect.opacity",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "商品に接する側（反射の 1 行目）の不透明度",
            notes: Some(
                "**反射の中で一様ではない。** ここに出るのは商品に接する側の濃さで、足元へ\
                 向かって 0 まで線形に薄まる（j 行目の係数は (height - j) / height）。0 は\
                 「反射を敷かない」指定なので、reflect.bounds は null で reflect.clipped は\
                 必ず false になる",
            ),
        },
        FieldEntry {
            path: "reflect.bounds",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: true,
            null_means: Some("反射が 1 画素も残らなかった。矩形が空（面積 0）ではない"),
            warns: vec![],
            gates: None,
            summary: "反射のアルファが 0 より大きい画素の外接矩形 [x1, y1, x2, y2]",
            notes: Some(
                "商品ではなく反射の占める範囲である。--reflect-opacity 0 / --reflect-height 0 や、\
                 隙間が画像より大きいときに null になる。どちらだったかは reflect.clipped が\
                 分ける（前者は false、後者は true）",
            ),
        },
        FieldEntry {
            path: "reflect.clipped",
            appears_in: vec!["cutout"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "反射の一部が画像（またはキャンバス）の外にあるか",
            notes: Some(
                "**最終の反射のアルファで決める**（shadow.clipped と同じ規約）。真になるのは \
                 (a) インクの出る行が画像の外へ落ちた、(b) 下端の行に反射が残っている\
                 （= その先へ続いていた）、(c) 左右の 1 列に反射が残っている、の 3 つ。\
                 **(c) は切られたことを意味しない。** 反射は横へ広がらないので、左右にインクが\
                 残るのは商品が画像の左右の縁に触れているという意味であり、1 画素も切られて\
                 いなくても true になる（--shadow の offset 0,0 とまったく同じ振る舞い）。\
                 縦に収まっているかを知りたければ reflect.bounds の y2 を画像の高さと\
                 突き合わせること。**reflect.bounds が null でも true になりうる**——隙間が\
                 画像より大きければ反射は 1 画素も残らないが、それは「敷かなかった」のではなく\
                 「全部はみ出した」である。--reflect-opacity 0 と --reflect-height 0 は敷かない\
                 指定なので必ず false。true のときに収めたければ --canvas を広げるか、\
                 --reflect-height / --reflect-gap を小さくする——**商品は反射のために動かさない**\
                 ので、kiri が勝手に縮めることはない",
            ),
        },
        FieldEntry {
            path: "mask.foreground_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![
                FieldThreshold {
                    code: WarningCode::ForegroundTooSmall,
                    operator: "lt",
                    threshold: MIN_FOREGROUND_RATIO,
                },
                FieldThreshold {
                    code: WarningCode::ForegroundTooLarge,
                    operator: "gt",
                    threshold: MAX_FOREGROUND_RATIO,
                },
            ],
            gates: None,
            summary: "前景が画像全体に占める割合",
            notes: Some(
                "どれだけ残ったかしか言わず、その輪郭が妥当かは何も語らない。妥当さは \
                 mask.separability が言う",
            ),
        },
        FieldEntry {
            path: "mask.separability",
            appears_in: vec!["cutout"],
            unit: "delta_e",
            nullable: true,
            null_means: Some("測れる境界が無かった。0（色差が無い）ではない"),
            warns: vec![],
            gates: None,
            summary: "切り抜き境界の内側で測った、商品と**効いたモデルの背景**との色差の中位値",
            notes: Some(
                "background.residual.p50 を下回ると NOT_SEPARABLE が出る。固定のしきい値ではなく\
                 画像ごとの値と比べるので、ここには threshold を載せられない。**分子と分母は\
                 同じモデルで測る**——model が field ならここも場に対する色差で、比べる相手も\
                 場に対する分布である（model が flat ならどちらも 1 色に対する値になる）",
            ),
        },
        FieldEntry {
            path: "mask.halo_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: true,
            null_means: Some("測る境界が無かった。0（縁が残っていない）ではない"),
            warns: vec![FieldThreshold {
                code: WarningCode::HaloRemains,
                operator: "gt",
                threshold: diagnostics::HALO_WARN,
            }],
            gates: None,
            summary: "境界近傍で不透明なのに、元の色が局所背景と見分けがつかない画素の割合",
            notes: Some(
                "白い下地では見えず、黒や色付きの下地に載せて初めて輪郭の光として現れる。\
                 参照にする局所背景は背景モデルと矛盾しないものだけから採る——\
                 輪郭の色差が tolerance を下回る素材ではフィルが商品の外縁を食い、\
                 その跡を参照にすると残った商品が「背景色のまま」と数えられる。\
                 **警告が出たときは data.regions が場所を言う。** 同じ指標を格子セル\
                 （長辺 1000px 換算で 64px）ごとに測り直し、しきい値を越えたセルを束ねた\
                 区間を悪い順に最大 5 個、bbox（applied_bbox と同じ入力の画素）・\
                 normalized_bbox（--bbox <値> --normalized へそのまま渡せる）・score\
                 （その区間での同じ指標の値）で返す。警告が出なければ regions も出ない",
            ),
        },
        FieldEntry {
            path: "mask.edge_width",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: true,
            null_means: Some("遷移を 1 本も追えなかった。0（幅が無い）ではない"),
            warns: vec![],
            gates: None,
            summary: "境界法線方向にアルファが 0.9 から 0.1 へ落ちるまでの幅の中位値",
            notes: Some(
                "1〜3 なら鮮鋭。大きい値がそのまま欠陥ではなく、8px かけて溶ける素材では 6.5 が\
                 正解である。鮮鋭なはずの輪郭で 6 を超えたらぼやけていると読む",
            ),
        },
        FieldEntry {
            path: "mask.contour_roughness",
            appears_in: vec!["cutout"],
            unit: "px_at_1000",
            nullable: true,
            null_means: Some("測れる輪郭が無かった。0（完全に滑らか）ではない"),
            warns: vec![FieldThreshold {
                code: WarningCode::ContourRough,
                operator: "gt",
                threshold: diagnostics::CONTOUR_ROUGH_WARN,
            }],
            gates: None,
            summary: "二値輪郭が、それを滑らかにした参照輪郭からどれだけ離れているかの平均",
            notes: Some(
                "長辺 1000px へ縮めたときの px で報告する。納品先がその寸法だからで、20MP の \
                 1px は縮めると 0.18px になって見えない。参照は自分自身を σ = 2px（換算）で\
                 ぼかして 0.5 で再二値化したもので、距離は 1px 刻みのチャンファー。画素ごとの\
                 距離は平滑化が届く距離（箱ぼかし 3 回ぶんの 3r、換算 6px 相当）で頭打ちに\
                 してから平均するので、値の上限もそこで決まる。幅 3px 級の細部（ストラップ、\
                 ひも）は平滑化参照から消えるため、粗さとして数える側に入る。\
                 **この値は蛇行だけを見る。** 輪郭が滑らかなまま違う場所にある切り抜き\
                 （実写の照明勾配 + 既定値で、輪郭が真の位置から 59.7px ずれているのに \
                 0.19）はここには出ない。それを捕まえるのは BBOX_RECOMMENDED / \
                 RIM_CONTAMINATED / HALO_REMAINS で、両方を見ること。\
                 **警告が出たときは data.regions が場所を言う。** 同じ指標を格子セル\
                 （長辺 1000px 換算で 64px）ごとに測り直し、しきい値を越えたセルを束ねた\
                 区間を悪い順に最大 5 個、bbox（applied_bbox と同じ入力の画素）・\
                 normalized_bbox（--bbox <値> --normalized へそのまま渡せる）・score\
                 （その区間での同じ指標の値）で返す。警告が出なければ regions も出ない。\
                 **警告が出たときは data.parts が内訳も言う。** 輪郭画素を主輪郭と細部\
                 （面積が長辺 1000px 換算で 289px² に満たない島と、外周に届かない同じ\
                 大きさの穴の縁）に分け、outline（主輪郭だけの粗さ）・detail（細部だけの\
                 粗さ）・detail_share（輪郭画素のうち細部の割合）で返す。\
                 contour_roughness = outline × (1 − detail_share) + detail × detail_share。\
                 outline がしきい値以下なら、値を持ち上げているのは縁に散った粒であって、\
                 輪郭そのものは滑らかである。該当する画素が無い側は null、マスクが\
                 細かく砕けているか画像がごく小さくて分けられなければ parts ごと null。\
                 **細部は --cleanup では消えない**——島は半透明の画素で商品とつながって\
                 いて掃除からは商品の一部に見え、穴は掃除の対象ではない。だから内訳に \
                 hint は付かない",
            ),
        },
        FieldEntry {
            path: "mask.rim_contamination",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: true,
            null_means: Some(
                "帯が無かったか、帯の半分以上で判定できなかった。0（汚染が無い）ではない",
            ),
            warns: vec![FieldThreshold {
                code: WarningCode::RimContaminated,
                operator: "gt",
                threshold: diagnostics::RIM_CONTAMINATION_WARN,
            }],
            gates: None,
            summary: "境界の内側の帯で、元の色が局所前景より局所背景に近い画素の割合",
            notes: Some(
                "halo_ratio が見落とすものを見る。あちらは「局所背景と ΔE≤3」という絶対的な\
                 基準なので、繊維のばらつきが ΔE 5〜10 ある不織布では張り付いた繊維が数から\
                 漏れる。こちらは線形 RGB で、局所前景・局所背景それぞれの散らばり（σ）で\
                 正規化した距離を比べるので、背景のばらつきが大きくても「その色は背景\
                 テクスチャの範囲内か」を問える。分母は判定できた画素である——2 つの分布が\
                 散らばりの中で重なる画素（淡色商品 × 白背景）は判定しないので、帯の\
                 半分以上が判定できなければ値ではなく null を返す。マスクが背景を大きく\
                 飲み込んでいるときは局所前景そのものが背景になるので、値は正解より小さく\
                 出る（BBOX_RECOMMENDED や HALO_REMAINS が同時に出ていたらそちらを先に読む）。\
                 **警告が出たときは data.regions が場所を言う。** 同じ指標を格子セル\
                 （長辺 1000px 換算で 64px）ごとに測り直し、しきい値を越えたセルを束ねた\
                 区間を悪い順に最大 5 個、bbox（applied_bbox と同じ入力の画素）・\
                 normalized_bbox（--bbox <値> --normalized へそのまま渡せる）・score\
                 （その区間での同じ指標の値）で返す。警告が出なければ regions も出ない",
            ),
        },
        FieldEntry {
            path: "quality.measured_on",
            appears_in: both(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "素材の出来を測った商品の領域をどこから取ったか（mask / subject / image）",
            notes: Some(
                "cutout は最終マスクの前景（mask.* と同じマスク）、info は subject の矩形\
                 （confidence が high のとき）か画像全体（image）。kiri lint も同じ測り方で\
                 警告だけを出し（アルファがあれば alpha、無ければ image）、passed には入れない\
                 ——規格の合否と素材の出来は別物である。**quality.* は素材（入力の画素）\
                 そのものの出来で、切り方では動かない。** 直す手は kiri の外（撮り直し・\
                 元ファイル）にあるので、--fail-on default にも --optimize の門にも入らない。\
                 見たいときは --fail-on blurred_share>0.25 のように明示する",
            ),
        },
        FieldEntry {
            path: "quality.edge_count",
            appears_in: both(),
            unit: "count",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "立ち上がり幅を測ったエッジの本数",
            notes: Some(
                "段差が輝度 40 以上あるエッジだけを数える。0 なら edge_spread と blurred_share \
                 は null で、ぼけの警告は出ない（模様の無い白い商品が白い背景に載っていると\
                 ここが 0 になる。測れないことを合格と混ぜない）",
            ),
        },
        FieldEntry {
            path: "quality.edge_spread",
            appears_in: both(),
            unit: "px_at_1000",
            nullable: true,
            null_means: Some("測れるエッジが 1 本も無かった。0（鋭い）ではない"),
            warns: vec![],
            gates: None,
            summary: "商品の強いエッジの 10–90% の立ち上がり幅の中位値（cutout は前景の内側のエッジだけ）",
            notes: Some(
                "長辺 1000px へ縮めたときの px。鮮明な実写で 0.8 前後、σ 1px（長辺 1000px \
                 換算）のガウスぼかしで 2.5 前後になる。**分散や勾配の強さではなく幅を測る**\
                 ——模様の無い商品は鮮明でも勾配が小さい。全体の中位値なので、商品の一部だけが\
                 ぼけている（被写界深度）ときはここは小さいままで、blurred_share と \
                 SOURCE_BLURRY の data.regions が言う。**cutout と lint（アルファ）は輪郭そのものを\
                 数えない**——前景の縁から測った面で 4px 内側のエッジだけを数える。輪郭の外側の\
                 半分は背景で、背景だけがぼけた素材で輪郭が広がって見えるため。info の矩形と\
                 画像全体は輪郭も背景も数える",
            ),
        },
        FieldEntry {
            path: "quality.edge_spread_px",
            appears_in: both(),
            unit: "px",
            nullable: true,
            null_means: Some("測れるエッジが 1 本も無かった"),
            warns: vec![],
            gates: None,
            summary: "edge_spread と同じ中位値を素材の px で",
            notes: Some(
                "大きな素材は整数倍の箱で長辺 1500〜3000px へ縮めてから測るので、鮮明な\
                 素材でも 1.5 × 縮めた倍率 px ほどになる（24.5MP で 4〜5px）。撮り直しの\
                 判断には、どれだけ縮めれば気にならなくなるかが要るので両方を返す",
            ),
        },
        FieldEntry {
            path: "quality.blurred_share",
            appears_in: both(),
            unit: "ratio",
            nullable: true,
            null_means: Some(
                "エッジを 16 本以上持つセルが 4 つに満たなかった。0（ぼけていない）ではない",
            ),
            warns: vec![FieldThreshold {
                code: WarningCode::SourceBlurry,
                operator: "gt",
                threshold: crate::quality::BLURRED_SHARE_WARN,
            }],
            gates: None,
            summary: "商品の領域のセルのうち、ぼけているセルの割合",
            notes: Some(
                "セルは長辺 1000px 換算で 64px の格子（mask.* の data.regions と同じ）。\
                 エッジを 16 本以上持つセルだけを数え、そのうち半分を超えるエッジが\
                 「長辺 1000px 換算で 2px を超え、かつ測った面（素材を整数倍で縮めた面）で\
                 3.5px を超える」幅を持つ\
                 セルをぼけていると呼ぶ。後ろの条件は小さい素材を守る——縮めただけの鮮明な\
                 素材も、スマートフォンの写真を拡大縮小せずに切り出した素材（画素の単位で\
                 2.5〜3px ある）も、換算の幅は大きく出る。**SOURCE_BLURRY が出たときは \
                 data.regions が場所を言う**——ぼけているセルを束ねた区間を悪い順に最大 \
                 5 個、bbox・normalized_bbox・score（区間の中でぼけているエッジの割合）・\
                 edge_spread / edge_spread_px（区間の中の幅の中位値）で返す",
            ),
        },
        FieldEntry {
            path: "quality.effective_long_side",
            appears_in: both(),
            unit: "px",
            nullable: true,
            null_means: Some(
                "スペクトルを測るタイルが取れなかった（エッジが無いか、64px に満たない画像）",
            ),
            warns: vec![],
            gates: None,
            summary: "中身の細かさから見た実効の長辺。原寸のタイルのパワースペクトルが低域から \
                      25dB 落ちる周波数から推定する",
            notes: Some(
                "SOURCE_LOW_EFFECTIVE_RESOLUTION は effective_ratio が 0.75 を下回り、\
                 ここが 1500 を下回り、high_band_db が -40 を下回るときに出る（SOURCE_BLURRY が\
                 出ていれば出さない——ボケも高域を消すので、同じ原因を 2 つの code で言わない）。\
                 **スマートフォンの写真は画素数より小さく出る**（実写の原寸と切り出しで\
                 0.52〜0.62）ので、比だけでは拡大と分けられない。拡大の推定は甘い側に出る\
                 （2 倍に拡大した素材で 0.44〜0.59）",
            ),
        },
        FieldEntry {
            path: "quality.effective_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: true,
            null_means: Some("スペクトルを測るタイルが取れなかった"),
            warns: vec![],
            gates: None,
            summary: "effective_long_side / 実際の長辺",
            notes: Some(
                "SOURCE_LOW_EFFECTIVE_RESOLUTION は複合条件なので warns に載せない——ここが 0.75 を\
                 下回り、effective_long_side が 1500 を下回り、high_band_db が -40 を下回り、\
                 SOURCE_BLURRY が出ていないときに出る（high_band_db の notes）",
            ),
        },
        FieldEntry {
            path: "quality.high_band_db",
            appears_in: both(),
            unit: "db",
            nullable: true,
            null_means: Some("スペクトルを測るタイルが取れなかった"),
            warns: vec![],
            gates: None,
            summary: "スペクトルのナイキストの 3/4 より上の平均の強さ（低域に対する dB）。拡大の痕跡",
            notes: Some(
                "補間で拡大した素材は、元の画素のナイキストより上が空になるのでここが下がる\
                 （実写は -16〜-36、拡大した版は -43〜-49）。SOURCE_LOW_EFFECTIVE_RESOLUTION には\
                 ここが -40 を下回ることが要る——effective_ratio だけでは、画素の単位で柔らかい\
                 スマートフォンの写真（0.52〜0.62）と 2 倍の拡大（0.44〜0.59）を分けられない。\
                 拡大した後に JPEG で保存し直した素材は圧縮の雑音が高域を埋めるので、多くは\
                 見逃す",
            ),
        },
        FieldEntry {
            path: "quality.jpeg_blocking",
            appears_in: both(),
            unit: "factor",
            nullable: true,
            null_means: Some(
                "平らな所が無かった（どの位置も隣の段差が輝度 2 を超える）か、完全に平らな画像",
            ),
            warns: vec![],
            gates: None,
            summary: "JPEG の 8x8 格子の境の段差 / 格子の中の段差（平らな所だけ、画像全体で）",
            notes: Some(
                "格子の位置は横と縦で別々に、8 通りのずれから探す（EXIF の向きや切り詰めで\
                 ずれる）。JPEG でない画像は 1 前後、品質 90〜95 の JPEG で 1.4〜1.6、\
                 品質 75 で 1.9〜2.5。形式では分岐しない（PNG でも JPEG を経ていれば出る）。\
                 SOURCE_JPEG_BLOCKING は複合条件なので warns に載せない——ここが 1.75 を\
                 超え、かつ jpeg_blocking_step が 1.0 以上あるときに出る",
            ),
        },
        FieldEntry {
            path: "quality.jpeg_blocking_step",
            appears_in: both(),
            unit: "luma",
            nullable: true,
            null_means: Some("jpeg_blocking が測れなかった"),
            warns: vec![],
            gates: None,
            summary: "格子の境の段差の平均 − 格子の中の段差の平均（輝度 0〜255）",
            notes: Some(
                "比だけでは、完全に平らな合成画像で輝度 0.2 の段差が 10 倍に見える。見えるのは\
                 段差そのものなので、SOURCE_JPEG_BLOCKING にはこれが 1.0 以上あることも要る\
                 （実写の JPEG 品質 75 で 1.2〜2.2、品質 90〜95 で 0.7〜1.1）",
            ),
        },
        FieldEntry {
            path: "quality.output_scale",
            appears_in: vec!["cutout"],
            unit: "factor",
            nullable: true,
            null_means: Some("キャンバスを使わなかった（キーごと現れない）"),
            warns: vec![],
            gates: None,
            summary: "キャンバスへ置いた中身の、実効解像度に対する倍率（canvas.scale / effective_ratio）",
            notes: Some(
                "--canvas か --profile でキャンバスへ置いたときだけ出る。canvas.scale は画素の\
                 倍率で、拡大済みの素材を縮めて置いても、中身はここが言う倍率で引き伸ばされて\
                 いる。OUTPUT_UPSCALED は複合条件なので warns に載せない——ここが 1.5 を\
                 超え、canvas.scale が 1 以下（CANVAS_UPSCALED が出ていない）で、素材が拡大済み\
                 （SOURCE_LOW_EFFECTIVE_RESOLUTION と同じ条件）のときだけ出る。加工していない\
                 実写はここが 1.5 を超えても出ない（中身が画素数ほど細かくないのは写真の性質で、\
                 それより細かい素材は無い）",
            ),
        },
        FieldEntry {
            path: "constraints.sources",
            appears_in: vec!["cutout"],
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "画素を 1 つ以上塗った入口の名前（trimap / alpha_trimap / fg_mask / bg_mask / \
                      fg_polygon / bg_polygon / fg_seed）",
            notes: Some(
                "渡した入口のうち 1 画素以上塗ったものだけが並ぶ。渡したのにここへ無ければ、\
                 その指示は空だった（空のマスク、画像の外だけを指す多角形）——そのときは \
                 CONSTRAINT_EMPTY が data.source にその名前を載せて出る。--bbox はここに\
                 入らない（settings と applied_bbox が言う）",
            ),
        },
        FieldEntry {
            path: "constraints.fg_pixels",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "確定前景として指示された画素数",
            notes: Some(
                "比率（constraints.fg_ratio）は小数第 4 位までなので、20MP の数百画素は 0.0 に\
                 落ちる。sources に名前があるのに比率が 0.0 のときは、こちらを読む",
            ),
        },
        FieldEntry {
            path: "constraints.bg_pixels",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "確定背景として指示された画素数",
            notes: Some("constraints.fg_pixels と同じ理由で持つ"),
        },
        FieldEntry {
            path: "constraints.fg_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "確定前景として指示された画素が、画像に占める割合",
            notes: Some(
                "空間的な指示（--trimap / --alpha-trimap / --fg-mask / --bg-mask / --fg-polygon / \
                 --bg-polygon / --fg-seed）を渡したときだけ現れる。渡していなければ constraints ごと無い。\
                 --bbox はここに入らない（settings と applied_bbox が言う）",
            ),
        },
        FieldEntry {
            path: "constraints.bg_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "確定背景として指示された画素が、画像に占める割合",
            notes: Some(
                "指示があったときだけ現れる。確定背景はフィルの種にもなるので、商品に囲まれて\
                 外周から届かない背景もここで消える",
            ),
        },
        FieldEntry {
            path: "constraints.unknown_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "どちらも指示されていない画素の割合。色と連結性で決まる領域",
            notes: Some(
                "指示があったときだけ現れる。トライマップの不明帯（輝度 64-191）はここに入る。\
                 3 つの比率の和は 1 になる",
            ),
        },
        FieldEntry {
            path: "compliance.fail_on",
            appears_in: vec!["cutout"],
            unit: "text",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "利用者が書いた --fail-on の文字列そのまま",
            notes: Some(
                "**何を頼んだかが結果だけで分かる。** 書式は default / <指標><演算子><値> / \
                 真偽の指標（裸のトークン）をカンマで並べたもので、綴りは \
                 kiri cutout --help の --fail-on が配る。解かずにそのまま返すので、\
                 空白の入れ方も書いたとおりである",
            ),
        },
        FieldEntry {
            path: "compliance.passed",
            appears_in: vec!["cutout"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--fail-on の条件をすべて満たしたか",
            notes: Some(
                "--fail-on を渡したときだけブロックごと現れる。false なら終了コードは 5 で、\
                 **結果 JSON は通常どおり全部返る**（処理は成功していて成果物もある）。\
                 checks[] に fail も unmeasurable も 1 つも無いことが true の条件で、\
                 **測れなかった指標は合格にしない**——separability の null は「前景が無い」、\
                 halo_ratio の null は「測る境界が無い」で、どちらも黙って通してよい状態ではない",
            ),
        },
        FieldEntry {
            path: "compliance.code",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: true,
            null_means: Some("合格した（passed が true）"),
            warns: vec![],
            gates: None,
            summary: "不合格のときだけ名乗る code。QUALITY_GATE_FAILED になる",
            notes: Some(
                "**exit 5 は errors[] を返さない**（成果物があるので結果 JSON を通常どおり\
                 返す）ので、errors[] が配る語彙と結果を突き合わせられる場所がここ以外に無い。\
                 exit 5 を見てここを引けば、他の失敗とまったく同じ形で分岐できる。\
                 どの条件で落ちたかは checks[].code のほうが言う——**別の値である**",
            ),
        },
        FieldEntry {
            path: "compliance.checks",
            appears_in: vec!["cutout"],
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "評価した条件の内訳。{name, status, operator, threshold, actual, code}",
            notes: Some(
                "**見たものを全部載せる**（pass も）。落ちたものだけだと「見た上で通った」と\
                 「そもそも見ていない」が区別できない。name は mask.* か quality.* のキーそのままで、\
                 actual はその値と同じ数である。operator の綴りは fields[].warns[].operator と\
                 同じ（lt / lte / gt / gte）。真偽の指標は裸のトークンで書くので（touches_edge）、\
                 operator も threshold も null になる。固定のしきい値を持たない条件\
                 （NOT_SEPARABLE は画像ごとの background.residual.p50 と比べ、外周接触の 2 つは\
                 複合条件）でも同じく null。**並びは決定的**で、指定の順には依らない。\
                 **name は一意ではない。** default は指標ではなく code ごとに 1 行出すので、\
                 foreground_ratio が 2 行、touches_edge が 2 行並ぶ——name で畳むと片方が黙って\
                 消える。**一意なのは code のほう**である。\
                 **default の status は actual から出ていない。** 合否は実際に出た警告\
                 （生値で判定）から取り、actual は報告値（小数第 4 位で丸めた mask.* の値）\
                 なので、4 桁目で両者がずれうる（生の halo_ratio が 0.10003 なら \
                 status=fail / threshold=0.1 / actual=0.1 という行が出る）。明示のしきい値には\
                 このずれが無い。加えて外周接触の 2 つは片方しか警告が出ないので、\
                 actual=true なのに status=pass の行（もう片方の code）が並びうる",
            ),
        },
        FieldEntry {
            path: "compliance.checks[].status",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "pass / fail / unmeasurable のいずれか",
            notes: Some(
                "unmeasurable は「測れなかった」で、**合格ではない**。fail（しきい値に触れた）\
                 とは別の事実なので名前を分けてある——次の一手が違う（前者は素材か指示を、\
                 後者はしきい値か設定を見る）",
            ),
        },
        // kiri lint の結果。**`LintReport` が結果 JSON の根そのもの**なので、
        // path にコマンド名の接頭辞は付かない（`compliance.*` は `CutoutReport`
        // の中のブロックである点が違う）。どのコマンドの話かは
        // `appears_in` が言う
        FieldEntry {
            path: "profile",
            appears_in: vec!["lint"],
            // 値は {name, revision} の組だが、この項目が答えているのは
            // 「どの規格に照らしたか」の 1 つである（`settings.profile` と
            // まったく同じ理由で enum を採る）
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "照らした規格の名前と版 {name, revision}",
            notes: Some(
                "lint では --profile が必須なので必ず出る。**条件そのものはここに無い**\
                 ——長辺・背景・占有率・出典の URL は kiri schema の profiles[] が name で\
                 引ける形で 1 度だけ配る。revision は kiri がその規格を写し取った時点で、\
                 **規格が変わっても古い kiri は古い条件で合格を出す**——鮮度はここで判断する。\
                 書く側（cutout --profile）が返す settings.profile と同じ形である",
            ),
        },
        FieldEntry {
            path: "passed",
            appears_in: vec!["lint"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--profile の条件をすべて満たしたか",
            notes: Some(
                "**checks[] が全部 pass のときだけ true** である。fail も unmeasurable も \
                 skipped も合格ではない（compliance.passed とまったく同じ定義）。false なら\
                 終了コードは 5 で、**結果 JSON は通常どおり全部返る**（検査は成功していて、\
                 対象のファイルもそのままある）。**測れなかった項目を合格に数えない**のは、\
                 exit 5 の意味が「成果物はある。人が見る対象」だからで、\
                 「検査できなかったので人が見てほしい」はまさにそれである",
            ),
        },
        FieldEntry {
            path: "code",
            appears_in: vec!["lint"],
            unit: "enum",
            nullable: true,
            null_means: Some("合格した（passed が true）"),
            warns: vec![],
            gates: None,
            summary: "不合格のときだけ名乗る code。PROFILE_VIOLATION になる",
            notes: Some(
                "**exit 5 は errors[] を返さない**ので、errors[] が配る語彙と結果を\
                 突き合わせられる場所がここ以外に無い。exit 5 を見てここを引けば、\
                 他の失敗とまったく同じ形で分岐できる（compliance.code と同じ役目）。\
                 どの条件で落ちたかは checks[] のほうが言う",
            ),
        },
        FieldEntry {
            path: "checks",
            appears_in: vec!["lint"],
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "検査した条件の内訳。{name, status, expected, actual}",
            notes: Some(&LINT_CHECKS_NOTE),
        },
        FieldEntry {
            path: "checks[].status",
            appears_in: vec!["lint"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: &LINT_STATUS_SUMMARY,
            notes: Some(
                "pass 以外は**すべて合格ではない**。3 つを分けてあるのは次の一手が違う\
                 ためで、fail は条件に触れた（素材か規格の選び直し）、unmeasurable は\
                 この画像では測れなかった（主体を 1 つも検出できない、外周に不透明な\
                 画素が 1 つも無い、背景が単色ではない、色空間を何も名乗っていない）、\
                 skipped はこの形式では構造的に測れない（AVIF の画素）。\
                 **skipped が 1 つでもあれば \
                 PROFILE_UNCHECKABLE が出て、飛ばした項目を data.checks に配列で並べる**\
                 ——黙って合格にはしていない。skipped を消したければ JPEG / PNG / WebP を渡す",
            ),
        },
        // セット内のスケール・余白の統一。**`BatchReport` の根に付くブロック**
        // なので、path にコマンド名の接頭辞は付かない（`lint` の 3 つと同じ
        // 事情で、どのコマンドの話かは `appears_in` が言う）
        FieldEntry {
            path: "set.align",
            appears_in: vec!["batch"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "何で揃えたか（height / bbox）",
            notes: Some(
                "**set ブロックごと、spec に set を書いた実行にしか現れない**\
                 （compliance / optimize と同じ規約で、書かない実行の結果 JSON は \
                 1 バイトも変わらない）。**align から clamped までの 5 つは set.align を\
                 書いたときだけ**で、set.match_color だけを書いた実行には現れない。1 点も測れずに揃えられなかった実行でも現れない\
                 ——そのことは警告の SET_NOT_MEASURED が理由つきで言う。\
                 height は出力上の商品の高さを共通の T*CH にする（撮影距離の正規化）、\
                 bbox は外接矩形を共通の枠 (T*CW, T*CH) へ長辺基準で収める",
            ),
        },
        FieldEntry {
            path: "set.fill_ratio",
            appears_in: vec!["batch"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "効いた目標の占有率 T",
            notes: Some(
                "**点ごとに実際に効いた占有率はこれではない。** そちらは \
                 results[].result.canvas.fill_ratio が返す——height 揃えでは \
                 f_i = T * max(1, (CH*cw)/(CW*ch)) なので、横長の点ほど大きくなる。\
                 1.0 を超えた点は 1.0 で止まり、SET_SCALE_CLAMPED がその点だけ\
                 目標に届いていないことを差つきで言う",
            ),
        },
        FieldEntry {
            path: "set.source",
            appears_in: vec!["batch"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "T の出どころ（specified / median）",
            notes: Some(
                "**同じ数でも次の一手が変わる。** specified は spec の \
                 set.fill_ratio をそのまま使った（書き直せばよい）、median は\
                 全点の占有率の中央値を測って決めた（セットの構成を変えない限り動かない）。\
                 specified のときは代表寸法を 1 点も測らない——中央値を採る相手がいないので、\
                 pass 1 ごと省いて余分な decode を 1 回も増やさない",
            ),
        },
        FieldEntry {
            path: "set.measured",
            appears_in: vec!["batch"],
            unit: "count",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "代表寸法を測れた項目の数",
            notes: Some(
                "読めなかった項目と主体を検出できなかった項目は中央値の材料から外れるので、\
                 total より小さくなりうる（**外した理由は results[] が項目ごとに言う**）。\
                 source が specified なら常に 0 で、これは「測って 0 点だった」ではなく\
                 「測っていない」である",
            ),
        },
        FieldEntry {
            path: "set.clamped",
            appears_in: vec!["batch"],
            unit: "count",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "占有率が 1.0 を超えて上限で止まった項目の数",
            notes: Some(
                "0 でなければ、その項目は SET_SCALE_CLAMPED を持ち、目標の高さに\
                 届いていない（不足分は data.height_shortfall）。\
                 **これは異常ではなく物理である**——正方のキャンバスで height 揃えなら、\
                 縦横比が 1/T を超える横長の商品では必ず当たる。\
                 canvas を横長にするか、set.fill_ratio を下げるか、align を bbox にする",
            ),
        },
        // セット内の色・露出の統一（Phase 39）。**`set.match_color` を書いた batch に
        // しか現れない。** セットの集計は `set.match_color.*`、項目ごとの値は
        // `results[].result.match_color.*` が返す
        FieldEntry {
            path: "set.match_color.mode",
            appears_in: vec!["batch"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "頼まれたこと（measure / apply）",
            notes: Some(
                "**set.match_color を書いた実行にしか現れない**（off と書いた実行にも現れず、\
                 結果 JSON は書かない実行と 1 バイトも変わらない）。measure は測って報告する\
                 だけで画素を動かさない。apply は基準へ寄せてよいと判断できた項目だけを\
                 寄せる——**寄せなかった項目は MATCH_COLOR_SKIPPED が理由つきで言う**",
            ),
        },
        FieldEntry {
            path: "set.match_color.reference",
            appears_in: vec!["batch"],
            unit: "path",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "基準にした項目の input",
            notes: Some(
                "set.color_reference を書けばその項目、省くか auto と書けば kiri が選んだ項目\
                 （出所は reference_source）。**基準の画素は 1 つも動かさない**——ほかの項目を\
                 ここへ寄せる。基準が読めないか商品の標本が足りなければ、どの項目も測れず \
                 SET_COLOR_NOT_MEASURED が出る（このブロックは現れない）",
            ),
        },
        FieldEntry {
            path: "set.match_color.reference_source",
            appears_in: vec!["batch"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "基準の出所（specified / auto / first）",
            notes: Some(
                "specified は set.color_reference で名指しした項目。auto は kiri が選んだ項目で、\
                 ほかの項目を最も多く寄せられ、色差の和が最も小さい（セットの真ん中にいる）1 点。\
                 first は自動で選ぼうとしたが、測れた項目が無いか、どの候補にも寄せられる項目が\
                 無かったので先頭に落とした——**全点が互いに色違いのセット**である。\
                 選ぶための測定は切り抜かずに行う（全点を読み込んで背景を推定する分だけ掛かる）",
            ),
        },
        FieldEntry {
            path: "set.match_color.reference_selection",
            appears_in: vec!["batch"],
            unit: "list",
            nullable: true,
            null_means: Some("基準を名指しした（specified）か、1 点も測れなかった"),
            warns: vec![],
            gates: None,
            summary: "自動で選んだときの見込み（{compatible, measured}）",
            notes: Some(
                "compatible は選んだ項目を基準にすると寄せられる（か寄せる必要が無い）と\
                 見込んだほかの項目の数、measured は見込みを測れた項目の数（選んだ項目を含む）。\
                 **切り抜かずに測った値で数えたもの**で、実際に寄せた数は applied が言う",
            ),
        },
        FieldEntry {
            path: "set.match_color.measured",
            appears_in: vec!["batch"],
            unit: "count",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "基準と比べられた項目の数（基準そのものは数えない）",
            notes: None,
        },
        FieldEntry {
            path: "set.match_color.applied",
            appears_in: vec!["batch"],
            unit: "count",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "基準へ寄せた項目の数",
            notes: None,
        },
        FieldEntry {
            path: "set.match_color.skipped",
            appears_in: vec!["batch"],
            unit: "count",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "寄せるよう頼まれたが寄せなかった項目の数",
            notes: Some(
                "0 でなければ、その項目は MATCH_COLOR_SKIPPED を持つ。**色違いの商品を黙って\
                 同じ色へ塗り替えないための見送り**なので、まず data.reason を読む",
            ),
        },
        FieldEntry {
            path: "set.match_color.mismatched",
            appears_in: vec!["batch"],
            unit: "count",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "基準から離れたままの項目の数",
            notes: Some(
                "SET_COLOR_MISMATCH を持つ項目の数。measure では測った色差が、apply では\
                 寄せた後（見送ったなら寄せる前）の色差がしきい値を超えている",
            ),
        },
        FieldEntry {
            path: "set.match_color.delta_e_before",
            appears_in: vec!["batch"],
            unit: "delta_e",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "基準との色差のセット内の最大と平均（{max, mean}）。揃える前",
            notes: Some(
                "商品の中まで不透明な画素の平均色どうしの ΔE76 で、**背景は 1 画素も入らない**。\
                 比べられた項目が無ければどちらも 0",
            ),
        },
        FieldEntry {
            path: "set.match_color.delta_e_after",
            appears_in: vec!["batch"],
            unit: "delta_e",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "同じ数の、揃えた後（{max, mean}）",
            notes: Some(
                "書き出す画素で測り直した値で、見積もりではない。measure では before と同じ。\
                 **見送った項目は寄せる前の値のまま数える**ので、色違いが混じったセットでは\
                 max が下がらない——それが正しい報告である",
            ),
        },
        FieldEntry {
            path: "results[].result.match_color.status",
            appears_in: vec!["batch"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "この項目に起きたこと（reference / applied / no_change / skipped / measured / not_measured）",
            notes: Some(
                "reference は基準そのもの、applied は基準へ寄せた、no_change は差が小さく\
                 直すものが無い、skipped は寄せなかった（理由は reason）、measured は \
                 measure なので測っただけ、not_measured は商品の標本が足りない",
            ),
        },
        FieldEntry {
            path: "results[].result.match_color.reason",
            appears_in: vec!["batch"],
            unit: "enum",
            nullable: true,
            null_means: Some("見送っていない（status が skipped ではない）"),
            warns: vec![],
            gates: None,
            summary: "skipped の理由。MATCH_COLOR_SKIPPED の data.reason と同じ語",
            notes: Some(
                "gain_out_of_range（要る補正が大きすぎる。色違いか照明違い）/ \
                 background_unusable（背景が飛んでいるか暗すぎて裏づけが取れない）/ \
                 background_disagrees（商品が求める補正と背景が求める補正が食い違う。\
                 色違い・濃淡違い・見えている面の違い）/ poor_fit（対角ゲインでは説明\
                 できない）/ would_clip（寄せると白へ飛ぶ画素が増えすぎる）/ \
                 no_material（商品の標本が足りず見積もれない）",
            ),
        },
        FieldEntry {
            path: "results[].result.match_color.delta_e_before",
            appears_in: vec!["batch"],
            unit: "delta_e",
            nullable: true,
            null_means: Some("商品の標本が足りず測れなかった（status が not_measured）"),
            warns: vec![],
            gates: None,
            summary: "基準との色差（商品の平均色どうしの ΔE76）。当てる前",
            notes: None,
        },
        FieldEntry {
            path: "results[].result.match_color.delta_e_after",
            appears_in: vec!["batch"],
            unit: "delta_e",
            nullable: true,
            null_means: Some("商品の標本が足りず測れなかった（status が not_measured）"),
            warns: vec![FieldThreshold {
                code: WarningCode::SetColorMismatch,
                operator: "gt",
                threshold: match_color::MISMATCH_DELTA_E,
            }],
            gates: None,
            summary: "同じ色差を、書き出す画素で測り直した値",
            notes: Some(
                "当てていなければ delta_e_before と同じ。**--fail-on の \
                 match_color_delta_e はこの値を読む**",
            ),
        },
        FieldEntry {
            path: "results[].result.match_color.gain",
            appears_in: vec!["batch"],
            unit: "gain",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に掛けたゲイン（線形、RGB の順）。当てなかったなら [1, 1, 1]",
            notes: Some(
                "切り抜いた後・回転とキャンバスの前に、線形光で掛ける。\
                 見積もっただけの量は estimate.gain が返す",
            ),
        },
        FieldEntry {
            path: "results[].result.match_color.gamma",
            appears_in: vec!["batch"],
            unit: "factor",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に当てた階調の写像の指数（v' = gain × v^gamma、線形光）。対角ゲインだけか、当てなかったなら 1",
            notes: Some(
                "階調（トーンカーブ）の違いは対角ゲインでは消えない。対角ゲインが背景と食い違うか\
                 残差を残すとき、指数を足した写像が背景とも合い、残差を半分以下にするなら\
                 そちらを当てる（estimate.tone.chosen が true）。指数は 0.8〜1.25 の範囲だけを受ける",
            ),
        },
        FieldEntry {
            path: "results[].result.match_color.estimate",
            appears_in: vec!["batch"],
            unit: "list",
            nullable: true,
            null_means: Some("基準そのものか、測れなかった項目"),
            warns: vec![],
            gates: None,
            summary: "基準へ寄せるのに要ると見積もった量と、当ててよいかの判断の材料",
            notes: Some(
                "{gain, gamma, exposure_stops, cast, residual_before, residual, background_disagreement, tone}。\
                 tone は階調の写像で突き合わせた結果（{gamma, gain, residual, background_disagreement, \
                 chosen}）で、chosen が true ならほかの数はこの写像のもの。\
                 **当てたかどうかに関わらず出る**ので、見送られた理由を数で確かめられる。\
                 background_disagreement は商品のゲインと背景のゲインの食い違い（log2）で、\
                 これがしきい値を超えると background_disagrees になる",
            ),
        },
        FieldEntry {
            path: "results[].result.match_color.clipped_ratio",
            appears_in: vec!["batch"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "当てたことで新たに白へ飽和した商品の画素の割合",
            notes: None,
        },
        FieldEntry {
            path: "results[].result.match_color.shift",
            appears_in: vec!["batch"],
            unit: "delta_e",
            nullable: true,
            null_means: Some("商品の標本が足りず測れなかった"),
            warns: vec![],
            gates: None,
            summary: "商品の画素が、読み込んだ画像から出力までにどれだけ動いたか（{mean, p95, max}）",
            notes: Some(
                "画素ごとの ΔE76。**切り抜き（縁の色抜きなど）と色合わせの両方を含む**ので、\
                 基準の項目でも 0 とは限らない。色合わせを当てていない項目でここが大きければ、\
                 動かしたのは切り抜きである",
            ),
        },
        FieldEntry {
            path: "mask.touches_edge",
            appears_in: vec!["cutout"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "前景が画像の外周に接しているか",
            notes: Some(
                "true でも商品の見切れとは限らない。背景側が前景として残ったまま端に達した\
                 場合も true になる。bbox 未指定で背景が不均一、主体が high なら \
                 BBOX_RECOMMENDED（bbox 一つで解ける）、それ以外は SUBJECT_TOUCHES_EDGE\
                 （撮り直すしかない）に分かれる",
            ),
        },
    ];

    // compose の測り。**`--fail-on` の指標の綴りはこの `path` の末尾である**
    // （cutout の指標が `mask.*` の末尾であるのと同じ規約）。しきい値は
    // `measure` の定数をそのまま引く——書き写すと、線を動かしたときに
    // schema だけが古い値を配る
    out.extend([
        FieldEntry {
            path: "layers[].placed",
            appears_in: compose(),
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に置かれた矩形 [x, y, 幅, 高さ]",
            notes: Some(
                "spec が書いた rect とは違う値になる。画像は枠へ内接して縮み、文字は\
                 組んだ結果の外接矩形になる（stroke があれば縁を含む）。図形は rect\
                 そのもの。**余白を計算できるのはこちらである**",
            ),
        },
        FieldEntry {
            path: "layers[].opaque_rect",
            appears_in: compose(),
            unit: "list",
            nullable: true,
            null_means: Some("文字・図形のレイヤ、または 1 画素も不透明でない画像"),
            warns: vec![],
            gates: None,
            summary: "画像の不透明な画素（不透明度が 0 でない）が実際に占める矩形 [x, y, 幅, 高さ]",
            notes: Some(
                "画素の格子へ外向きに丸めた整数。placed は素材の矩形なので、\
                 trim: none の素材の透過の余白まで含む。\
                 **商品が実際にどこを占めるかはこちらで見る。** outside_safe_area は\
                 この矩形で判定する",
            ),
        },
        FieldEntry {
            path: "layers[].text_overflow",
            appears_in: compose(),
            unit: "px",
            nullable: true,
            null_means: Some("画像・図形のレイヤ（はみ出しは文字にだけ測る）"),
            warns: vec![FieldThreshold {
                code: WarningCode::TextOverflow,
                operator: "gt",
                threshold: 0.0,
            }],
            gates: None,
            summary: "文字が rect からはみ出した量（4 辺のうち最も大きい 1 つ）",
            notes: Some(
                "**どの向きであれ最も大きい 1 つ**で、向きまで要るなら rect と placed の\
                 差で出る。kiri は縮めも折り返しもしないので、直すのは spec の側である",
            ),
        },
        FieldEntry {
            path: "layers[].text_contrast",
            appears_in: compose(),
            unit: "ratio",
            nullable: true,
            null_means: Some(
                "role が decoration、画像・図形のレイヤ、または 1 画素も描かれなかった",
            ),
            warns: vec![FieldThreshold {
                code: WarningCode::TextContrastLow,
                operator: "lt",
                threshold: crate::compose::measure::MIN_CONTRAST,
            }],
            gates: None,
            summary: "文字と、その文字が実際に載っている背後とのコントラスト比",
            notes: Some(
                "**背景色の指定からではなく実測である**\
                 ——下に画像が敷いてあればそこが背後で、ちょうどそこが読めなくなる。\
                 しきい値 4.5 は WCAG 2.1 の AA（kiri が決めた数ではない）。\
                 **stroke のある層では塗りの色と縁の色の比と、塗りと縁の下の地の比の\
                 良いほう**（縁は字の背後になるが、塗りと同じ色の縁は字を分けない）",
            ),
        },
        FieldEntry {
            path: "layers[].text_obscured",
            appears_in: compose(),
            unit: "ratio",
            nullable: true,
            null_means: Some("画像・図形のレイヤ、または 1 画素も描かれなかった"),
            warns: vec![FieldThreshold {
                code: WarningCode::TextObscured,
                operator: "gt",
                threshold: crate::compose::measure::MAX_OBSCURED,
            }],
            gates: None,
            summary: "文字が覆う画素のうち、自分より後の層に塗られた割合",
            notes: Some(
                "**text_contrast と対で読む。** あちらは背後しか見ないので、\
上から塗り潰された文字でも高い値を返す",
            ),
        },
        FieldEntry {
            path: "layers[].font.path",
            appears_in: compose(),
            unit: "path",
            nullable: true,
            null_means: Some(
                "画像・図形のレイヤ（layers[].font ごと null）、または字体がファイルとして辿れない",
            ),
            warns: vec![],
            gates: None,
            summary: "この文字の層を実際に組んだ字体のファイル",
            notes: Some(
                "**その層の weight で引いた face のファイルである**（最上位の font.path は\
                 最上位の指定を weight 400 で引いたもの）。layers[].font には family / \
                 sha256 / weight も並び、weight は**実際に描かれる太さ**で spec の weight \
                 ではない。違えば FONT_WEIGHT_UNAVAILABLE が出ている",
            ),
        },
        FieldEntry {
            path: "layers[].layer_overlap",
            appears_in: compose(),
            unit: "ratio",
            nullable: true,
            null_means: Some("role が subject のレイヤが 1 つも無い、または図形のレイヤ"),
            warns: vec![FieldThreshold {
                code: WarningCode::LayersOverlap,
                operator: "gt",
                threshold: crate::compose::measure::MAX_SUBJECT_OVERLAP,
            }],
            gates: None,
            summary: "文字が覆う画素のうち、subject の不透明部分と重なった比",
            notes: Some(
                "**外接矩形ではなく字が実際に覆う画素で数える**ので、行間の空白は\
                 重なりに入らない",
            ),
        },
        FieldEntry {
            path: "layers[].outside_safe_area",
            appears_in: compose(),
            unit: "bool",
            nullable: true,
            null_means: Some("spec に safe_area が無い、図形のレイヤ、または role が decoration の画像"),
            warns: vec![],
            gates: None,
            summary: "そのレイヤが safe_area の外へ出たか",
            notes: Some(
                "画像は opaque_rect（不透明な画素）で判定し、透過の余白が外へ出ても\
                 言わない。role が decoration の画像は測らない——全面に敷いた背景の\
                 写真は外へ出るのが当然で、切られても欠ける情報は無い。1 画素も不透明でない画像は false。文字は placed で判定する。\
                 **範囲は spec が書く**——どこまでが切られずに残るかは媒体ごとに違い、\
                 出典も媒体の側にある。--profile を渡して spec が省いたときは、\
                 profile の範囲を使う（null と書いても同じ）。比が profile と同じ\
                 （PROFILE_ASPECT_MISMATCH が出ない）なら比で合わせ、外れていれば\
                 表示側が中央を規格の比へ切り取った後に残る範囲になる\
                 （1280x720 の note なら [0, 133, 1280, 454]）",
            ),
        },
        // 縮小表示の測り。`--fail-on` の綴りは `display_*` で、path の末尾とは
        // 違う（入れ子のキーを全層・全表示にわたって畳んだ量なので）
        FieldEntry {
            path: "layers[].display[].size_px",
            appears_in: compose(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![FieldThreshold {
                code: WarningCode::TextIllegibleAtDisplay,
                operator: "lt",
                threshold: crate::compose::display::MIN_DISPLAY_SIZE,
            }],
            gates: None,
            summary: "--profile の表示幅へ縮めたときの文字の大きさ（size × 表示幅 / canvas の幅）",
            notes: Some(
                "**--profile を渡し、role が decoration でなく、原寸で 1 画素でも\
                 描かれた文字の層にだけ出る**（それ以外では display のキーごと無い。\
                 描かれなかった層は TEXT_NOT_RENDERED が言う）。表示幅がキャンバスの\
                 幅以上の表示は縮小にならないので測らず、display[] に行ごと出ない\
                 （1 つも測らなければ空の配列）。em で測るので CSS の font-size と\
                 同じ量で、spec の size から逆算できる。11 は Apple の HIG が本文の最小と\
                 する 11pt（kiri が決めた数ではない）。--fail-on では display_text_size \
                 が全層・全表示の最小を見る",
            ),
        },
        FieldEntry {
            path: "layers[].display[].contrast",
            appears_in: compose(),
            unit: "ratio",
            nullable: true,
            null_means: Some(
                "縮めた絵に前景（被覆 0.5 以上）か背景（被覆 0.05 未満）の画素が 1 つも無い",
            ),
            warns: vec![FieldThreshold {
                code: WarningCode::TextIllegibleAtDisplay,
                operator: "lt",
                threshold: crate::compose::measure::MIN_CONTRAST,
            }],
            gates: None,
            summary: "--profile の表示幅へ縮めた絵での、見えている前景と背景のコントラスト比",
            notes: Some(
                "**text_contrast とは量の定義が違う。** あちらは原寸の文字色と背後、\
                 こちらは全層を重ねた絵を面積平均で縮めてから、その文字の被覆が 0.5 以上の\
                 画素（前景）と、外接矩形の中で 0.05 未満の画素（背景）の相対輝度の中央値を\
                 比べる。細い線は地の色と混ざって前景が薄まるので、原寸で 4.5 を超えても\
                 ここで下回ることがある。透過は出力が透過を保てるなら白（note の一覧の地）、\
                 保てないなら潰す色へ重ねてから縮める。--fail-on では display_contrast \
                 が全層・全表示の最小を見る（null は数えない）",
            ),
        },
        FieldEntry {
            path: "layers[].display[].reasons",
            appears_in: compose(),
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "読めないと判断した理由。too_small / strokes_lost / low_contrast",
            notes: Some(
                "**1 つでも当たれば legible は false** で、TEXT_ILLEGIBLE_AT_DISPLAY が\
                 出る。strokes_lost は縮めた被覆が 0.5 に届く画素が 1 つも無い\
                 （線が 1px 未満に潰れた）ことで、--fail-on では display_strokes_lost が\
                 旗として見る",
            ),
        },
        FieldEntry {
            path: "layers[].display[].against",
            appears_in: compose(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "縁取りのある層で、縮めた絵の背景として何と比べたか。stroke / ground",
            notes: Some(
                "**layers[].stroke を書いた層にだけ出る**（無い層ではキーごと無い）。\
                 stroke は縮めても残った縁（塗りの被覆が 0.05 未満で、塗り + 縁の被覆が\
                 0.5 以上の画素）と比べた、ground は縁の外の地（塗り + 縁の被覆が 0.05 未満）\
                 と比べた。縁が縮小で地に溶けたときは ground になる。縁が残っても縁との比が\
                 4.5 に届かなければ地とも比べ、良いほうを採って名乗る（塗りと同じ色の縁は\
                 字を地から分けていないので、地と比べる）。**縁が溶けての ground なら縁は\
                 効いていない**——縮小で 1px 以上残るには、width が canvas の幅 / 表示幅（px）\
                 以上要る",
            ),
        },
        // `--size-range`（15-phase-34.md）。**範囲を返すだけで、size は書き換えない**
        FieldEntry {
            path: "layers[].size_range.min",
            appears_in: compose(),
            unit: "px",
            nullable: true,
            null_means: Some(
                "--profile が無いか、測る表示（表示幅がキャンバスの幅より狭い表示）が 1 つも無い",
            ),
            warns: vec![],
            gates: None,
            summary: "--profile の最も狭い測る表示で、表示上 11px に届く最小の整数 size",
            notes: Some(&SIZE_RANGE_MIN_NOTE),
        },
        FieldEntry {
            path: "layers[].size_range.max",
            appears_in: compose(),
            unit: "px",
            nullable: true,
            null_means: Some(
                "収まる整数が 1 つも無い（limited_by も null）か、どれだけ大きくしても\
                 はみ出さない（limited_by が none）",
            ),
            warns: vec![],
            gates: None,
            summary: "この rect・lines・weight・line_height・align・font・stroke のまま、text_overflow が 0 になる最大の整数 size",
            notes: Some(&SIZE_RANGE_MAX_NOTE),
        },
        FieldEntry {
            path: "layers[].size_range.limited_by",
            appears_in: compose(),
            unit: "enum",
            nullable: true,
            null_means: Some("収まる整数が 1 つも無い（max も null）"),
            warns: vec![],
            gates: None,
            summary: "上限を決めた向き。width（最も長い行の幅）/ height（行の積み上げ）/ none（上限が無い）",
            notes: Some(
                "max + 1 で組んだときに最も大きくはみ出した辺で言う（左右なら width、\
                 上下なら height）。width なら lines を割るか rect を広げる、height なら\
                 行を減らすか line_height を詰めるか rect を高くする。none は字が 1 つも\
                 組めず placed が rect の左上に潰れた層などで、max は null になる",
            ),
        },
        FieldEntry {
            path: "previews[].display",
            appears_in: compose(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--preview が書いた絵の表示の名前（layers[].display[].name と同じ綴り）",
            notes: Some(
                "**--preview を渡したときだけ previews のキーが出る。** 並びは \
                 compose_profiles[].displays[] の並びで、表示幅がキャンバスの幅以上の表示は\
                 測らないので並ばない",
            ),
        },
        FieldEntry {
            path: "previews[].path",
            appears_in: compose(),
            unit: "path",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--preview が書いた PNG。出力の隣の <出力の stem>.<display>.png",
            notes: Some(
                "縮小の測りが見た絵そのもの（透過を白か潰す色へ重ね、面積平均で縮め、\
                 8bit へ丸めた RGB）で、画素から計算した相対輝度は display[] の測りが使った\
                 輝度と一致する。出力とプレビューの先は描く前に全部確かめ（既存のファイルは \
                 --force が無ければ、ディレクトリは --force があっても断る）、全部を\
                 エンコードしてから書く。書く途中で失敗したら、その実行が新しく作った\
                 ファイルは消す（--force で上書きしたファイルは戻せない）",
            ),
        },
        FieldEntry {
            path: "previews[].width",
            appears_in: compose(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "プレビューの幅。表示の CSS px（拡大しない）",
            notes: None,
        },
        FieldEntry {
            path: "previews[].height",
            appears_in: compose(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "プレビューの高さ。round(canvas の高さ × 表示幅 / canvas の幅)",
            notes: None,
        },
        FieldEntry {
            path: "free_regions.within",
            appears_in: compose(),
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--free-regions が空きを探した範囲 [x, y, 幅, 高さ]。safe_area があればそれ、無ければキャンバス全体",
            notes: Some(
                "**--free-regions を渡したときだけ free_regions のキーが出る。** \
                 safe_area はキャンバスへ切り詰め、画素の格子へ内向きに丸めた整数で返す\
                 （1/64px までの端数は見逃す）。--profile が safe_area を埋めた spec では\
                 その値になる",
            ),
        },
        FieldEntry {
            path: "free_regions.margin",
            appears_in: compose(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "障害物から空けた距離。候補と障害物の画素の間には少なくともこの数の画素が挟まる",
            notes: Some(&FREE_MARGIN_NOTE),
        },
        FieldEntry {
            path: "free_regions.min_size",
            appears_in: compose(),
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "これより小さい候補は捨てた [幅, 高さ]",
            notes: Some(&FREE_MIN_SIZE_NOTE),
        },
        FieldEntry {
            path: "free_regions.cell",
            appears_in: compose(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "探索に使った格子の大きさ。候補の座標は within の左上からこの倍数へ内向きに丸まる",
            notes: Some(
                "固定で、変えられない。within の右端と下端だけは端数のまま線にするので、\
                 候補の右端・下端は within の端に一致することがある。極大な空き矩形の数は\
                 輪郭のギザギザの数に比例して増えるので、原寸ではなく格子の上で並べる",
            ),
        },
        FieldEntry {
            path: "free_regions.regions[].rect",
            appears_in: compose(),
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "文字を置ける空き矩形 [x, y, 幅, 高さ]（整数）。中のどの画素も障害物から margin を超えて離れている",
            notes: Some(&FREE_REGIONS_NOTE),
        },
        FieldEntry {
            path: "free_regions.regions[].area_ratio",
            appears_in: compose(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "候補の面積の within に対する比",
            notes: None,
        },
    ]);
    out
}
