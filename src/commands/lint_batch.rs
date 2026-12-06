//! `kiri lint` に 2 つ以上の入力かディレクトリを渡したときの束ね方（Phase 40）。
//!
//! **判定は 1 つも持たない。** 1 枚ずつの検査は `lint::check` がそのまま行い、
//! ここは入力を列挙し、並列に回し、`batch` と同じ語彙で数えるだけである。
//! 判定をここへ書き写すと、1 枚で lint した結果と束の中の結果が食い違いうる。
//!
//! # 形は引数の書き方で決まる
//!
//! 位置引数が 1 つで、それがディレクトリでなければ 1 枚の `LintReport` を返す
//! （`Outcome::One`）。それ以外は束（`Outcome::Many`）である。**見つかった
//! 枚数では決めない**——ディレクトリの中身が 1 枚になった日に結果の形が
//! 変わると、同じコマンドを回し続ける呼び出し側がそこで壊れる。
//!
//! # 列挙の失敗は全体の失敗
//!
//! 項目の失敗（壊れた 1 枚）は `status: "error"` の項目になり、残りは続ける
//! （batch と同じ）。一方、ディレクトリを読めない・画像が 1 枚も無いといった
//! **列挙の段の失敗は `Err` で返す**。何も検査していないのに `total: 0` の束を
//! exit 0 で返すと、パスの綴り違いが「全部合格」に見える。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::cli::LintArgs;
use crate::commands::batch::REJECTED;
use crate::commands::lint::{self, Check, SKIPPED};
use crate::compliance::{FAIL, PASS, UNMEASURABLE};
use crate::error::{Error, ErrorCode, Result};
use crate::panic_guard;
use crate::report::{
    ErrorBody, LintBatchReport, LintCheckTally, LintItemReport, LintReport, ProfileRef,
    SCHEMA_VERSION,
};

/// ディレクトリの中から拾う拡張子。`kiri lint` が読める形式のすべてである。
///
/// **名指ししたファイルには効かない。** 形式の判別は中身でする（`lint::check`
/// がもともとそうしている）ので、拡張子の無いファイルも名指しすれば検査する。
/// ディレクトリの中だけ拡張子で絞るのは、付随ファイル（`Thumbs.db`、
/// 説明の `.txt`）を「読めない画像」として `failed` に数えないためである
pub const LINT_EXTENSIONS: [&str; 5] = ["jpg", "jpeg", "png", "webp", "avif"];

/// `kiri lint` の結果。どちらの形になるかは `is_many` が引数だけから決める。
pub enum Outcome {
    One(Box<LintReport>),
    Many(LintBatchReport),
}

pub fn run(args: &LintArgs) -> Result<Outcome> {
    if !is_many(&args.input) {
        return Ok(Outcome::One(Box::new(lint::check(&args.input[0], args)?)));
    }
    Ok(Outcome::Many(run_many(args)?))
}

/// 束の形で返すか。**位置引数の数と、ディレクトリかどうかだけを見る。**
fn is_many(inputs: &[PathBuf]) -> bool {
    inputs.len() != 1 || inputs[0].is_dir()
}

fn run_many(args: &LintArgs) -> Result<LintBatchReport> {
    let files = collect(&args.input, args.recursive)?;

    // **`jobs == 1` ではプールを建てない**（batch と同じ）
    let pool = if args.jobs == 1 {
        None
    } else {
        Some(
            rayon::ThreadPoolBuilder::new()
                .num_threads(args.jobs)
                .build()
                .map_err(|e| Error::new(ErrorCode::ThreadPoolFailed, e.to_string()))?,
        )
    };

    let one = |input: &PathBuf| -> LintItemReport {
        // **1 ファイルずつ panic を囲む**（batch と同じ）。1 枚が kiri の不具合を
        // 踏んでも、その 1 枚が `INTERNAL_ERROR` で落ちるだけで残りは検査する
        match panic_guard::catch(|| lint::check(input, args)) {
            Ok(report) => LintItemReport {
                input: input.display().to_string(),
                status: if report.passed { "ok" } else { REJECTED },
                result: Some(report),
                error: None,
            },
            Err(e) => LintItemReport {
                input: input.display().to_string(),
                status: "error",
                result: None,
                error: Some(ErrorBody::from(&e)),
            },
        }
    };
    // `par_iter` は並びを保つので、`--jobs` を変えても results[] の順は変わらない
    let results: Vec<LintItemReport> = match &pool {
        Some(pool) => pool.install(|| files.par_iter().map(one).collect()),
        None => files.iter().map(one).collect(),
    };

    Ok(summarise(args, results))
}

fn summarise(args: &LintArgs, results: Vec<LintItemReport>) -> LintBatchReport {
    let rules = &args.profile.rules;
    let reports = || results.iter().filter_map(|r| r.result.as_ref());

    // **規格が規定する条件だけを並べる。** 1 枚の `checks[]` と同じ選び方で、
    // 規定の無い条件を 0 件として並べると「見た上で 0 件」と読める
    let checks = Check::ALL
        .into_iter()
        .filter(|c| c.regulated(rules))
        .map(|c| {
            let mut tally = LintCheckTally {
                name: c.as_str(),
                pass: 0,
                fail: 0,
                unmeasurable: 0,
                skipped: 0,
            };
            for check in reports()
                .flat_map(|r| &r.checks)
                .filter(|k| k.name == c.as_str())
            {
                match check.status {
                    PASS => tally.pass += 1,
                    FAIL => tally.fail += 1,
                    UNMEASURABLE => tally.unmeasurable += 1,
                    SKIPPED => tally.skipped += 1,
                    other => unreachable!("lint が知らない status: {other}"),
                }
            }
            tally
        })
        .collect();

    let failed = results.iter().filter(|r| r.status == "error").count();
    LintBatchReport {
        schema_version: SCHEMA_VERSION,
        profile: ProfileRef {
            name: args.profile.name,
            revision: args.profile.revision,
        },
        total: results.len(),
        succeeded: results.len() - failed,
        failed,
        rejected: results.iter().filter(|r| r.status == REJECTED).count(),
        with_warnings: reports().filter(|r| !r.warnings.is_empty()).count(),
        checks,
        results,
    }
}

/// 位置引数を検査するファイルの並びへ開く。
///
/// ディレクトリは中を拾い、それ以外はそのまま 1 件にする——**存在しないパスも
/// 1 件にする**。読めないことは `lint::check` が `INPUT_UNREADABLE` として
/// その項目に書くので、残りの検査を止めずに済む。同じパスは 1 度しか入れない。
pub fn collect(inputs: &[PathBuf], recursive: bool) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |path: PathBuf, out: &mut Vec<PathBuf>| {
        if seen.insert(path.clone()) {
            out.push(path);
        }
    };
    for input in inputs {
        if input.is_dir() {
            let mut found = Vec::new();
            walk(input, recursive, &mut found)?;
            for path in found {
                push(path, &mut out);
            }
        } else {
            push(input.clone(), &mut out);
        }
    }
    if out.is_empty() {
        let dirs: Vec<String> = inputs.iter().map(|p| p.display().to_string()).collect();
        return Err(Error::new(
            ErrorCode::NoImagesFound,
            format!("{} に検査できる画像がありません", dirs.join(", ")),
        )
        .with_hint(if recursive {
            "拡張子が jpg / jpeg / png / webp / avif のファイルだけを拾います。パスを確認してください"
        } else {
            "直下だけを見ています。下の階層も見るなら --recursive を付けてください"
        }));
    }
    Ok(out)
}

/// 1 つのディレクトリを名前のバイト順に、深さ優先で辿る。
fn walk(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> Result<()> {
    let unreadable = |e: std::io::Error| {
        Error::new(
            ErrorCode::InputUnreadable,
            format!("{} を読めません: {e}", dir.display()),
        )
        .with_hint("パスと読み取り権限を確認してください")
    };
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)
        .map_err(unreadable)?
        .collect::<std::io::Result<_>>()
        .map_err(unreadable)?;
    // **名前のバイト順。** `read_dir` の順はファイルシステム次第で、同じ
    // フォルダを 2 回検査して並びが変わると差分で見張れなくなる
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        // **`file_type` はリンクを辿らない。** リンクのディレクトリへ降りないのは
        // 循環を避けるためで、リンクの先がファイルなら下の `is_file` が拾う
        let link = entry.file_type().map(|t| t.is_symlink()).unwrap_or(false);
        if path.is_dir() {
            if recursive && !link {
                walk(&path, recursive, out)?;
            }
        } else if path.is_file() && has_image_extension(&path) {
            out.push(path);
        }
    }
    Ok(())
}

fn has_image_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| LINT_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_are_matched_without_regard_to_case() {
        for name in ["a.jpg", "a.JPG", "a.Jpeg", "a.png", "a.webp", "a.AVIF"] {
            assert!(has_image_extension(Path::new(name)), "{name}");
        }
        for name in ["a.txt", "a", "a.heic", "a.jpg.bak", "jpg"] {
            assert!(!has_image_extension(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn the_shape_follows_the_arguments_not_the_count() {
        let dir = std::env::temp_dir();
        assert!(!is_many(&[PathBuf::from("one.jpg")]));
        // 存在しないパスも 1 枚の形のまま（exit 3 の `ErrorReport` を返す）
        assert!(!is_many(&[PathBuf::from("does/not/exist")]));
        assert!(is_many(std::slice::from_ref(&dir)));
        assert!(is_many(&[PathBuf::from("a.jpg"), PathBuf::from("b.jpg")]));
    }
}
