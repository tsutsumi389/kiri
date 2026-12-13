//! 値の読み方（fields）

use super::max_bytes::ladder;
use super::schema::{codes_of, published_docs};
use super::*;

/// ドット区切りの path で JSON を辿る。無ければ None。
///
/// `candidates[]` のように `[]` で終わる区間は配列で、その先は要素の中を指す。
/// **要素は 1 つ目だけを見る。** 契約が言っているのは「どの要素もこの形を
/// 持つ」であって、空の配列はそもそも path を確かめる材料にならない。
fn pick<'a>(report: &'a Value, path: &str) -> Option<&'a Value> {
    let mut node = report;
    for segment in path.split('.') {
        match segment.strip_suffix("[]") {
            Some(name) => node = node.get(name)?.get(0)?,
            None => node = node.get(segment)?,
        }
    }
    Some(node)
}

/// しきい値は実装の定数と同じ値で配られる。
///
/// **散文では配れない種類の情報である。** 警告はしきい値を越えたときにしか
/// 出ないので、出ていない値が良いのか悪いのかは、しきい値を知らなければ
/// 判断できない。そこを知るために README を読ませるのでは、`kiri schema` が
/// 契約を配る意味が半分しか果たせない。
#[test]
fn schema_publishes_the_thresholds_behind_the_warnings() {
    let v = schema_json();
    let fields = fields_of(&v);
    assert!(!fields.is_empty(), "fields が空: {v}");

    let field = |path: &str| -> Value {
        fields
            .iter()
            .find(|f| f["path"] == path)
            .unwrap_or_else(|| panic!("{path} が fields に無い"))
            .clone()
    };

    let warn = |path: &str, code: &str| -> Value {
        field(path)["warns"]
            .as_array()
            .unwrap_or_else(|| panic!("{path} が warns を持たない"))
            .iter()
            .find(|w| w["code"] == code)
            .unwrap_or_else(|| panic!("{path} に {code} が無い"))
            .clone()
    };

    // 実装の定数をそのまま配る。書き写した数値はここで落ちる
    assert_eq!(
        warn("background.uniformity", "LOW_UNIFORMITY")["threshold"]
            .as_f64()
            .unwrap(),
        kiri::cutout::background::MIN_UNIFORMITY
    );
    assert_eq!(
        warn("mask.halo_ratio", "HALO_REMAINS")["threshold"]
            .as_f64()
            .unwrap(),
        kiri::cutout::diagnostics::HALO_WARN
    );
    assert_eq!(
        warn("mask.foreground_ratio", "FOREGROUND_TOO_SMALL")["threshold"]
            .as_f64()
            .unwrap(),
        kiri::cutout::MIN_FOREGROUND_RATIO
    );
    assert_eq!(
        warn("mask.foreground_ratio", "FOREGROUND_TOO_LARGE")["threshold"]
            .as_f64()
            .unwrap(),
        kiri::cutout::MAX_FOREGROUND_RATIO
    );

    // 信頼度 high の 3 条件も同じ形で配る
    let gate = |path: &str| -> Value { field(path)["gates"].clone() };
    assert_eq!(
        gate("subject.area_ratio")["threshold"].as_f64().unwrap(),
        kiri::cutout::subject::MIN_AREA_RATIO
    );
    assert_eq!(
        gate("subject.capture_ratio")["threshold"].as_f64().unwrap(),
        kiri::cutout::subject::MIN_CAPTURE_RATIO
    );
    assert_eq!(
        gate("subject.leftover_ratio")["threshold"]
            .as_f64()
            .unwrap(),
        kiri::cutout::subject::MAX_LEFTOVER_RATIO
    );
    assert_eq!(gate("subject.area_ratio")["confidence"], "high");

    // 警告の code は契約に載っているものだけ
    let known = codes_of(&v, "warnings");
    for f in &fields {
        for w in f["warns"].as_array().unwrap_or(&vec![]) {
            let code = w["code"].as_str().unwrap().to_string();
            assert!(known.contains(&code), "{} の {code} が未知", f["path"]);
            assert!(
                ["lt", "lte", "gt", "gte"].contains(&w["operator"].as_str().unwrap()),
                "{} の operator が不正: {w}",
                f["path"]
            );
        }
    }
}

/// 配る文面に、日本語どうしの間の半角スペースが混ざっていない。
///
/// Rust の行継続（`\` の前のスペース）と clap の doc コメント連結（改行を
/// スペースへ置き換える）は、どちらも英文を前提にしている。日本語では
/// 「固定の しきい値」のような隙間になって残る。**`--help` では折り返しに
/// 紛れて見えないが、schema は文面をそのまま配る**ので、受け取った側が
/// 人間に見せたときに露出する。
///
/// 複数行で書きたい doc コメントは、空行で段落に分ける（clap が 1 行目を
/// `summary`、以降を `detail` に回す）。文字列リテラルは `\` の前の
/// スペースを落とす。
#[test]
fn the_published_prose_has_no_stray_spaces() {
    let v = schema_json();
    let japanese = |c: char| {
        matches!(c,
            'ぁ'..='ん' | 'ァ'..='ヶ' | '一'..='\u{9fff}'
            | 'ー' | '。' | '、' | '「' | '」' | '（' | '）')
    };

    let mut stray = Vec::new();
    // **隙間は 1 文字とは限らない。** 3 文字の窓で「日本語・空白・日本語」を
    // 探していた頃は、**行継続を書き忘れた箇所を 1 つも拾えなかった**——`\` の
    // 無い文字列リテラルは改行と次行の字下げをそのまま抱えるので、隙間が
    // 改行 1 つと空白 17 個になり、窓の 3 文字目が空白のままになる。
    // 仕掛けた網が一番大きな獲物だけを通す形で、実際 `schema.rs` の 5 箇所が
    // そうやって漏れていた。**空白の連なりを 1 つの隙間として見る。**
    //
    // 改行も隙間に含めるが、**空白を 1 つも含まない改行は咎めない**——
    // `--fail-on` の長いヘルプのように、段落を分けるために意図して置いた `\n`
    // は正しい書き方である。
    let mut check = |label: String, text: Option<&str>| {
        let Some(text) = text else { return };
        let chars: Vec<char> = text.chars().collect();
        let gap = |c: char| c == ' ' || c == '\n';
        let mut i = 0;
        while i < chars.len() {
            if !gap(chars[i]) {
                i += 1;
                continue;
            }
            let start = i;
            while i < chars.len() && gap(chars[i]) {
                i += 1;
            }
            let (Some(&before), Some(&after)) = (chars.get(start.wrapping_sub(1)), chars.get(i))
            else {
                continue;
            };
            let spaces = chars[start..i].iter().filter(|&&c| c == ' ').count();
            // **日本語の直後に空白が 2 つ以上続いたら、後ろが何であれ書き損じ。**
            // 行継続を書き忘れた箇所の半分は次の行が英数字で始まっており
            // （「回る）。<空白>true なら」）、両隣が日本語であることを求めると
            // そこを見逃す。列を揃えるための 2 連スペース（`off  … `）は
            // 英数字の後ろにしか現れないので、これで取り違えない
            if spaces > 0 && japanese(before) && (japanese(after) || spaces >= 2) {
                stray.push(format!(
                    "{label}: 「{before}{}{after}」（空白 {spaces} 個）",
                    " ".repeat(spaces),
                ));
            }
        }
    };

    for f in v["fields"].as_array().unwrap() {
        let path = f["path"].as_str().unwrap();
        check(format!("fields/{path}/summary"), f["summary"].as_str());
        check(format!("fields/{path}/notes"), f["notes"].as_str());
        check(
            format!("fields/{path}/null_means"),
            f["null_means"].as_str(),
        );
    }
    for section in ["warnings", "errors"] {
        for e in v[section].as_array().unwrap() {
            let code = e["code"].as_str().unwrap();
            check(format!("{section}/{code}"), e["summary"].as_str());
            check(format!("{section}/{code}/remedy"), e["remedy"].as_str());
        }
    }
    for e in v["compose_spec"].as_array().unwrap() {
        let at = e["at"].as_str().unwrap();
        check(format!("compose_spec/{at}"), e["summary"].as_str());
    }
    for p in v["profiles"].as_array().unwrap() {
        let name = p["name"].as_str().unwrap();
        check(format!("profiles/{name}"), p["summary"].as_str());
    }
    let empty = vec![];
    for c in v["commands"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        for arg in c["options"]
            .as_array()
            .unwrap()
            .iter()
            .chain(c["arguments"].as_array().unwrap_or(&empty))
        {
            let option = arg["name"].as_str().unwrap();
            check(format!("{name} {option}/summary"), arg["summary"].as_str());
            check(format!("{name} {option}/detail"), arg["detail"].as_str());
        }
    }

    assert!(
        stray.is_empty(),
        "配る文面に余分な半角スペースがある（{} 件）:\n{}",
        stray.len(),
        stray.join("\n")
    );
}

/// 配る文書の警告の表は、契約の `warnings[]` を 1 つも落としていない。
///
/// 表の直後に「この表は `kiri schema --json` の `warnings[]` が同じものを返す」と
/// 書いてある。ところが `every_code_named_in_the_docs_exists` は**文書 → カタログ**の
/// 向きしか見ないので、**カタログへ足して表へ足し忘れる**と素通りする。実際
/// Phase 19 の 2 つがそうやって抜けた。逆向きをここで塞ぐ。
///
/// 見るのは警告だけである。文書は error の全一覧を持たない（持つと名乗っても
/// いない）ので、同じ表明を errors[] へ広げると「文書に無いから落ちる」だけの
/// 検査になる。**同期を守るのは、同期すると書いてある表に対してだけ意味がある。**
///
/// **名前に README を残しているのは識別子だからである。** 表は README の分割で
/// `docs/commands/` へ移ったが、`docs/phases/` の記録がこの綴りで名指ししている
/// ので、節番号と同じ扱いで固定する。読む先は `published_docs` が歩く
#[test]
fn the_readme_warning_table_lists_every_warning_in_the_contract() {
    // 表の行は `| `CODE` | 意味 |`。code を名乗る行だけを拾う
    let docs = published_docs();
    let listed: Vec<&str> = docs
        .iter()
        .flat_map(|(_, text)| text.lines())
        .filter_map(|line| line.strip_prefix("| `"))
        .filter_map(|rest| rest.split('`').next())
        .filter(|word| {
            !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        })
        .collect();

    let missing: Vec<String> = codes_of(&schema_json(), "warnings")
        .into_iter()
        .filter(|code| !listed.contains(&code.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "配る文書の警告の表に載っていない code がある（{} 件）: {}",
        missing.len(),
        missing.join(" / ")
    );
}

/// 配る文書どうしのリンクは、実在するファイルを指している。
///
/// README を `docs/commands/` へ分割したことで、**文書のあいだのリンクが 190 本
/// 近くになった。** 1 ファイルに閉じていたときは参照先が消えようがなかったが、分かれた
/// 以上はファイル名の付け替えや次の分割で黙って切れる。読み手は 404 を見るまで
/// 気づけないし、エージェントなら存在しないパスを読もうとして止まる。
///
/// **見るのはパスだけで、`#` のアンカーは見ない。** アンカーの綴りは GitHub の
/// スラグ生成に依存し、それを手で書き写すとこの検査自身が実装と離れる側になる
/// （実際、分割前の README はアンカー参照 46 本のうち 19 本が GitHub 上で解決して
/// いなかった。`（--flag）` のような見出しの綴りを人が推測していたためである）。
/// パスが合っていればファイルは開ける。そこから先は人の目のほうが確かである
#[test]
fn every_link_between_the_docs_points_at_a_real_file() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut broken = Vec::new();
    let mut checked = 0usize;
    for (doc, text) in published_docs() {
        // 囲みの中の例はリンクではない
        let prose: String = text.split("```").step_by(2).collect::<Vec<_>>().join("\n");
        let dir = Path::new(&doc).parent().unwrap().to_path_buf();
        for target in markdown_link_targets(&prose) {
            if target.starts_with("http://")
                || target.starts_with("https://")
                || target.starts_with("mailto:")
                || target.starts_with('#')
            {
                continue;
            }
            let path = target.split('#').next().unwrap();
            if path.is_empty() {
                continue;
            }
            checked += 1;
            if !root.join(&dir).join(path).exists() {
                broken.push(format!("{doc} -> {target}"));
            }
        }
    }
    assert!(checked > 100, "リンクを拾えていない（{checked} 本）");
    assert!(
        broken.is_empty(),
        "指す先が無いリンクがある（{} 件）:\n  {}",
        broken.len(),
        broken.join("\n  ")
    );
}

/// Markdown のリンクから行き先だけを拾う。表示文字に `[...]` が入る場合も通す
fn markdown_link_targets(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != ']' || i + 1 >= chars.len() || chars[i + 1] != '(' {
            i += 1;
            continue;
        }
        let start = i + 2;
        let Some(len) = chars[start..].iter().position(|&c| c == ')') else {
            break;
        };
        let target: String = chars[start..start + len].iter().collect();
        // 丸括弧の中に空白があるものはリンクではない（本文の括弧書き）
        if !target.is_empty() && !target.contains(char::is_whitespace) {
            out.push(target);
        }
        i = start + len + 1;
    }
    out
}

/// README の exit code の表は、`ErrorKind::meaning()` の文言をそのまま並べる。
///
/// `meaning()` の doc は「README の表と同じ文言をここから配る」と名乗っている。
/// **名乗っただけでは守られない**——0〜4 行目は 1 文字違わず一致していたのに、
/// **その契約を足した当のコミットで 5 行目が破られていた。** 片方だけを直すと
/// ここが落ちる。exit code は「0 以外は失敗」と読んでいる呼び出し側にとって
/// 意味の分かれ目なので、説明が 2 通りあってはならない。
#[test]
fn the_readme_exit_code_table_quotes_the_published_meanings() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
    for kind in kiri::error::ErrorKind::ALL {
        let prefix = format!("| {} | ", kind.exit_code());
        let row = readme
            .lines()
            .find(|line| line.starts_with(&prefix))
            .unwrap_or_else(|| panic!("README に exit {} の行が無い", kind.exit_code()));
        assert!(
            row.contains(kind.meaning()),
            "exit {} の行が meaning() と食い違う\n  README : {row}\n  meaning: {}",
            kind.exit_code(),
            kind.meaning()
        );
    }
}

/// 梯子の段は、実装と配る文面で同じ綴りである。
///
/// 同じ 7 つの数が `--max-bytes` の長いヘルプと `outputs[].quality_used` の
/// notes に出る。**手書きが 2 つあれば、段を動かしたとき片方だけが古くなる。**
/// どちらも `QUALITY_LADDER` と突き合わせる
#[test]
fn the_published_prose_spells_the_real_ladder() {
    let spelled = ladder()
        .iter()
        .map(|q| q.to_string())
        .collect::<Vec<_>>()
        .join(" / ");
    let v = schema_json();

    let detail = v["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "convert")
        .unwrap()["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == "--max-bytes")
        .unwrap_or_else(|| panic!("--max-bytes が無い: {v}"))["detail"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        detail.contains(&spelled),
        "--max-bytes のヘルプが梯子 '{spelled}' を綴っていない: {detail}"
    );

    let notes = fields_of(&v)
        .into_iter()
        .find(|f| f["path"] == "outputs[].quality_used")
        .unwrap()["notes"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        notes.contains(&spelled),
        "quality_used の notes が梯子 '{spelled}' を綴っていない: {notes}"
    );
}

/// `fields[].unit` の綴りは決まった語彙の中にある。
///
/// schema は `unit` をそのまま配るので、これも契約である。**一覧を持たずに
/// 増やすと、受け手は `unit` で分岐できなくなる**（`ratio` と `quality` の
/// ように、値域が違うのに同じ綴りへ寄せてしまう誤りも起きる）。
/// 語彙は `FieldEntry::unit` の doc コメントと同じもの
#[test]
fn every_published_unit_is_in_the_known_vocabulary() {
    const KNOWN: &[&str] = &[
        "ratio",
        "delta_e",
        "gradient",
        "px",
        "px_at_1000",
        "deg",
        // 数値か "auto" の union（`settings.rotate`）。`deg` と分けるのは、
        // 受け手が `as_f64()` で読んでよいかがここで変わるため
        "deg_or_auto",
        "ms",
        "count",
        "quality",
        // 線形 RGB へ掛ける倍率（`color.gain`）。`ratio` と分けるのは値域が
        // 違うためで、1 を超えるのが正常なものを 0-1 の割合と同じ綴りにすると、
        // 受け手は 1.02 を 102% として読む
        "gain",
        // 2 の対数で数えた露出の段（`color.exposure_stops`）。`gain` と分けるのは
        // 0 の意味が逆（`gain` の 1 が `stops` の 0）で、負値が正常だからである
        "stops",
        // 1 を超えるのが普通の比（`quality.jpeg_blocking` / `quality.output_scale`）
        "factor",
        // sRGB の符号値の上の輝度の差（`quality.jpeg_blocking_step`）
        "luma",
        // 低域に対するデシベル（`quality.high_band_db`）
        "db",
        "bool",
        "enum",
        "path",
        // 決まった選択肢を持たない文字列（`compliance.fail_on`）。`enum` と
        // 分けるのは、受け手が値を照合してよいかがここで変わるため
        "text",
        "list",
        "normalized_bbox",
    ];
    for f in fields_of(&schema_json()) {
        let unit = f["unit"]
            .as_str()
            .unwrap_or_else(|| panic!("{f} が unit を持たない"));
        assert!(
            KNOWN.contains(&unit),
            "{} の unit '{unit}' が語彙に無い（FieldEntry::unit の doc も直すこと）",
            f["path"]
        );
    }
}

/// 値を取らない項目に選択肢は無い。
///
/// clap は bool のフラグにも `true` / `false` を possible_values として持つが、
/// **`--flatten true` と書けるわけではない。** そのまま配ると、受け付けない
/// 書き方を契約が勧めることになる。
#[test]
fn a_flag_does_not_claim_to_accept_values() {
    let v = schema_json();
    for command in v["commands"].as_array().unwrap() {
        let empty = vec![];
        let args = command["options"]
            .as_array()
            .unwrap()
            .iter()
            .chain(command["arguments"].as_array().unwrap_or(&empty));
        for arg in args {
            if arg["takes_value"] == Value::Bool(false) {
                assert!(
                    arg.get("accepts").is_none(),
                    "{} の {} が選択肢を名乗っている: {}",
                    command["name"],
                    arg["name"],
                    arg["accepts"]
                );
            }
        }
    }
    for arg in v["global_options"].as_array().unwrap() {
        if arg["takes_value"] == Value::Bool(false) {
            assert!(
                arg.get("accepts").is_none(),
                "{} が選択肢を名乗っている",
                arg["name"]
            );
        }
    }
}

/// `null` を返しうる項目は、`null` が何を意味するかを言う。
///
/// **0 と `null` を混同させないことが要点である。** 0 と報告すると
/// 「縁が残っていない」という良い結果に見えてしまう。
#[test]
fn a_nullable_field_says_what_null_means() {
    for f in fields_of(&schema_json()) {
        if f["nullable"] == Value::Bool(true) {
            let explained = f["null_means"].as_str().unwrap_or("");
            assert!(
                !explained.is_empty(),
                "{} が null の意味を言わない",
                f["path"]
            );
        } else {
            assert!(
                f.get("null_means").is_none(),
                "{} は null を返さないのに説明がある",
                f["path"]
            );
        }
    }
}

/// 配った path は実際の結果に存在する。
///
/// `appears_in` が嘘をつくと、エージェントは `info` で取れない値を待つ。
#[test]
fn every_published_field_exists_in_the_result() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_jpeg(dir.path(), "product.jpg", &img);

    let run = |args: &[&str]| -> Value {
        let out = kiri().args(args).output().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)
    };

    let output = dir.path().join("out.png");
    let info = run(&["info", input.to_str().unwrap(), "--json"]);
    let cutout = run(&[
        "cutout",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
    ]);
    // **`constraints` は指示を渡したときだけ現れる。** 指示なしの結果で探すと
    // 「配った path が存在しない」になるので、指示を渡した実行も用意する。
    // `notes` がそう述べていることは `a_nullable_field_says_what_null_means` と
    // 同じ流儀で文面の側が守る
    let constrained = run(&[
        "cutout",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
        "--fg-seed",
        "100,100",
    ]);
    // **`optimize` も探索が走ったときだけ現れる。** 指示と同じ理由で、
    // 走らせた実行を別に 1 つ用意する
    let optimized = run(&[
        "cutout",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
        "--optimize",
    ]);
    // **`rotate` も回したときだけ現れる。** `cutout --rotate` と `kiri rotate` の
    // 両方が同じブロックを返すので、`appears_in` が名指しする 2 つとも用意する
    let rotated = run(&[
        "cutout",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
        "--rotate",
        "90",
    ]);
    let turned = run(&[
        "rotate",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
        "--angle",
        "90",
    ]);
    // `outputs[]` は書き出すコマンドすべてに出る。convert / resize も名指しされる
    let converted = run(&[
        "convert",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
    ]);
    let resized = run(&[
        "resize",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--width",
        "200",
        "--dry-run",
        "--json",
    ]);
    // **`compliance` も `--fail-on` を渡したときだけ現れる。** 条件は必ず通る
    // ものを選ぶ——`run` は成功を要求するので、ここで不合格にすると exit 5 で
    // 落ちる（それ自体は別の検査が固定している）
    let gated = run(&[
        "cutout",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
        "--fail-on",
        "foreground_ratio>0.99",
    ]);
    // **`settings.profile` も `--profile` を渡したときだけ現れる。** 渡さない実行の
    // 結果 JSON は `--profile` を足す前と 1 バイトも変わらない、というのが
    // そのブロックの約束なので、`compliance.` / `optimize.` と同じく専用の実行が要る
    let profiled = run(&[
        "cutout",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
        "--profile",
        "amazon",
    ]);
    // **lint の結果 JSON は `LintReport` そのもの**なので、path に接頭辞が無い
    // （`passed` / `code` / `checks`）。`run` は成功を要求するので、**必ず通る
    // profile を選ぶ**——不合格は exit 5 で落ちる（それ自体は別の検査が固定する）。
    // shopify は寸法とバイト数しか規定しないので、合成した小さい JPEG は素通りする
    let linted = run(&[
        "lint",
        input.to_str().unwrap(),
        "--profile",
        "shopify",
        "--json",
    ]);
    // **`shadow` も合成したときだけ現れる。** 既定の実行で探すと「配った path が
    // 存在しない」になるので、影を足した実行も用意する（`constraints` と同じ扱い）
    let shadowed = run(&[
        "cutout",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
        "--shadow",
        "synth",
    ]);
    // **`edge_repair` も `--edge-repair auto` を渡したときだけ現れる。**
    // 直す区間が無くてもブロックは出る（`repaired` が 0）ので、素材は同じでよい
    let repaired = run(&[
        "cutout",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
        "--edge-repair",
        "auto",
    ]);
    // **`reflect` も敷いたときだけ現れる。** `shadow` とまったく同じ扱いで、
    // 既定の実行で探すと「配った path が存在しない」になる
    let reflected = run(&[
        "cutout",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
        "--reflect",
        "on",
    ]);
    // **`color` も --white-balance / --exposure に auto を渡したときだけ現れる。**
    // 渡さない実行の結果 JSON は Phase 24 を足す前と 1 バイトも変わらない、
    // というのがそのブロックの約束なので、`compliance` / `optimize` と同じく
    // 専用の実行が要る。**両方 auto を渡す**——片方だけでは、もう片方の
    // path（`color.exposure_stops` など）が「出るが 0 のまま」なのか
    // 「出ない」のかを確かめられない
    let normalised = run(&[
        "cutout",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--dry-run",
        "--json",
        "--white-balance",
        "auto",
        "--exposure",
        "auto",
    ]);
    // **`segment` もモデルが走ったときだけ現れる。** モデルは 176MB あって
    // リポジトリにも CI にも置かないので、無ければその path だけを飛ばす。
    // 「配ったが確かめられなかった」と「配ったのに無い」は別で、後者だけを
    // 落とす
    // **`set` は spec に書いた batch の実行にしか現れない。** `compliance` /
    // `optimize` と同じ扱いで、専用の実行を 1 つ用意する。`--dry-run` で
    // 回すのは、pass 1（代表寸法の測り）が 1 バイトも書かずに走る規約を
    // ここでも使うためである
    let batched = {
        let spec = write_spec(
            dir.path(),
            r#"{"set":{"align":"height"},
                 "defaults":{"canvas":"500x500","format":"png"},
                 "items":[{"input":"product.jpg","output":"out/a.png"}]}"#,
        );
        let out = run_batch(&spec, &["--dry-run"]);
        assert!(
            out.status.success(),
            "batch: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)
    };
    // **`set.match_color` と項目ごとの `match_color` も、書いた batch にしか
    // 現れない。** `results[]` の先頭（`pick` が見る項目）は色の基準になる
    let coloured = {
        let spec = dir.path().join("colour.json");
        std::fs::write(
            &spec,
            r#"{"set":{"match_color":"measure"},
                 "defaults":{"format":"png"},
                 "items":[{"input":"product.jpg","output":"out/a.png"},
                          {"input":"product.jpg","output":"out/b.png"}]}"#,
        )
        .unwrap();
        let out = run_batch(&spec, &["--dry-run"]);
        assert!(
            out.status.success(),
            "batch: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        json_stdout(&out)
    };
    // **compose は spec を受けるので、専用の実行が要る。**
    //
    // **文字のレイヤを入れない。** 字体はシステムに依るので、ここへ混ぜると
    // CI と手元で別の結果になる検査になる（文字を伴う測りは、字体を
    // リポジトリの 1 本へ固定した専用の表明が確かめる）。文字にしか出ない
    // path はどれも nullable なので、**画像 1 枚でもキーは全部出る**——
    // この検査が見たいのは「配った path が結果に在るか」である
    let composed = {
        let spec = write_spec(
            dir.path(),
            r##"{"canvas":{"width":200,"height":200,"background":"#ffffff"},
                 "safe_area":[10,10,180,180],
                 "layers":[{"id":"subject","type":"image","role":"subject",
                            "source":"product.jpg","rect":[20,20,160,160]}]}"##,
        );
        run(&[
            "compose",
            spec.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--dry-run",
            "--json",
        ])
    };
    // `free_regions` は `--free-regions` を渡した実行にしか出ない。`regions[]` が
    // 空だと中身の path を辿れないので、商品を小さく置いて空きを残す
    let freed = {
        let spec = write_spec(
            dir.path(),
            r##"{"canvas":{"width":200,"height":200,"background":"#ffffff"},
                 "layers":[{"id":"subject","type":"image","role":"subject",
                            "source":"product.jpg","rect":[140,140,40,40]}]}"##,
        );
        run(&[
            "compose",
            spec.to_str().unwrap(),
            "-o",
            output.to_str().unwrap(),
            "--dry-run",
            "--free-regions",
            "--json",
        ])
    };
    // **縮小表示の測り（`layers[].display[]`）は文字の層にしか出ない。** 上の
    // 実行は字体を避けているので、`--profile` を付けた文字の実行を別に持つ。
    // 字体が無い機械ではその path だけを飛ばす（`segment.*` と同じ扱い）
    let displayed = common::any_font(&['A']).map(|family| {
        let spec = write_spec(
            dir.path(),
            &format!(
                r##"{{"canvas":{{"background":"#ffffff"}},
                     "font":{{"family":"{family}"}},
                     "layers":[{{"id":"t","type":"text","role":"heading",
                                "lines":["A"],"rect":[80,200,600,200],
                                "size":110,"color":"#000000",
                                "stroke":{{"color":"#ffffff","width":8}}}}]}}"##
            ),
        );
        // `display[].against` は縁取りのある層にだけ、`previews[]` は `--preview`
        // を、`layers[].size_range` は `--size-range` を渡したときにだけ出る。
        // `--preview` は `--dry-run` と併用できないので書く（出力は他の実行と
        // 別の名前にする）
        let previewed = dir.path().join("displayed.png");
        run(&[
            "compose",
            spec.to_str().unwrap(),
            "-o",
            previewed.to_str().unwrap(),
            "--json",
            "--profile",
            "note",
            "--preview",
            "--size-range",
        ])
    });
    // **`crop` と `compare` は専用の実行が要る。** crop は `--checker` で、
    // compare は正解アルファ（ここでは入力そのものを PNG にしたもの）と
    // `-o` を渡して、`output` も null でない形で出す
    let cropped = run(&[
        "crop",
        input.to_str().unwrap(),
        "-o",
        output.to_str().unwrap(),
        "--rect",
        "10,10,99,99",
        "--checker",
        "--dry-run",
        "--json",
    ]);
    let compared = {
        let truth = write_png(dir.path(), "truth.png", &img);
        let (w, h) = (img.width() - 1, img.height() - 1);
        let rect = format!("0,0,{w},{h}");
        run(&[
            "compare",
            input.to_str().unwrap(),
            "--truth",
            truth.to_str().unwrap(),
            "--source-rect",
            &rect,
            "--content-rect",
            &rect,
            "--region",
            "0,0,31,31",
            "-o",
            dir.path().join("diff.png").to_str().unwrap(),
            "--json",
        ])
    };
    let segmented = segment_ready().then(|| {
        (
            run(&[
                "info",
                input.to_str().unwrap(),
                "--segment",
                "isnet",
                "--json",
            ]),
            run(&[
                "cutout",
                input.to_str().unwrap(),
                "-o",
                output.to_str().unwrap(),
                "--dry-run",
                "--json",
                "--segment",
                "isnet",
            ]),
        )
    });

    for f in fields_of(&schema_json()) {
        let path = f["path"].as_str().unwrap();
        let commands: Vec<&str> = f["appears_in"]
            .as_array()
            .unwrap_or_else(|| panic!("{path} が appears_in を持たない"))
            .iter()
            .map(|c| c.as_str().unwrap())
            .collect();
        assert!(!commands.is_empty(), "{path} の appears_in が空");
        if path.starts_with("segment.") && segmented.is_none() {
            continue;
        }
        // `layers[].font` も文字の層にしか値を持たない（画像の層では null）。
        // `previews[]` は同じ実行が `--preview` で書く
        let wants_text = path.starts_with("layers[].display")
            || path.starts_with("layers[].font")
            || path.starts_with("layers[].size_range")
            || path.starts_with("previews");
        if wants_text && displayed.is_none() {
            continue;
        }

        for command in commands {
            let report = match command {
                _ if path.starts_with("segment.") => {
                    let (info, cutout) = segmented.as_ref().unwrap();
                    if command == "info" { info } else { cutout }
                }
                "info" => &info,
                "cutout" if path.starts_with("constraints.") => &constrained,
                "cutout" if path.starts_with("optimize.") => &optimized,
                "cutout" if path.starts_with("shadow.") => &shadowed,
                "cutout" if path.starts_with("edge_repair.") => &repaired,
                "cutout" if path.starts_with("reflect.") => &reflected,
                "cutout" if path.starts_with("color.") => &normalised,
                "cutout" if path.starts_with("compliance.") => &gated,
                "cutout" if path.starts_with("settings.") => &profiled,
                // キャンバスへ置いた実行にしか出ない（`canvas` ブロックと同じ規約）
                "cutout" if path == "quality.output_scale" => &profiled,
                "cutout" if path.starts_with("rotate.") => &rotated,
                "lint" => &linted,
                "compose" if wants_text => displayed.as_ref().unwrap(),
                "compose" if path.starts_with("free_regions") => &freed,
                "compose" => &composed,
                "batch" if path.contains("match_color") => &coloured,
                "batch" => &batched,
                "rotate" => &turned,
                "convert" => &converted,
                "resize" => &resized,
                "crop" => &cropped,
                "compare" => &compared,
                "cutout" => &cutout,
                other => panic!("{path} が未知のコマンド {other} を名指ししている"),
            };
            assert!(
                pick(report, path).is_some(),
                "{command} の結果に {path} が無い"
            );
            if f["nullable"] == Value::Bool(false) {
                assert!(
                    !pick(report, path).unwrap().is_null(),
                    "{command} の {path} が null を返した（nullable: false）"
                );
            }
        }
    }
}

/// 配ったしきい値は、実際に出る警告と一致する。
///
/// ここが見るのは **`operator` の向き**である。`FOREGROUND_TOO_SMALL` を `gt` と
/// 書けば、前景が十分にある画像で「小さすぎる警告が出ていない」として落ちる。
/// 定数を正しく参照していても向きは間違えられるので、実行でしか確かめられない。
///
/// **数値の誤りはここでは捕まらない。** しきい値の近傍の値を持つ素材が無いと、
/// どんな値を書いても整合してしまう（`uniformity` 0.90 に対して手元の素材は
/// 1.00 と 0.50 しかない）。そちらは
/// `schema_publishes_the_thresholds_behind_the_warnings` が定数との照合で守る。
/// 2 つで「書き写しの誤り」と「向きの誤り」を分担している。
///
/// # `--segment` の実行も材料に入れる
///
/// `segment.*` は**走らせないと 1 つも現れない**ので、指示なしの実行だけを
/// 並べていると契約のその一角がまるごと素通りする。実際 `info` は
/// `segment.uncertain_ratio` を返しながら `SEGMENT_UNCERTAIN` を出し忘れて
/// いた——`cutout` だけが出していたので、コマンドを 1 つしか回さない検査では
/// 見えなかった。モデルが無ければその 2 本だけを飛ばす。
#[test]
fn the_published_thresholds_agree_with_the_warnings_that_fire() {
    let v = schema_json();
    let dir = fixture_dir();

    // 警告が出る素材と出ない素材の両方を通す。片側だけでは
    // 「出るべきときに出る」か「出ないべきときに出ない」の一方しか見られない
    let plain = write_jpeg(
        dir.path(),
        "plain.jpg",
        &product_image(&ProductSpec::default()),
    );
    let split = write_png(dir.path(), "split.png", &split_background_scene(200, 200));
    let empty = write_png(
        dir.path(),
        "empty.png",
        &product_image(&ProductSpec {
            product: [248, 248, 247],
            shadow: false,
            noise: false,
            ..Default::default()
        }),
    );

    let mut reports = Vec::new();
    for (name, input) in [("plain", &plain), ("split", &split), ("empty", &empty)] {
        for command in ["info", "cutout"] {
            let output = dir.path().join(format!("{name}-{command}.png"));
            let args: Vec<String> = if command == "info" {
                vec!["info".into(), input.display().to_string(), "--json".into()]
            } else {
                vec![
                    "cutout".into(),
                    input.display().to_string(),
                    "-o".into(),
                    output.display().to_string(),
                    "--dry-run".into(),
                    "--json".into(),
                ]
            };
            let out = kiri().args(&args).output().unwrap();
            // 前景が 1 画素も残らない素材は cutout が失敗しうる。その結果は使わない
            if out.status.success() {
                reports.push((format!("{name}/{command}"), json_stdout(&out)));
            }
        }
    }
    // **モデルが迷う材料を 1 枚だけ通す。** 単色背景の合成商品ではモデルが
    // 素直に言い切ってしまい、不明の帯は 5% 程度にしかならない（しきい値は
    // 0.3）。暗いキーの格子なら実写キーボードと同じ形で迷う
    if segment_ready() {
        let keys = write_png(dir.path(), "keys.png", &dense_key_grid(256, 256));
        let output = dir.path().join("keys-cutout.png");
        for args in [
            vec![
                "info".to_string(),
                keys.display().to_string(),
                "--segment".into(),
                "isnet".into(),
                "--json".into(),
            ],
            vec![
                "cutout".to_string(),
                keys.display().to_string(),
                "-o".into(),
                output.display().to_string(),
                "--dry-run".into(),
                "--json".into(),
                "--segment".into(),
                "isnet".into(),
            ],
        ] {
            let out = kiri().args(&args).output().unwrap();
            if out.status.success() {
                reports.push((format!("keys/{}", args[0]), json_stdout(&out)));
            }
        }
    } else {
        eprintln!(
            "モデルが無いので飛ばす: {}",
            kiri::segment::model::ISNET
                .expected_path()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "(置き場所を決められません)".to_string())
        );
    }
    assert!(reports.len() >= 4, "比べられる結果が足りない");

    for f in fields_of(&v) {
        let path = f["path"].as_str().unwrap();
        for w in f["warns"].as_array().unwrap_or(&vec![]) {
            let code = w["code"].as_str().unwrap();
            let threshold = w["threshold"].as_f64().unwrap();
            let operator = w["operator"].as_str().unwrap();

            for (label, report) in &reports {
                let Some(value) = pick(report, path).and_then(Value::as_f64) else {
                    continue;
                };
                let crossed = match operator {
                    "lt" => value < threshold,
                    "lte" => value <= threshold,
                    "gt" => value > threshold,
                    "gte" => value >= threshold,
                    other => panic!("未知の operator: {other}"),
                };
                if crossed {
                    assert!(
                        has_warning(report, code),
                        "{label}: {path}={value} は {operator} {threshold} を満たすのに \
                         {code} が出ていない。配ったしきい値が実際の発火点と違う"
                    );
                }
            }
        }
    }
}

/// **`subject` の較正表。`--ignored` を付けたときだけ走る。**
///
/// `docs/commands/02-info.md` と `subject.rs` の表はここから取り直す。表の数値が
/// どの画像から出たのかを、コミットの外に置かないためである。
///
/// 1 色と場の 2 列を並べる。**主体は 1 色の背景に対して測る**ので 2 列は
/// 一致するはずで、一致しなくなったら背景のモデルが主体検出へ漏れている。
///
/// ```text
/// cargo test --release --test cli -- --ignored --nocapture print_the_subject_calibration
/// ```
#[test]
#[ignore = "計測用。較正表を出すだけ"]
fn print_the_subject_calibration() {
    println!(
        "\n{:<34} {:>7} {:>8} {:>9}  {:<5} {:>7} {:>8} {:>9}  {:<5}  正解",
        "シーン", "area", "capture", "leftover", "1色", "area", "capture", "leftover", "場"
    );
    for (name, image, want_high) in common::subject_scenes() {
        let dir = fixture_dir();
        let input = write_png(dir.path(), "s.png", &image);
        let mut row = format!("{name:<34}");
        for model in ["flat", "auto"] {
            let v = json_stdout(
                &kiri()
                    .args([
                        "info",
                        input.to_str().unwrap(),
                        "--background-model",
                        model,
                        "--json",
                    ])
                    .output()
                    .unwrap(),
            );
            let s = &v["subject"];
            row.push_str(&format!(
                " {:>7.3} {:>8.3} {:>9.3}  {:<5}",
                s["area_ratio"].as_f64().unwrap_or(f64::NAN),
                s["capture_ratio"].as_f64().unwrap_or(f64::NAN),
                s["leftover_ratio"].as_f64().unwrap_or(f64::NAN),
                s["confidence"].as_str().unwrap_or("null")
            ));
        }
        println!("{row}  {}", if want_high { "high" } else { "low" });
    }
}

/// **較正表の判定が 1 件も裏返らないこと。**
///
/// `high` は「この矩形に従って切り抜いてよい」という助言そのものである。
/// 裏返れば、誤った矩形へ誘導するか、助言を出し損ねる。
///
/// **背景のモデルを変えても判定は動かない。** 主体は 1 色の背景に対して
/// 測るからで（`cutout::analyse_background` の表を参照）、場に対して測る案は
/// この 11 行と実写 2 枚で 2 件を裏返したので採らなかった。2 列を並べて
/// 問うのは、その約束が黙って破れないようにするためである。
#[test]
fn the_subject_verdicts_do_not_flip_between_the_two_background_models() {
    for (name, image, want_high) in common::subject_scenes() {
        let dir = fixture_dir();
        let input = write_png(dir.path(), "s.png", &image);
        for model in ["flat", "auto"] {
            let v = json_stdout(
                &kiri()
                    .args([
                        "info",
                        input.to_str().unwrap(),
                        "--background-model",
                        model,
                        "--json",
                    ])
                    .output()
                    .unwrap(),
            );
            let s = &v["subject"];
            let got = s["confidence"].as_str().unwrap_or("null");
            assert_eq!(
                got,
                if want_high { "high" } else { "low" },
                "{name} / {model}: 判定が裏返った: {s}"
            );
        }
    }
}

/// **`MULTIPLE_SUBJECTS` は較正表の「商品が 2 つ」にだけ出る。**
///
/// 小道具・影の帯・汚染された外周・散った雑音のどれにも出してはならない——
/// 出せば、商品が 1 つの写真で「どれを残すか選べ」と迫ることになる。
/// 候補の先頭が主体そのものであることも全行で問う。
#[test]
fn multiple_subjects_is_reported_only_for_the_two_product_scene() {
    for (name, image, _) in common::subject_scenes() {
        let dir = fixture_dir();
        let input = write_png(dir.path(), "s.png", &image);
        let v = json_stdout(
            &kiri()
                .args(["info", input.to_str().unwrap(), "--json"])
                .output()
                .unwrap(),
        );
        let s = &v["subject"];
        let candidates = s["candidates"]
            .as_array()
            .unwrap_or_else(|| panic!("{name}: candidates が配列でない: {s}"));
        if let Some(first) = candidates.first() {
            assert_eq!(first["bbox"], s["bbox"], "{name}: 先頭が主体でない: {s}");
        }
        let multiple = has_warning(&v, "MULTIPLE_SUBJECTS");
        let want = name == "商品が 2 つ";
        assert_eq!(
            multiple, want,
            "{name}: MULTIPLE_SUBJECTS が {multiple}: {v}"
        );
        if want {
            let w = v["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|w| w["code"] == "MULTIPLE_SUBJECTS")
                .unwrap();
            assert_eq!(w["data"]["count"], 2, "{w}");
            assert_eq!(candidates.len(), 2, "{s}");
            // hint は最も大きい候補の --bbox をそのまま書く
            let hint = w["hint"].as_str().unwrap();
            assert!(
                hint.contains("--bbox ") && hint.contains("--normalized"),
                "{hint}"
            );
            // 行の継ぎ目で空白が溜まっていないこと（貼り付けて読む文面である）
            assert!(!hint.contains("  "), "{hint}");
        }
    }
}

/// 選んだ候補の矩形をそのまま `cutout --bbox` に渡すと、その 1 つだけが残る。
#[test]
fn a_chosen_candidate_cuts_out_only_that_product() {
    let (_, image, _) = common::subject_scenes()
        .into_iter()
        .find(|(name, _, _)| *name == "商品が 2 つ")
        .unwrap();
    let dir = fixture_dir();
    let input = write_png(dir.path(), "two.png", &image);
    let v = json_stdout(
        &kiri()
            .args(["info", input.to_str().unwrap(), "--json"])
            .output()
            .unwrap(),
    );
    let candidates = v["subject"]["candidates"].as_array().unwrap();
    let all = json_stdout(
        &kiri()
            .args([
                "cutout",
                input.to_str().unwrap(),
                "-o",
                dir.path().join("all.png").to_str().unwrap(),
                "--dry-run",
                "--json",
            ])
            .output()
            .unwrap(),
    );
    let all_fg = all["mask"]["foreground_ratio"].as_f64().unwrap();
    for c in candidates {
        let bbox = c["normalized_bbox"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_f64().unwrap().to_string())
            .collect::<Vec<_>>()
            .join(",");
        let one = json_stdout(
            &kiri()
                .args([
                    "cutout",
                    input.to_str().unwrap(),
                    "-o",
                    dir.path().join("one.png").to_str().unwrap(),
                    "--bbox",
                    &bbox,
                    "--normalized",
                    "--dry-run",
                    "--json",
                ])
                .output()
                .unwrap(),
        );
        let fg = one["mask"]["foreground_ratio"].as_f64().unwrap();
        // 2 つのうち 1 つだけが残る（半分前後）
        assert!(
            (fg / all_fg - 0.5).abs() < 0.08,
            "{bbox}: 1 つだけ残っていない: {fg} / {all_fg}"
        );
    }
}
