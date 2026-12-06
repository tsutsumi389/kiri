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

mod fields;

use clap::{ArgAction, CommandFactory};

use crate::cli::{Cli, SchemaArgs};
use crate::commands::lint::Check;
use crate::error::{ErrorCode, ErrorKind};
use crate::profile;
use crate::report::{
    ArgEntry, CommandEntry, ComposeSpecEntry, ErrorCodeEntry, ExitCodeEntry, LintCheckEntry,
    ProfileEntry, ProfileRules, SCHEMA_VERSION, SchemaReport, SchemaScope, WarningCodeEntry,
};
use crate::warning::WarningCode;

use self::fields::fields;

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
