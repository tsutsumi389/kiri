//! 引数の段で落ちた失敗（clap のエラー）を、kiri の `Error` へ写す。
//!
//! **`--json` を付けた実行だけが通る。** 付けなければ clap の文面と作法
//! （stderr、exit 2）をそのまま使う——人が読む場面で、clap の出力より良いものを
//! 自前で組む理由が無い。付けた実行では、綴りや値域の誤りでも stdout に
//! `ErrorReport` が返る。それまでは stdout が空のまま exit 2 で終わり、
//! `errors[]` のどの code にも対応しない唯一の失敗だった（Phase 48）。
//!
//! **exit code は変えない。** どの code も `Argument`（exit 2）に置くので、
//! 「2 なら引数の誤り」と読んでいる呼び出し側の分岐はそのまま通る。

use std::ffi::OsString;

use clap::error::{ContextKind, ContextValue, ErrorKind as ClapKind};

use crate::error::{Error, ErrorCode};

/// 引数のうち、専用の code を持つもの。**値が読めなかったときだけ**引く。
///
/// spec（`kiri batch`）では同じ値の誤りに専用の code が付くのに、CLI では
/// 付かない、という食い違いをここで畳む。エージェントは「この code なら
/// この項目を直す」で分岐を書くので、入口によって code が変わると同じ分岐が
/// 2 本要る。**専用の code が無い項目（`--tolerance` など）は
/// `INVALID_ARGUMENT_VALUE` に落ちる**——`INVALID_SETTING` は「spec の設定値」と
/// 名乗っているので借りない。
///
/// 綴りは clap に通して見張る（`every_mapped_option_exists`）。
pub const VALUE_CODES: &[(&str, ErrorCode)] = &[
    ("--angle", ErrorCode::InvalidAngle),
    ("--bbox", ErrorCode::InvalidBbox),
    ("--rect", ErrorCode::InvalidBbox),
    ("--source-rect", ErrorCode::InvalidBbox),
    ("--content-rect", ErrorCode::InvalidBbox),
    ("--region", ErrorCode::InvalidBbox),
    ("--fg-seed", ErrorCode::InvalidSeed),
    ("--fg-polygon", ErrorCode::InvalidPolygon),
    ("--bg-polygon", ErrorCode::InvalidPolygon),
    ("--canvas", ErrorCode::InvalidCanvas),
    ("--background", ErrorCode::InvalidColor),
    ("--shadow-color", ErrorCode::InvalidColor),
    ("--width", ErrorCode::InvalidDimension),
    ("--height", ErrorCode::InvalidDimension),
    ("--fill-ratio", ErrorCode::InvalidFillRatio),
    ("--quality", ErrorCode::InvalidQuality),
    ("--effort", ErrorCode::InvalidEffort),
    ("--max-bytes", ErrorCode::InvalidMaxBytes),
    ("--derive", ErrorCode::InvalidDerivation),
    ("--rotate", ErrorCode::InvalidRotate),
    ("--fail-on", ErrorCode::InvalidFailOn),
    ("--profile", ErrorCode::UnknownProfile),
    ("--format", ErrorCode::UnknownOutputFormat),
    ("--formats", ErrorCode::UnknownOutputFormat),
];

/// 引数の並びに `--json` があるか。
///
/// **clap に解かせる前に見る。** 解けなかったから聞いているので、解いた結果は
/// 無い。`--json` は `global` なのでどこに置いてもよく、`--` より後ろは
/// 値（ファイル名など）なので数えない。
pub fn wants_json(args: &[OsString]) -> bool {
    args.iter()
        .skip(1)
        .take_while(|a| *a != "--")
        .any(|a| *a == "--json")
}

/// clap のエラーを kiri の `Error` へ写す。`None` は「clap の作法のまま出す」。
///
/// `None` を返すのは失敗ではないもの（`--help` / `--version`）と、引数の誤りで
/// ないもの（clap が書き出しに失敗した等）である。**`--help --json` は
/// これまでどおり文面のヘルプを返す**——機械向けのヘルプは `kiri schema` が持つ。
///
/// `args` は実際の引数の並び（`std::env::args_os()`）。使い方の行と、
/// `kiri schema` のどの節を引けばよいかを、どのコマンドで落ちたかから決める。
pub fn from_clap(error: &clap::Error, root: &clap::Command, args: &[OsString]) -> Option<Error> {
    let code = match error.kind() {
        ClapKind::UnknownArgument => ErrorCode::UnknownArgument,
        ClapKind::InvalidSubcommand => ErrorCode::UnknownCommand,
        ClapKind::MissingRequiredArgument
        | ClapKind::MissingSubcommand
        | ClapKind::DisplayHelpOnMissingArgumentOrSubcommand => ErrorCode::MissingArgument,
        ClapKind::ArgumentConflict => ErrorCode::ArgumentConflict,
        ClapKind::InvalidValue | ClapKind::ValueValidation => option_of(error)
            .and_then(|flag| VALUE_CODES.iter().find(|(f, _)| *f == flag))
            .map_or(ErrorCode::InvalidArgumentValue, |&(_, code)| code),
        ClapKind::NoEquals
        | ClapKind::TooManyValues
        | ClapKind::TooFewValues
        | ClapKind::WrongNumberOfValues
        | ClapKind::InvalidUtf8 => ErrorCode::InvalidArgumentValue,
        // DisplayHelp / DisplayVersion / Io / Format と、clap が今後足す種類
        _ => return None,
    };
    Some(Error::new(code, message_of(error)).with_hint(hint_of(error, root, args)))
}

/// clap の文面の 1 段落目。`error: ` は外し、複数行（足りない引数の列挙）は 1 行に畳む。
///
/// **文面は clap のものを使う。** 値を読む関数（`parse_bbox` など）が返す
/// 日本語の理由はこの段落に入っており、自前で組み直すとそれが落ちる。
/// 付けない実行で stderr に出る文面とも揃う。
fn message_of(error: &clap::Error) -> String {
    let rendered = error.render().to_string();
    let first = rendered.split("\n\n").next().unwrap_or("");
    let first = first.strip_prefix("error: ").unwrap_or(first);
    first
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// 落ちた引数の綴り（`--angle <ANGLE>` → `--angle`）。位置引数は `None`。
fn option_of(error: &clap::Error) -> Option<String> {
    let ContextValue::String(arg) = error.get(ContextKind::InvalidArg)? else {
        return None;
    };
    let flag = arg.split([' ', '=']).next()?;
    flag.starts_with("--").then(|| flag.to_string())
}

/// 次に何を直せばよいか。**正しい使い方を添える**のが本題である。
///
/// 並べるのは、綴りの候補（clap が近いものを見つけたとき）、受け付ける値、
/// 使い方の 1 行、`kiri schema` のどこを引けば全部が分かるか、の順。
fn hint_of(error: &clap::Error, root: &clap::Command, args: &[OsString]) -> String {
    let mut parts: Vec<String> = Vec::new();

    for kind in [
        ContextKind::SuggestedArg,
        ContextKind::SuggestedSubcommand,
        ContextKind::SuggestedValue,
    ] {
        let names = strings(error.get(kind));
        if !names.is_empty() {
            parts.push(format!("{} のことではありませんか", quoted(&names)));
        }
    }
    // clap は `-1` を値ではなくオプションとして読む。clap 自身の助言（`-- -1`）は
    // 位置引数向けで、オプションの値には効かない
    if error.kind() == ClapKind::UnknownArgument {
        let arg = strings(error.get(ContextKind::InvalidArg));
        if arg
            .iter()
            .any(|a| a.starts_with('-') && a[1..].parse::<f64>().is_ok())
        {
            parts
                .push("負の数を値として渡すなら、オプションと = でつなぐ（--name=-1）".to_string());
        }
    }
    let valid = strings(error.get(ContextKind::ValidValue));
    if !valid.is_empty() {
        parts.push(format!("受け付ける値: {}", valid.join(", ")));
    }
    // `help` は clap が足したもので、機械が呼ぶ先ではない
    let mut commands = strings(error.get(ContextKind::ValidSubcommand));
    commands.retain(|c| c != "help");
    if !commands.is_empty() {
        parts.push(format!("コマンド: {}", commands.join(", ")));
    }

    let path = command_path(root, args);
    if let Some(usage) = usage_of(root, &path) {
        parts.push(format!("使い方: {usage}"));
    }
    parts.push(match path.first() {
        Some(top) if crate::cli::SCHEMA_COMMANDS.contains(&top.as_str()) => format!(
            "オプションの綴り・既定値・受け付ける値は kiri schema {top} --brief --json が返します"
        ),
        _ => "コマンドの一覧は kiri schema --summary --json が返します".to_string(),
    });
    parts.join("。")
}

fn strings(value: Option<&ContextValue>) -> Vec<String> {
    match value {
        Some(ContextValue::String(s)) => vec![s.clone()],
        Some(ContextValue::Strings(v)) => v.clone(),
        _ => Vec::new(),
    }
}

fn quoted(names: &[String]) -> String {
    names
        .iter()
        .map(|n| format!("'{n}'"))
        .collect::<Vec<_>>()
        .join(" / ")
}

/// 引数の並びから、どのサブコマンドの中で落ちたかを辿る（`model list` なら 2 段）。
///
/// 綴り違いのサブコマンドはどこにも降りないので空になり、使い方は最上位のものになる。
fn command_path(root: &clap::Command, args: &[OsString]) -> Vec<String> {
    let mut path = Vec::new();
    let mut cmd = root;
    for arg in args.iter().skip(1) {
        if arg == "--" {
            break;
        }
        let Some(arg) = arg.to_str() else { continue };
        if arg.starts_with('-') {
            continue;
        }
        if let Some(sub) = cmd.find_subcommand(arg) {
            path.push(sub.get_name().to_string());
            cmd = sub;
        }
    }
    path
}

/// 使い方の 1 行（`Usage: ` を外したもの）。
fn usage_of(root: &clap::Command, path: &[String]) -> Option<String> {
    let mut cmd = root.clone();
    cmd.build();
    let mut cmd = &mut cmd;
    for name in path {
        cmd = cmd.find_subcommand_mut(name)?;
    }
    let usage = cmd.render_usage().to_string();
    let usage = usage.trim();
    let usage = usage.strip_prefix("Usage: ").unwrap_or(usage);
    // サブコマンドを持つコマンドは使い方が複数行になる。最初の 1 行で足りる
    Some(usage.lines().next()?.trim().to_string())
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;
    use crate::cli::Cli;

    fn args(list: &[&str]) -> Vec<OsString> {
        std::iter::once("kiri")
            .chain(list.iter().copied())
            .map(OsString::from)
            .collect()
    }

    fn convert(list: &[&str]) -> Error {
        let argv = args(list);
        let root = Cli::command();
        let e = root.clone().try_get_matches_from(&argv).unwrap_err();
        from_clap(&e, &root, &argv).unwrap_or_else(|| panic!("{list:?} が写らない"))
    }

    #[test]
    fn json_is_found_anywhere_before_the_terminator() {
        assert!(wants_json(&args(&["--json", "info", "a.jpg"])));
        assert!(wants_json(&args(&["info", "a.jpg", "--json"])));
        assert!(!wants_json(&args(&["info", "--", "--json"])));
        assert!(!wants_json(&args(&["info", "a.jpg"])));
        // 実行ファイルの名前は数えない
        assert!(!wants_json(&[OsString::from("--json")]));
    }

    #[test]
    fn every_mapped_option_exists() {
        let mut root = Cli::command();
        root.build();
        let mut longs = Vec::new();
        for sub in root.get_subcommands() {
            for a in sub.get_arguments() {
                if let Some(l) = a.get_long() {
                    longs.push(format!("--{l}"));
                }
            }
        }
        for (flag, code) in VALUE_CODES {
            assert!(
                longs.contains(&flag.to_string()),
                "{flag} はどのコマンドにも無い"
            );
            assert_eq!(
                code.kind(),
                crate::error::ErrorKind::Argument,
                "{flag} の code が exit 2 でない"
            );
        }
    }

    #[test]
    fn an_unknown_option_names_the_nearest_spelling_and_the_usage() {
        let e = convert(&["cutout", "a.jpg", "-o", "b.png", "--tolerence", "20"]);
        assert_eq!(e.code, ErrorCode::UnknownArgument);
        assert!(e.message.contains("--tolerence"), "{}", e.message);
        let hint = e.hint.unwrap();
        assert!(hint.contains("'--tolerance'"), "{hint}");
        assert!(hint.contains("使い方: kiri cutout"), "{hint}");
        assert!(hint.contains("kiri schema cutout --brief --json"), "{hint}");
    }

    #[test]
    fn a_value_with_its_own_code_keeps_it() {
        let e = convert(&["rotate", "a.jpg", "-o", "b.png", "--angle", "sideways"]);
        assert_eq!(e.code, ErrorCode::InvalidAngle);
        // 値を読む関数の日本語の理由が落ちていない
        assert!(e.message.contains("数値として読めません"), "{}", e.message);

        let e = convert(&["cutout", "a.jpg", "-o", "b.png", "--profile", "amazn"]);
        assert_eq!(e.code, ErrorCode::UnknownProfile);
        assert!(e.hint.unwrap().contains("受け付ける値: "));
    }

    #[test]
    fn a_value_without_its_own_code_falls_back() {
        let e = convert(&["cutout", "a.jpg", "-o", "b.png", "--tolerance", "much"]);
        assert_eq!(e.code, ErrorCode::InvalidArgumentValue);

        // 負の数は値ではなくオプションとして読まれる。= でつなぐ書き方を添える
        let e = convert(&["cutout", "a.jpg", "-o", "b.png", "--tolerance", "-1"]);
        assert_eq!(e.code, ErrorCode::UnknownArgument);
        assert!(e.hint.unwrap().contains("--name=-1"));
    }

    #[test]
    fn missing_and_conflicting_arguments_have_their_codes() {
        assert_eq!(
            convert(&["cutout", "a.jpg"]).code,
            ErrorCode::MissingArgument
        );
        assert_eq!(convert(&[]).code, ErrorCode::MissingArgument);
        assert_eq!(
            convert(&["schema", "cutout", "--summary"]).code,
            ErrorCode::ArgumentConflict
        );
        let e = convert(&["cutot", "a.jpg"]);
        assert_eq!(e.code, ErrorCode::UnknownCommand);
        assert!(e.hint.unwrap().contains("'cutout'"));
    }

    #[test]
    fn help_and_version_are_not_errors() {
        let root = Cli::command();
        for list in [&["--help"][..], &["--version"], &["cutout", "--help"]] {
            let argv = args(list);
            let e = root.clone().try_get_matches_from(&argv).unwrap_err();
            assert!(from_clap(&e, &root, &argv).is_none(), "{list:?}");
        }
    }
}
