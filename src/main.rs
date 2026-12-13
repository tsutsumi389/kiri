//! kiri のエントリポイント。
//!
//! 出力の規約:
//! - `--json` 指定時は stdout に JSON のみを出す。成功でも失敗でも JSON を返す
//! - 非 JSON 時は人間向けの要約を stdout に、警告とエラーを stderr に出す

use std::process::ExitCode;

use clap::parser::ValueSource;
use clap::{ArgMatches, CommandFactory, FromArgMatches};
use serde::Serialize;

use kiri::cli::{Cli, Command};
use kiri::commands;
use kiri::commands::lint_batch::Outcome;
use kiri::compliance;
use kiri::cutout::subject::TILT_SHAPE_MIN_FILL;
use kiri::cutout::{Confidence, OptimizeFixed, bbox_argument};
use kiri::error::{Error, ErrorCode, ErrorKind, Result};
use kiri::report::{
    BackgroundReport, BatchComposeReport, BatchReport, CompareReport, ComplianceReport,
    ComposeReport, CutoutReport, ErrorReport, InfoReport, ItemCompose, LintBatchReport, LintReport,
    ModelReport, OptimizeReport, ProcessReport, RotateReport, SchemaReport, SegmentReport,
    SettingsReport, SubjectReport,
};
use kiri::warning::Warning;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod large_alloc;

/// 大きな確保は OS へ直接返す。macOS の malloc は解放した大きな塊を抱えた
/// ままにするので、24.5MP の切り抜きでピーク RSS が生きている量の 2 倍を超える。
/// Linux の glibc も、`mmap` へ回す境目が動いて 1〜32MB の作業域をアリーナに
/// 抱えるので、ピーク RSS が 1〜3 割大きくなる（`large_alloc` の doc）。
/// **ライブラリには置かない**——どのアロケータで
/// 動かすかは、組み込む側のプログラムが決めることである
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[global_allocator]
static GLOBAL: large_alloc::LargeAlloc = large_alloc::LargeAlloc;

fn main() -> ExitCode {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    kiri::memory::set_trim(large_alloc::trim);
    // **引数を解く前に足す。** 解く段で panic しても位置が拾える（解く段の
    // panic は `--json` を読む前なので JSON にはならず、既定どおり stderr に出る）
    kiri::panic_guard::install();
    let cli = match parse() {
        Ok(cli) => cli,
        Err(code) => return code,
    };
    // **コマンド全体を囲む。** panic すると stdout が空のまま exit 101 で終わり、
    // 「`--json` なら必ず JSON」が破れる。囲めば `INTERNAL_ERROR` の
    // `ErrorReport` を返し、exit 1 で終わる（`panic_guard` の doc）
    match kiri::panic_guard::catch(|| dispatch(&cli)) {
        Ok(code) => ExitCode::from(code as u8),
        Err(e) => {
            emit_error(&e, cli.json);
            ExitCode::from(e.exit_code() as u8)
        }
    }
}

/// 引数を解いたうえで、**利用者が明示した項目**を記録する。
///
/// `Cli::parse()` では足りない。`--tolerance` は `default_value_t` を持つので、
/// 解いた後の値からは「12 を明示した」と「既定のまま」を区別できない。
/// `--optimize` はそこを区別しなければならない——明示した値は探索の軸から外す
/// という規約があり、区別できなければ「30 に固定して探せ」と書いた指定が
/// 12〜60 を舐めてしまう。
///
/// 既定値を `Option` にして区別する手もあるが、それをやると `kiri schema` の
/// `commands[].options[].default` から 12 が消える。**指定しなくても何が効くのかを
/// 読めることは契約そのもの**なので、表示は 1 文字も変えずに、明示したかどうかだけを
/// `ValueSource` から拾って `CutoutArgs::fixed` へ畳む。
///
/// 解けなければ `Err` に終了コードを載せて返す。**`--json` を付けた実行では
/// 引数の誤りも `ErrorReport` で返す**（`cli::arg_error`）。付けなければ
/// clap の作法のまま stderr に出す。
fn parse() -> std::result::Result<Cli, ExitCode> {
    let matches = match Cli::command().try_get_matches() {
        Ok(matches) => matches,
        Err(e) => return Err(argument_error(e)),
    };
    // **`from_arg_matches_mut` は使えない。** あちらは組み立てながら
    // `ArgMatches` から値を抜き取るので、終わったあとの `value_source` は
    // どの id についても `None` を返す。clone を 1 つ節約する代わりに、
    // 「明示したかどうか」を知る手段がそこで消える
    let mut cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        // ここに来るのは derive とパーサの食い違いだけだが、--json の約束は
        // 同じく守る。**`format` を通すのは usage を添えるため**——`Parser::parse()` は
        // 内部で同じことをしており、ここだけ素っ気ない出力にする理由が無い
        Err(e) => return Err(argument_error(e.format(&mut Cli::command()))),
    };
    if let (Command::Cutout(args), Some(sub)) =
        (&mut cli.command, matches.subcommand_matches("cutout"))
    {
        args.fixed = OptimizeFixed {
            tolerance: from_command_line(sub, "tolerance"),
            bbox: from_command_line(sub, "bbox"),
            background_model: from_command_line(sub, "background_model"),
        };
        args.segment_fixed = from_command_line(sub, "segment");
        // **`--profile` が触りうる項目も同じ問いを立てる。** `--fill-ratio` の
        // 0.85 も `--background` の白も `default_value_t` なので、値だけでは
        // 「明示した」と「既定のまま」を区別できない。区別できなければ
        // 「明示指定 > profile > 既定」が成立しない——既定値が profile を
        // 常に押しのけるか、明示が常に黙殺されるかのどちらかになる。
        // **読み取りそのものは `cli/cutout.rs` にある**——引数の綴りを知っている
        // 場所に置かないと、id の綴り違いを単体テストで見張れない
        args.explicit = kiri::cli::explicit_options(sub);
    }
    Ok(cli)
}

/// 引数の段で落ちた失敗を出し、終了コードを返す。
///
/// `--json` が無い、または引数の誤りでない（`--help` / `--version`）なら
/// clap の作法のまま出す。`exit` は使わない——`main` が `ExitCode` を返す形を崩さない。
fn argument_error(e: clap::Error) -> ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    // MSRV 1.85 では if-let の連結が書けないので入れ子にする
    if kiri::cli::arg_error::wants_json(&args) {
        if let Some(error) = kiri::cli::arg_error::from_clap(&e, &Cli::command(), &args) {
            emit_error(&error, true);
            return ExitCode::from(error.exit_code() as u8);
        }
    }
    // clap と同じ順で出す（`Error::exit` の中身から `process::exit` だけを除いたもの）
    let _ = e.print();
    ExitCode::from(e.exit_code() as u8)
}

fn from_command_line(matches: &ArgMatches, id: &str) -> bool {
    matches.value_source(id) == Some(ValueSource::CommandLine)
}

/// 成功時も終了コードを返す。バッチは一部の項目が失敗しても処理を続けるため、
/// 「全体としては動いたが失敗がある」を表現する必要がある。
fn dispatch(cli: &Cli) -> Result<i32> {
    match &cli.command {
        Command::Info(args) => emit(cli.json, &commands::info::run(args)?, print_info)?,
        Command::Convert(args) => emit(cli.json, &commands::convert::run(args)?, print_process)?,
        Command::Resize(args) => emit(cli.json, &commands::resize::run(args)?, print_process)?,
        Command::Rotate(args) => emit(cli.json, &commands::rotate::run(args)?, print_process)?,
        Command::Crop(args) => emit(cli.json, &commands::crop::run(args)?, print_process)?,
        Command::Compare(args) => emit(cli.json, &commands::compare::run(args)?, print_compare)?,
        Command::Cutout(args) => {
            let report = commands::cutout::run(args)?;
            emit(cli.json, &report, print_cutout)?;
            // **`Err` 経路を通さない。** 処理は成功していて成果物も存在する。
            // `ErrorReport` へ差し替えると `outputs[]` も `mask` も消え、
            // 「何が不合格だったか」も「何が書かれたか」も追えなくなる。
            // batch が `failed > 0` で 4 を返しつつ `BatchReport` を出すのと
            // 同じ形である
            if report.compliance.as_ref().is_some_and(|c| !c.passed) {
                return Ok(ErrorKind::Compliance.exit_code());
            }
        }
        Command::Compose(args) => {
            let report = commands::compose::run(args)?;
            emit(cli.json, &report, print_compose)?;
            // **`Err` 経路を通さない。** 組むのは成功していて、成果物もある。
            // `lint` とまったく同じ扱いで、名乗りは `compliance.code` が行う
            if report.compliance.as_ref().is_some_and(|c| !c.passed) {
                return Ok(ErrorKind::Compliance.exit_code());
            }
        }
        Command::Lint(args) => match commands::lint_batch::run(args)? {
            Outcome::One(report) => {
                emit(cli.json, report.as_ref(), print_lint)?;
                // **`Err` 経路を通さない。** 検査は成功していて、対象のファイルも
                // そのままある。`ProfileViolation` を `Error::new` で作ると
                // `debug_assert!` で panic する設計になっている（exit 5 の code は
                // `ErrorBody` にならない）ので、名乗りは `LintReport.code` で行う
                if !report.passed {
                    return Ok(ErrorKind::Compliance.exit_code());
                }
            }
            Outcome::Many(report) => {
                emit(cli.json, &report, print_lint_batch)?;
                // **4 が 5 に優先する**（batch と同じ）。読めないファイルがある
                // ことが番号から消えないようにする
                if report.failed > 0 {
                    return Ok(ErrorKind::Processing.exit_code());
                }
                if report.rejected > 0 {
                    return Ok(ErrorKind::Compliance.exit_code());
                }
            }
        },
        Command::Model(args) => emit(
            cli.json,
            &commands::model::run(&args.command)?,
            print_models,
        )?,
        Command::Schema(args) => emit(cli.json, &commands::schema::run(args), print_schema)?,
        Command::Batch(args) => {
            let report = commands::batch::run(args)?;
            emit(cli.json, &report, print_batch)?;
            // 失敗した項目があれば処理失敗として知らせる。詳細は results[] にある。
            // **4 が 5 に優先する。** 両方あるときに 5 を返すと、成果物が
            // 1 つも無い項目があることが番号から消え、「見れば分かる結果」として
            // 扱われてしまう
            if report.failed > 0 {
                return Ok(ErrorKind::Processing.exit_code());
            }
            if report.rejected > 0 {
                return Ok(ErrorKind::Compliance.exit_code());
            }
        }
    }
    Ok(0)
}

/// 契約の人間向け要約。
///
/// **オプションの一覧はここに出さない。** 7 コマンド分を並べると 100 行を超えて
/// 読めなくなるし、人間には `--help` という専用の入口がある。テキスト出力で
/// 価値があるのは「どんな code が返りうるか」の見通しで、これは `--help` の
/// どこにも無い。完全な契約は `--json` が返す。
fn print_schema(report: &SchemaReport) {
    println!(
        "kiri {}  (schema {})",
        report.kiri_version, report.schema_version
    );
    // 絞った返答であることを名乗る。名乗らないと、1 行だけの「コマンド」欄を
    // 全コマンドと読まれる（JSON の `scope` と同じ理由）
    if let Some(command) = &report.scope.command {
        println!("{command} の分だけ（全体は kiri schema）");
    }

    println!("\nexit code");
    for e in &report.exit_codes {
        println!("  {}  {}", e.code, e.meaning);
    }

    if let Some(warnings) = &report.warnings {
        println!("\n警告 ({})", warnings.len());
        let w = column_width(warnings.iter().map(|e| e.code.as_str()));
        for e in warnings {
            println!("  {:<w$}  {}", e.code.as_str(), e.summary, w = w);
            if let Some(remedy) = e.remedy {
                println!("  {:<w$}  → {}", "", remedy, w = w);
            }
        }
    }

    if report.warnings.is_none() {
        // `--summary` は code の表を落とす。黙って消すと「code が無い」と読める
        println!("\n警告・エラーの一覧は kiri schema が返す");
    }

    if let Some(errors) = &report.errors {
        println!("\nエラー ({})", errors.len());
        let w = column_width(errors.iter().map(|e| e.code.as_str()));
        for e in errors {
            println!(
                "  {:<w$}  [{}]  {}",
                e.code.as_str(),
                e.exit_code,
                e.summary,
                w = w
            );
        }
    }

    // **オプション一覧を出さない方針に反しない。** ここに並ぶのは指定の綴りでは
    // なく**規格そのもの**で、性質としては上の 2 つの表と同じ「何が返りうるか /
    // 何を根拠に落ちるか」である。加えて `revision` と出典 URL は `--help` の
    // どこにも無い——`--profile` の候補は clap が配るが、「いつ時点の、誰の規定か」
    // はここでしか読めない。行数も表の大きさで決まり（1 プリセット 2 行）、
    // 7 コマンド分のオプションのように膨らまない
    println!("\nプロファイル ({})", report.profiles.len());
    let w = column_width(report.profiles.iter().map(|p| p.name));
    for p in &report.profiles {
        println!("  {:<w$}  {}  {}", p.name, p.revision, p.summary, w = w);
        println!("  {:<w$}  出典 {}", "", p.source, w = w);
    }

    // compose の規格は別の表である（cutout / lint の --profile では書けない）
    println!(
        "\ncompose のプロファイル ({})",
        report.compose_profiles.len()
    );
    let w = column_width(report.compose_profiles.iter().map(|p| p.name));
    for p in report.compose_profiles {
        println!("  {:<w$}  {}  {}", p.name, p.revision, p.summary, w = w);
        println!("  {:<w$}  出典 {}", "", p.source, w = w);
    }

    if !report.global_options.is_empty() {
        let names: Vec<&str> = report
            .global_options
            .iter()
            .map(|o| o.name.as_str())
            .collect();
        println!("\n全コマンドで受ける  {}", names.join("  "));
    }

    println!("\nコマンド");
    for c in &report.commands {
        println!("  {:<9}{}", c.name, c.about.as_deref().unwrap_or(""));
    }

    println!("\nオプションの既定値と綴りは --json が返す（kiri schema <command> --brief --json）");
}

/// 表の 1 列目を揃える幅（文字数）。
fn column_width<'a>(cells: impl Iterator<Item = &'a str>) -> usize {
    cells.map(|c| c.chars().count()).max().unwrap_or(0)
}

/// モデルの一覧を人間向けに出す。
///
/// **置いていないときこそ役に立つ出力である。** そのまま貼れる `curl` の
/// 1 行を出すのが主目的で、置いてある場合は突き合わせた結果を 1 行で言う。
fn print_models(report: &ModelReport) {
    if !report.segment_available {
        println!(
            "この build には segment 機能がありません（--features segment で入れ直してください）"
        );
    }
    for m in &report.models {
        println!("{}  {}  {}", m.name, human_bytes(m.bytes), m.license);
        println!("  URL       {}", m.url);
        println!("  入力寸法  {}x{}", m.input_size, m.input_size);
        println!("  MD5       {}  (配布元の名乗り)", m.md5);
        println!("  SHA-256   {}  (kiri が検証に使う)", m.sha256);
        println!(
            "  想定パス  {}",
            m.path.as_deref().unwrap_or("(決められません)")
        );
        match (m.verified, m.actual_bytes) {
            (Some(true), _) => println!("  状態      あり・検証済み"),
            // 大きさで弾いた側はダイジェストを持たない。**「合いません」と
            // だけ言うと、利用者は 176MB を舐めた結果だと読む**
            (Some(false), Some(actual)) => println!(
                "  状態      あり・**大きさが違います**（実際 {} / 想定 {}）",
                human_bytes(actual),
                human_bytes(m.bytes)
            ),
            (Some(false), None) => println!(
                "  状態      あり・**ダイジェストが合いません**（実際 {}）",
                m.actual_sha256.as_deref().unwrap_or("?")
            ),
            (None, _) => println!("  状態      なし"),
        }
        if m.verified != Some(true) {
            println!("  取得      {}", m.hint);
        }
    }
}

/// 推論そのものの報告。**走ったときしか出ない。**
fn print_segment(segment: Option<&SegmentReport>) {
    let Some(s) = segment else {
        return;
    };
    println!(
        "  モデル    {} {}x{}  確定 前景 {:.1}% / 背景 {:.1}%  不明 {:.1}%  ({} ms)",
        s.model,
        s.input_size,
        s.input_size,
        s.fg_ratio * 100.0,
        s.bg_ratio * 100.0,
        s.uncertain_ratio * 100.0,
        s.elapsed_ms
    );
    // 埋め戻したときだけ言う。0 は「何もしていない」で、行を足す情報が無い
    if let Some(filled) = s.filled_ratio.filter(|&f| f > 0.0) {
        println!(
            "  埋め戻し  モデルの外形の内側に食い込んだ窪み {:.2}% を商品へ戻した",
            filled * 100.0
        );
    }
}

/// 探索の要約。**走ったときしか出ない。**
///
/// 人間向けには「何通り試して、原寸で何回回して、何が選ばれたか」の 1 行で足りる。
/// 候補の一覧は 20 行になるのでテキストには出さない——比べたい人は `--json` を読む。
fn print_optimize(optimize: Option<&OptimizeReport>, settings: &SettingsReport) {
    let Some(o) = optimize else {
        return;
    };
    let finals = o.candidates.iter().filter(|c| c.stage == "final").count();
    let c = &o.chosen;
    println!(
        "  探索      {} 候補を {}px で試し、原寸で {} 回  ({} ms)",
        o.candidates.len(),
        o.searched_at,
        finals,
        o.elapsed_ms
    );
    // **モデルは効いた値と要求値の両方を出す。** 候補表が持つのは要求値
    // （`auto`）だが、すぐ上の「背景」ブロックは効いた値を語っているので、
    // 効いた値だけを出すと `--background-model auto` を写せる候補表の側と
    // 食い違い、要求値だけを出すと同じ画面で同じ語が 2 つの意味を持つ
    // **採らなかった候補には要求値だけを出す。** `settings` は返した結果
    // （既定の 1 回）のもので、この候補が効かせた値ではない
    let model = if !o.adopted || settings.background_model == c.background_model {
        c.background_model.to_string()
    } else {
        format!(
            "{}（要求 {}）",
            settings.background_model, c.background_model
        )
    };
    println!(
        "  {}tolerance {}  bbox {}  background-model {model}  (致命 {} / 品質 {:.2}{})",
        // 幅は「採用」の行と揃える（全角 2 字 + 半角 6 字 = 全角 5 字）
        if o.adopted {
            "採用      "
        } else {
            "探索の1位 "
        },
        c.tolerance,
        match c.bbox {
            Some([x1, y1, x2, y2]) => format!("{x1},{y1} - {x2},{y2}"),
            None => "なし".to_string(),
        },
        c.score.fatal,
        c.score.quality,
        if c.collapsed {
            " / 商品を飲んだ"
        } else {
            ""
        }
    );
    // **`--auto` はきれいな候補が無かった探索の結果を採らない。** 上の行を
    // 「採用」のまま出すと、使っていない設定を使ったと言うことになる
    if !o.adopted {
        // 理由は上の警告が言っている。ここでは何を返したかだけを言う
        println!(
            "  採用      なし（{}）",
            if o.returned == "segment" {
                "モデル（isnet）が示した範囲を既定の設定で切った結果を返しました"
            } else {
                "既定の設定で切った結果を返しました"
            }
        );
    }
}

/// `--json` なら JSON を、そうでなければ人間向けの要約を stdout に出す。
fn emit<T: Serialize>(json: bool, report: &T, print_text: fn(&T)) -> Result<()> {
    if json {
        print_json(report)
    } else {
        print_text(report);
        Ok(())
    }
}

fn print_json<T: Serialize>(value: &T) -> Result<()> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| Error::new(ErrorCode::JsonEncodeFailed, e.to_string()))?;
    println!("{text}");
    Ok(())
}

/// エラーを出す。**ここは panic してはならない。**
///
/// `println!` は書けなければ panic する（読み手が先に閉じたパイプなど）。
/// ここは `panic_guard::catch` の外なので、panic すれば exit 101 に戻って
/// しまう。書けなかったことは黙って捨てる——書く相手がもう居ない。
fn emit_error(error: &Error, json: bool) {
    use std::io::Write;
    if json {
        let report = ErrorReport::from(error);
        match serde_json::to_string_pretty(&report) {
            Ok(text) => {
                let _ = writeln!(std::io::stdout(), "{text}");
            }
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "エラー: {error}（JSON化にも失敗: {e}）");
            }
        }
    } else {
        let _ = writeln!(std::io::stderr(), "エラー: {error}");
    }
}

fn print_info(report: &InfoReport) {
    let [r, g, b] = report.background.rgb;
    println!("{}", report.input);
    println!("  寸法      {} x {}", report.width, report.height);
    println!("  形式      {}", report.format);
    println!(
        "  EXIF回転  {}{}",
        report.exif_orientation,
        if report.orientation_applied {
            " (適用済み)"
        } else {
            ""
        }
    );
    // 名乗りが色空間名と食い違うときは名乗りのほうを出す。sRGB 相当と判定して
    // 素通ししたとき、どのプロファイルが付いていたのかがここでしか分からない
    let icc = match &report.color_profile {
        Some(name) if *name != report.color_space => format!(" (ICC '{name}')"),
        _ if report.icc_profile => " (ICCあり)".to_string(),
        _ => String::new(),
    };
    println!(
        "  色空間    {}{}{}",
        report.color_space,
        icc,
        if report.color_converted {
            " → sRGB に変換"
        } else {
            ""
        }
    );
    println!(
        "  透過      {}",
        if report.has_alpha { "あり" } else { "なし" }
    );
    println!(
        "  背景色    #{r:02X}{g:02X}{b:02X}  (均一度 {:.2})",
        report.background.uniformity
    );
    print_perimeter(&report.background);
    print_segment(report.segment.as_ref());
    print_subject(report.subject.as_ref());
    print_warnings(&report.warnings);
}

/// dry-run の行頭に付ける印。
///
/// 人間向けの出力でも「書いていない」を最初に言う。パスとバイト数だけが
/// 並んでいると、ファイルが出来ている前提で次の作業に移ってしまう。
fn dry_run_prefix(dry_run: bool) -> &'static str {
    if dry_run { "[dry-run] " } else { "" }
}

fn print_process(report: &ProcessReport) {
    for out in &report.outputs {
        println!(
            "{}{}  {}x{}  {}  {}  ({} ms)",
            dry_run_prefix(report.dry_run),
            out.path,
            out.width,
            out.height,
            out.format,
            human_bytes(out.bytes),
            report.elapsed_ms
        );
    }
    print_color(&report.color_space, report.color_converted);
    print_rotate(report.rotate.as_ref());
    print_warnings(&report.warnings);
}

fn print_compare(report: &CompareReport) {
    println!(
        "欠け {:.2}%  漏れ {:.2}%  （正解の商品の面積に対する割合、{} ms）",
        report.missing * 100.0,
        report.leak * 100.0,
        report.elapsed_ms
    );
    for (i, r) in report.regions.iter().enumerate() {
        match r {
            Some(r) => println!(
                "  範囲 {}  欠け {}px  漏れ {}px",
                i + 1,
                r.missing_px,
                r.leak_px
            ),
            None => println!("  範囲 {}  画像の外", i + 1),
        }
    }
    if let Some(path) = &report.output {
        println!("  差分 {path}");
    }
    print_warnings(&report.warnings);
}

/// 回したときだけ 1 行出す。
///
/// 無劣化かどうかを添える。90 度単位とそれ以外では、同じ「回した」でも
/// 出力の意味が違う（前者は色が 1 バイトも変わらない）
fn print_rotate(rotate: Option<&RotateReport>) {
    let Some(r) = rotate else {
        return;
    };
    println!(
        "  回転      {}°  ({})",
        r.angle,
        if r.resampled {
            "再サンプリング"
        } else {
            "無劣化"
        }
    );
}

/// 色を触ったときだけ知らせる。sRGB の素材で毎回 1 行増えても意味がない。
fn print_color(space: &str, converted: bool) {
    if converted {
        println!("  色空間    {space} → sRGB に変換");
    }
}

fn print_cutout(report: &CutoutReport) {
    let [r, g, b] = report.background.rgb;
    for out in &report.outputs {
        println!(
            "{}{}  {}x{}  {}  {}  ({} ms)",
            dry_run_prefix(report.dry_run),
            out.path,
            out.width,
            out.height,
            out.format,
            human_bytes(out.bytes),
            report.elapsed_ms
        );
    }
    print_color(&report.color_space, report.color_converted);
    println!(
        "  背景色    #{r:02X}{g:02X}{b:02X}  (均一度 {:.2}, tolerance {})",
        report.background.uniformity, report.settings.tolerance
    );
    print_perimeter(&report.background);
    print_segment(report.segment.as_ref());
    print_optimize(report.optimize.as_ref(), &report.settings);
    // 指示を渡したときだけ 1 行増やす。**どの入口が効いたかまで出す**のは、
    // 渡したはずの入口が並びに無いことが「その指示は空だった」を意味するため
    // （そのときは CONSTRAINT_EMPTY も出る）。
    //
    // 画素数を添えるのは、比率が桁落ちするためである。20MP の 400 画素は
    // 0.0% と表示されるが、指示としては確かに置かれている
    if let Some(c) = &report.constraints {
        println!(
            "  制約      前景 {:.1}% ({} px)  背景 {:.1}% ({} px)  ({})",
            c.fg_ratio * 100.0,
            c.fg_pixels,
            c.bg_ratio * 100.0,
            c.bg_pixels,
            c.sources.join(", ")
        );
    }
    println!("  前景比率  {:.1}%", report.mask.foreground_ratio * 100.0);
    if let Some(sep) = report.mask.separability {
        // tolerance と並べて出す。両者の大小そのものが判断材料であるため
        println!(
            "  境界色差  ΔE {sep:.1}  (tolerance {})",
            report.settings.tolerance
        );
    }
    // 「境界色差」の並びに合わせて、境界の質を語る値をここへ続ける。
    // どちらも長辺 1000px 換算／割合で、しきい値と並べて初めて読める
    if let Some(roughness) = report.mask.contour_roughness {
        println!(
            "  輪郭粗さ  {roughness:.2} px  (1000px 換算, 警告 {:.2} 超)",
            kiri::cutout::diagnostics::CONTOUR_ROUGH_WARN
        );
    }
    if let Some(rim) = report.mask.rim_contamination {
        println!(
            "  縁の汚染  {:.1}%  (警告 {:.1}% 超)",
            rim * 100.0,
            kiri::cutout::diagnostics::RIM_CONTAMINATION_WARN * 100.0
        );
    }
    match report.mask.bbox {
        Some([x1, y1, x2, y2]) => println!("  前景範囲  {x1},{y1} - {x2},{y2}"),
        None => println!("  前景範囲  なし"),
    }
    if report.mask.touches_edge {
        println!("  外周接触  あり");
    }
    // 切り抜き → 回転 → キャンバス の順に並べる。**`前景範囲` は回す前の
    // 座標**なので、そのすぐ後に「この後で回した」と言う位置がここである
    print_rotate(report.rotate.as_ref());
    if let Some(c) = &report.canvas {
        println!(
            "  キャンバス {}x{}  占有率 {:.0}%  配置 {}x{} @ {},{}  (倍率 {:.2})",
            c.width,
            c.height,
            c.fill_ratio * 100.0,
            c.content[0],
            c.content[1],
            c.offset[0],
            c.offset[1],
            c.scale
        );
    }
    if let Some(path) = &report.mask.debug_mask {
        println!("  マスク    {path}");
    }
    if let Some(path) = &report.preview {
        println!("  プレビュー  {path}");
    }
    print_subject(report.subject.as_ref());
    print_compliance(report.compliance.as_ref());
    print_warnings(&report.warnings);
}

/// 合否を人間向けに出す。**`--fail-on` を渡したときだけ 1 行以上増える。**
///
/// 落ちた条件は 1 行に 1 つ、実測値としきい値を並べて出す。まとめて
/// 「不合格です」とだけ言うと、次に何を直せばよいかが JSON を読むまで分からない。
/// **通った条件は行にせず、見た件数をヘッダで言う**——「見た上で通った」と
/// 「そもそも見ていない」の区別は伝わるが、20 行を埋める価値は無い
/// （内訳は `compliance.checks[]` が全部持っている）。
fn print_compliance(compliance: Option<&ComplianceReport>) {
    let Some(c) = compliance else {
        return;
    };
    let failed = c
        .checks
        .iter()
        .filter(|check| check.status != compliance::PASS)
        .count();
    println!(
        "  規格      {}  {} 件中 {failed} 件不合格  (--fail-on {})",
        if c.passed { "合格" } else { "不合格" },
        c.checks.len(),
        c.fail_on
    );
    for check in &c.checks {
        if check.status == compliance::PASS {
            continue;
        }
        let detail = match (
            check.status,
            &check.actual,
            check.operator,
            &check.threshold,
        ) {
            (compliance::UNMEASURABLE, _, _, _) => "測れず".to_string(),
            (_, Some(actual), Some(op), Some(threshold)) => {
                format!("{actual} {} {threshold}", compliance::symbol_of(op))
            }
            // 固定のしきい値を持たない条件（NOT_SEPARABLE、外周接触）は
            // 実測値だけを出す。比べた相手は警告の message が言う
            (_, Some(actual), _, _) => actual.to_string(),
            _ => String::new(),
        };
        println!(
            "    x {} {}{}",
            check.name,
            detail,
            match check.code {
                Some(code) => format!("  {}", code.as_str()),
                None => String::new(),
            }
        );
    }
}

/// compose の人間向けの行。
///
/// **実測を先に出す。** 書いた値は spec を見れば分かるが、置かれた矩形は
/// 走らせないと分からない。はみ出しとコントラストはその場で読めるように
/// 同じ行へ添える。
fn print_compose(report: &ComposeReport) {
    println!("{}", report.spec);
    if let Some(profile) = &report.profile {
        println!("  規格      {} ({})", profile.name, profile.revision);
    }
    println!(
        "  canvas    {} x {}{}",
        report.canvas.width,
        report.canvas.height,
        match &report.canvas.background {
            Some(color) => format!("  {color}"),
            None => "  (透明)".to_string(),
        }
    );
    if let Some(font) = &report.font {
        println!(
            "  font      {}{}",
            font.family,
            match &font.path {
                Some(path) => format!("  {path}"),
                None => String::new(),
            }
        );
    }
    for layer in &report.layers {
        let [x, y, w, h] = layer.placed;
        println!(
            "    {:<10} {:<5} {:>7.1},{:>7.1} {:>7.1}x{:<7.1}",
            layer.id, layer.kind, x, y, w, h
        );
        if let Some(over) = layer.text_overflow.filter(|&over| over > 0.0) {
            println!("               はみ出し {over:.1}px");
        }
        // **最上位と違うファイルで組んだ層だけ**名乗る（同じ family でも weight で
        // 別ファイルの face を引いた層を含む）。全部の層に同じ行を並べると、
        // 違う 1 行が埋もれる
        if let Some(font) = layer.font.as_ref().filter(|f| {
            report
                .font
                .as_ref()
                .is_none_or(|top| top.family != f.font.family || top.path != f.font.path)
        }) {
            println!(
                "               字体 {} ({}){}",
                font.font.family,
                font.weight,
                match &font.font.path {
                    Some(path) => format!("  {path}"),
                    None => String::new(),
                }
            );
        }
        if let Some(contrast) = layer.text_contrast {
            println!("               コントラスト {contrast:.2}");
        }
        for d in layer.display.iter().flatten() {
            println!(
                "               {} {}px  {:.1}px  {}{}{}",
                d.name,
                d.width,
                d.size_px,
                d.contrast.map_or_else(
                    || "コントラスト -".to_string(),
                    |c| format!("コントラスト {c:.2}")
                ),
                // 縁取りのある層だけ、何と比べたかを添える
                match d.against {
                    Some(kiri::compose::display::Against::Stroke) => "（縁と）",
                    Some(kiri::compose::display::Against::Ground) => "（地と）",
                    None => "",
                },
                if d.legible {
                    String::new()
                } else {
                    let reasons: Vec<&str> = d.reasons.iter().map(|r| r.as_str()).collect();
                    format!("  読めない ({})", reasons.join(", "))
                }
            );
        }
    }
    println!(
        "  出力      {} {} x {}  {} バイト{}",
        report.output.format,
        report.output.width,
        report.output.height,
        report.output.bytes,
        if report.dry_run { "  (dry-run)" } else { "" }
    );
    for p in report.previews.iter().flatten() {
        println!(
            "  preview   {} {} x {}  {}",
            p.display, p.width, p.height, p.path
        );
    }
    if let Some(compliance) = &report.compliance {
        println!(
            "  fail-on   {}  {}",
            compliance.fail_on,
            if compliance.passed {
                "合格"
            } else {
                "不合格"
            }
        );
        for check in &compliance.checks {
            let mark = status_mark(check.status);
            let actual = check
                .actual
                .as_ref()
                .map_or_else(|| check.status.to_string(), |v| v.to_string());
            println!("    {mark} {:<15} {actual}", check.metric);
        }
    }
    print_warnings(&report.warnings);
}

/// `kiri lint` の結果を人間向けに出す。
///
/// `print_compliance` を手本にしつつ、**通った条件も 1 行ずつ出す。**
/// あちらが通った条件を畳むのは、`--fail-on default` が 20 行近くを埋めて
/// 切り抜きの要約を押し流すからである。lint は検査そのものが用件で、
/// 行数も規格の条件の数（多くても 9）で決まるので、押し流すものが無い。
/// **何を見て何を見ていないかが一目で分かること**のほうがここでは重い。
fn print_lint(report: &LintReport) {
    println!("{}", report.input);
    println!(
        "  規格      {} ({})  {}",
        report.profile.name,
        report.profile.revision,
        if report.passed { "合格" } else { "不合格" }
    );
    println!(
        "  対象      {} {} x {}  {} バイト",
        report.format, report.width, report.height, report.file_size
    );
    for check in &report.checks {
        let mark = status_mark(check.status);
        let detail = match (&check.expected, &check.actual) {
            (Some(expected), Some(actual)) => format!("{actual}  (要求 {expected})"),
            (Some(expected), None) => format!("{}  (要求 {expected})", check.status),
            _ => check.status.to_string(),
        };
        println!("    {mark} {:<13} {detail}", check.name);
    }
    if let Some(code) = report.code {
        println!("  code      {}", code.as_str());
    }
    print_warnings(&report.warnings);
}

/// `kiri lint` の束を人間向けに出す。
///
/// **1 件 1 行。** 数百点を並べるので、通った条件は畳み、落ちた条件の名前だけを
/// 行に添える（中身は `--json` の `results[].result.checks[]` にある）。印は
/// batch と同じで、`R` は規格に触れた、`E` は読めなかった、`!` は警告が付いた
fn print_lint_batch(report: &LintBatchReport) {
    for item in &report.results {
        match (&item.result, &item.error) {
            (Some(r), _) => {
                let mark = match (r.passed, r.warnings.is_empty()) {
                    (false, _) => "R",
                    (true, true) => " ",
                    (true, false) => "!",
                };
                let failing: Vec<String> = r
                    .checks
                    .iter()
                    .filter(|c| c.status != compliance::PASS)
                    .map(|c| format!("{}={}", c.name, c.status))
                    .collect();
                if failing.is_empty() {
                    println!("{mark} {}", item.input);
                } else {
                    println!("{mark} {}  {}", item.input, failing.join(" "));
                }
            }
            (None, Some(e)) => println!("E {}  {}: {}", item.input, e.code.as_str(), e.message),
            (None, None) => println!("E {}", item.input),
        }
    }
    println!(
        "\n規格 {} ({})  {} 件: 合格 {} / 不合格 {} / 読めない {}  (警告つき {})",
        report.profile.name,
        report.profile.revision,
        report.total,
        report.succeeded - report.rejected,
        report.rejected,
        report.failed,
        report.with_warnings
    );
    for tally in &report.checks {
        let mut parts = vec![format!("pass {}", tally.pass)];
        for (n, label) in [
            (tally.fail, "fail"),
            (tally.unmeasurable, "unmeasurable"),
            (tally.skipped, "skipped"),
        ] {
            if n > 0 {
                parts.push(format!("{label} {n}"));
            }
        }
        println!("  {:<13} {}", tally.name, parts.join(" / "));
    }
}

/// 判定の印。3 通りに分ける。`-` は「見ていない」で、`x` の
/// 「見た上で落ちた」とは次の一手が違う
fn status_mark(status: &str) -> &'static str {
    match status {
        compliance::PASS => "o",
        compliance::FAIL => "x",
        _ => "-",
    }
}

fn print_batch(report: &BatchReport) {
    for item in &report.results {
        // **前回のまま飛ばした項目は `=` で並べる。** 警告は前回の実行で出し終えて
        // いるので繰り返さない（中身は `--json` の `results[].result` に残る）
        if item.skipped {
            let outputs = item
                .result
                .as_ref()
                .map(|r| r.outputs_json().to_value())
                .unwrap_or_default();
            for out in outputs.as_array().into_iter().flatten() {
                println!(
                    "= {}  {}x{}  {}  (前回のまま)",
                    out["path"].as_str().unwrap_or_default(),
                    out["width"].as_u64().unwrap_or_default(),
                    out["height"].as_u64().unwrap_or_default(),
                    human_bytes(out["bytes"].as_u64().unwrap_or_default())
                );
            }
            for (path, bytes) in item.compose.iter().flat_map(|c| c.output_files()) {
                println!("= {path}  {}  (前回のまま)", human_bytes(bytes));
            }
            continue;
        }
        match (item.result.as_ref().and_then(|r| r.as_fresh()), &item.error) {
            (Some(r), _) => {
                // **不合格は警告より強い印にする。** `!` は「目視で確かめて
                // ほしい」で、`R` は「条件に照らして落ちた」である。同じ印に
                // すると、数百行の中で仕分ける手がかりが 1 つ減る
                let mark = match (item.status, r.warnings.is_empty()) {
                    (kiri::commands::batch::REJECTED, _) => "R",
                    (_, true) => " ",
                    (_, false) => "!",
                };
                // **派生を全部並べる。** 1 本目だけでは、`--sizes` を渡した
                // 実行で書かれたファイルの大半が画面に出ない。行そのものにも
                // 印を付けるのは、サマリが数百行の
                // 後ろにあり、途中の 1 行だけを見た目には成果物が出来ている
                // ように読めるためである。**行頭の印は項目ごとの警告を指す**
                // ので、同じ項目の派生には同じ印が並ぶ
                for out in &r.outputs {
                    println!(
                        "{mark} {}{}  {}x{}  {}",
                        dry_run_prefix(r.dry_run),
                        out.path,
                        out.width,
                        out.height,
                        human_bytes(out.bytes)
                    );
                }
                // hint も出す。単体実行では出るのに batch でだけ消えると、
                // **同じ画像の同じ失敗が、呼び方によって回復できたりできなかったり
                // する。** 行頭に入力名を置く体裁だけを揃えて、中身は落とさない
                for w in &r.warnings {
                    eprintln!("  警告 [{}]: {}", item.input, w.message);
                    if let Some(hint) = &w.hint {
                        eprintln!("         {hint}");
                    }
                }
                if let Some(ItemCompose::Fresh(composed)) = &item.compose {
                    print_batch_compose(&item.input, composed);
                }
            }
            (_, Some(e)) => {
                println!("x {}  失敗", item.input);
                eprintln!(
                    "  エラー [{}]: {}: {}",
                    item.input,
                    e.code.as_str(),
                    e.message
                );
            }
            _ => {}
        }
    }
    // 実行全体に掛かる警告はサマリの直前に出す。項目の行に混ぜると
    // 「どの項目の話か」に読めてしまう（`MANIFEST_PARTIAL` はどの項目の話でもない）
    print_warnings(&report.warnings);
    // 飛ばした件数は `--state` で飛ばしたときだけ添える。渡さない実行の 1 行は変えない
    let skipped = if report.skipped > 0 {
        format!("、{} 件は前回のまま", report.skipped)
    } else {
        String::new()
    };
    println!(
        "\n{}{} 件中 {} 件成功、{} 件失敗、{} 件不合格、{} 件に警告{skipped}  ({} ms)",
        dry_run_prefix(report.dry_run),
        report.total,
        report.succeeded,
        report.failed,
        report.rejected,
        report.with_warnings,
        report.elapsed_ms
    );
}

/// spec の `compose` で組んだ 1 枚ずつを、切り抜きの行の後に並べる。
///
/// 印は切り抜きの行と同じ規則（`R` 不合格 / `!` 警告 / `x` 失敗）で、
/// **組んだ 1 枚それぞれに付ける**。項目の印は切り抜きの警告を指すので、
/// 組んだ側の失敗をそこへ混ぜない。
fn print_batch_compose(input: &str, composed: &[BatchComposeReport]) {
    for c in composed {
        match (&c.result, &c.error) {
            (Some(r), _) => {
                let mark = match (c.status, r.warnings.is_empty()) {
                    (kiri::commands::batch::REJECTED, _) => "R",
                    (_, true) => " ",
                    (_, false) => "!",
                };
                println!(
                    "{mark} {}  {}x{}  {}  (compose {})",
                    r.output.path,
                    r.output.width,
                    r.output.height,
                    human_bytes(r.output.bytes),
                    c.name
                );
                for w in &r.warnings {
                    eprintln!("  警告 [{input} / {}]: {}", c.name, w.message);
                    if let Some(hint) = &w.hint {
                        eprintln!("         {hint}");
                    }
                }
            }
            (None, Some(e)) => {
                println!("x {}  失敗  (compose {})", c.output, c.name);
                eprintln!(
                    "  エラー [{input} / {}]: {}: {}",
                    c.name,
                    e.code.as_str(),
                    e.message
                );
                if let Some(hint) = &e.hint {
                    eprintln!("         {hint}");
                }
            }
            (None, None) => println!("  [dry-run] {}  (compose {})", c.output, c.name),
        }
    }
}

/// 主体候補の位置を 1 行で出す。
///
/// そのまま `--bbox <値> --normalized` へ貼れる並びにしてある。人間が読む側でも
/// 「どこを商品と見たか」が数値で分かることが、結果を疑うための取っ掛かりになる。
/// 検出できなかったときは黙る。テキスト出力は人間向けなので、無いものを
/// 「なし」と 1 行使って言う価値が薄い（JSON 側は null を必ず返す）。
///
/// **丸めは `bbox_argument` に任せる。** ここで見栄えのために小数第 2 位へ
/// 落とすと、同じ矩形が「テキストの行」と「警告の hint」で二通りに出る。
/// しかも貼り付け可能と謳っている側が狭いほうで、`bbox_argument` 自身の
/// コメントどおり 20MP では 28px 内側に入る。bbox の外は色によらず背景と
/// 確定されるため、その差はそのまま商品の欠けになる。
fn print_subject(subject: Option<&SubjectReport>) {
    let Some(s) = subject else {
        return;
    };
    println!(
        "  主体候補  {}  (面積 {:.1}%, 信頼度 {}, {} 由来)",
        bbox_argument(s.normalized_bbox),
        s.area_ratio * 100.0,
        match s.confidence {
            Confidence::High => "high",
            Confidence::Low => "low",
        },
        s.source
    );
    // **候補が 2 つ以上あるときだけ並べる。** 1 つなら上の行と同じ矩形である。
    // 先頭は主体そのものなので、2 つ目から書く
    for (i, c) in s.candidates.iter().enumerate().skip(1) {
        println!(
            "  候補 {}    {}  (面積 {:.1}%)",
            i + 1,
            bbox_argument(c.normalized_bbox),
            c.area_ratio * 100.0
        );
    }
    // **傾きは測れたときだけ 1 行増やす。** 測れなかった（丸いものなど）を
    // 「0 度」と書くと、傾いていないと測り切ったように読める
    if let Some(deg) = s.level_rotation {
        // **測れたことと信用できることは別である。** 最小外接矩形が向きを語るのは
        // 形が矩形に近いときだけで、円に取っ手が 1 本生えた形では答えが輪郭の
        // 量子化で決まる（水平に置いたフライパンに -21.7 度が high で出る）。
        // `--rotate auto` が止める条件と同じものを、人が読む行でも断らないと、
        // **この行だけが誤った角度を勧め続ける**ことになる
        match s.level_fill_ratio {
            Some(fill) if fill < TILT_SHAPE_MIN_FILL => println!(
                "  傾き      --rotate {deg} と出たが、形が矩形から遠く当てにならない\
                 （充填率 {fill:.3} < {TILT_SHAPE_MIN_FILL:.2}。--rotate auto も適用しない）"
            ),
            _ => println!("  傾き      --rotate {deg} で水平になる"),
        }
    }
}

fn print_perimeter(bg: &BackgroundReport) {
    let d = &bg.perimeter_delta_e;
    println!(
        "  外周ΔE    p50 {:.1}  p90 {:.1}  max {:.1}",
        d.p50, d.p90, d.max
    );
    // 照明場を使ったときだけ 1 行増やす。1 色なら残差は上の行と同じ値になり、
    // 同じ数を二通りで見せることにしかならない
    if bg.model == "field" {
        let r = &bg.residual;
        println!(
            "  場の残差  p50 {:.1}  p90 {:.1}  max {:.1}  (場の振れ幅 ΔE {:.1}〜{:.1})",
            r.p50, r.p90, r.max, bg.field_range[0], bg.field_range[1]
        );
    }
    // 色のばらつき（外周ΔE）と別に出す。両者は別の失敗を予告するためで、
    // ざらつきは tolerance ではなく堤防のほうを狂わせる
    let t = &bg.texture;
    println!("  外周勾配  p50 {:.1}  p90 {:.1}", t.p50, t.p90);
}

/// 人間向けの警告表示。
///
/// `code` はテキストには出さない。JSON が持っている以上ここでは冗長で、
/// 読み手（人間）には文言のほうが速い。`hint` は次の行へインデントして出す。
/// 「何が起きたか」と「次に何をするか」を 1 行に詰めると、後者が読み飛ばされる。
fn print_warnings(warnings: &[Warning]) {
    for w in warnings {
        eprintln!("警告: {}", w.message);
        if let Some(hint) = &w.hint {
            eprintln!("      {hint}");
        }
    }
}

fn human_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    let b = bytes as f64;
    if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}
