//! schema

use super::*;

pub(crate) fn codes_of(v: &Value, section: &str) -> Vec<String> {
    v[section]
        .as_array()
        .unwrap_or_else(|| panic!("{section} が配列ではない: {v}"))
        .iter()
        .map(|e| e["code"].as_str().unwrap().to_string())
        .collect()
}

/// `kiri schema --json` は契約そのものを返す。
///
/// 使い方の文書は README と `docs/commands/` に 4,000 行近くある。
/// **エージェントに読ませられる長さではない**ので、
/// 契約（code / exit code / オプション）だけを機械可読で配る。
#[test]
fn schema_returns_the_whole_contract() {
    let v = schema_json();

    assert!(v["schema_version"].as_u64().unwrap() >= 1, "{v}");
    assert_eq!(v["kiri_version"], env!("CARGO_PKG_VERSION"));

    // 出口が揃っている。**5 は「成果物はあるが人が見るべき」**で、
    // 「0 以外は失敗」と読んでいる呼び出し側にとって新しい意味である
    let exits: Vec<u64> = v["exit_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["code"].as_u64().unwrap())
        .collect();
    assert_eq!(exits, vec![0, 1, 2, 3, 4, 5], "{v}");

    // 説明のない code を配らない。code だけ渡されても次の一手は決まらない
    for section in ["warnings", "errors"] {
        let entries = v[section].as_array().unwrap();
        assert!(!entries.is_empty(), "{section} が空: {v}");
        for e in entries {
            let code = e["code"].as_str().unwrap();
            assert!(
                !e["summary"].as_str().unwrap().is_empty(),
                "{section} の {code} に説明が無い"
            );
        }
    }

    // 同じ code が 2 度出ない
    for section in ["warnings", "errors"] {
        let mut codes = codes_of(&v, section);
        let total = codes.len();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), total, "{section} に重複した code がある");
    }
}

/// 警告は「出たら何を試すか」を `remedy` で伴う。
///
/// 実行時の `hint` は付かない警告が多く（`CONTOUR_ROUGH` など）、付いても
/// その実行の 1 手しか言わない。**事前に引ける手順が無いと、エージェントは
/// 警告を読んでも次の一手を docs に探しに行く。** 直すものが無い警告だけが
/// remedy を持たず、その顔ぶれをここで固定する——足した警告に remedy を
/// 書かずに済ませると、ここが落ちる。
#[test]
fn every_warning_says_what_to_try_unless_there_is_nothing_to_fix() {
    let v = schema_json();
    let mut without: Vec<&str> = Vec::new();
    for w in v["warnings"].as_array().unwrap() {
        let code = w["code"].as_str().unwrap();
        match w.get("remedy") {
            Some(remedy) => assert!(
                !remedy.as_str().unwrap().trim().is_empty(),
                "{code} の remedy が空"
            ),
            None => without.push(code),
        }
    }
    without.sort();
    assert_eq!(
        without,
        vec![
            "BACKGROUND_FIELD_SKIPPED",
            "BACKGROUND_FIELD_USED",
            "COLOR_CONVERSION_SKIPPED",
            "EDGE_THRESHOLD_RAISED",
            "QUALITY_REDUCED",
        ]
    );
}

/// remedy が勧めるオプションは、実際にどこかのコマンドが受ける綴りである。
///
/// オプションを改名した日に remedy だけが古い綴りを勧め続けると、従った
/// エージェントは code 無しの exit 2 を踏み、**助言のどこが間違っているかを
/// 知る手段が無い**。
#[test]
fn remedies_name_only_options_that_exist() {
    let v = schema_json();
    let globals: Vec<String> = v["global_options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["name"].as_str().unwrap().to_string())
        .collect();
    let options_of = |only: Option<&str>| -> Vec<String> {
        let mut out = globals.clone();
        for c in v["commands"].as_array().unwrap() {
            if only.is_some_and(|name| c["name"] != name) {
                continue;
            }
            for o in c["options"].as_array().unwrap() {
                out.push(o["name"].as_str().unwrap().to_string());
            }
        }
        out
    };
    // **compose だけが出す警告は compose の綴りで照合する。** 全コマンドの和で
    // 見ると、compose に無い `--format` を勧める誤りを通してしまう
    const COMPOSE_ONLY: &[&str] = &[
        "TEXT_OVERFLOW",
        "TEXT_CONTRAST_LOW",
        "LAYERS_OVERLAP",
        "TEXT_OBSCURED",
        "TEXT_NOT_RENDERED",
        "FONT_GLYPHS_MISSING",
        "FONT_WEIGHT_UNAVAILABLE",
        "OUTSIDE_SAFE_AREA",
    ];
    let any_command = options_of(None);
    let compose = options_of(Some("compose"));

    let mut checked = 0;
    for w in v["warnings"].as_array().unwrap() {
        let Some(remedy) = w["remedy"].as_str() else {
            continue;
        };
        let known = if COMPOSE_ONLY.contains(&w["code"].as_str().unwrap()) {
            &compose
        } else {
            &any_command
        };
        let mut rest = remedy;
        while let Some(at) = rest.find("--") {
            let name: String = rest[at..]
                .chars()
                .take_while(|c| *c == '-' || c.is_ascii_alphanumeric())
                .collect();
            assert!(
                known.contains(&name),
                "{} の remedy が存在しないオプション {name} を勧めている",
                w["code"]
            );
            checked += 1;
            rest = &rest[at + name.len()..];
        }
    }
    assert!(checked > 20, "検査したオプションが {checked} 個しかない");
}

/// エラーの code は exit code を伴う。
///
/// `errors[]` を引けば「この失敗で何番が返るか」が分かる。実際に起こして
/// 突き合わせ、表と実装が離れていないことを固定する。
#[test]
fn an_error_that_actually_fires_matches_the_schema() {
    let v = schema_json();
    let dir = fixture_dir();

    let out = kiri()
        .args([
            "convert",
            dir.path().join("no-such-file.jpg").to_str().unwrap(),
            "-o",
            dir.path().join("out.png").to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    let observed = json_stdout(&out);
    let code = observed["error"]["code"].as_str().unwrap();

    let documented = v["errors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["code"] == code)
        .unwrap_or_else(|| panic!("{code} が schema に載っていない"));

    assert_eq!(
        documented["exit_code"].as_i64().unwrap(),
        i64::from(out.status.code().unwrap()),
        "{code} の exit code が schema と食い違う"
    );
}

/// 実際に出た警告の code は必ず schema に載っている。
#[test]
fn a_warning_that_actually_fires_is_documented_in_the_schema() {
    let documented = codes_of(&schema_json(), "warnings");
    let dir = fixture_dir();

    // 背景が単色でない素材は LOW_UNIFORMITY を出す
    let img = split_background_scene(200, 200);
    let input = write_png(dir.path(), "split.png", &img);
    let v = json_stdout(
        &kiri()
            .args(["info", input.to_str().unwrap(), "--json"])
            .output()
            .unwrap(),
    );

    let observed = warning_codes(&v);
    assert!(!observed.is_empty(), "警告が 1 つも出ていない: {v}");
    for code in observed {
        assert!(
            documented.contains(&code),
            "{code} が schema に載っていない（載っている: {documented:?}）"
        );
    }
}

/// オプションはパーサから組み立てる。README ではなく実装が真実である。
///
/// 手で書いた表は必ず離れる。**離れた表は、指定したのに効かないという
/// 最も追いにくい失敗をそのまま招く。**
#[test]
fn schema_options_come_from_the_parser() {
    let v = schema_json();
    let cutout = v["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "cutout")
        .expect("cutout が無い");

    let option = |name: &str| -> Value {
        cutout["options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == name)
            .unwrap_or_else(|| panic!("{name} が無い: {cutout}"))
            .clone()
    };

    assert_eq!(option("--tolerance")["default"], "12");
    assert_eq!(option("--dry-run")["takes_value"], false);
    // 「未指定」と「8 を明示」を区別する項目は既定値を名乗らない。
    // ここに 8 が出ると、指定しなくても 8 が効くという誤った前提を招く
    assert!(
        option("--edge-threshold")["default"].is_null(),
        "--edge-threshold が既定値を名乗っている"
    );

    // 位置引数も出す。エージェントは入力の渡し方から知る必要がある
    assert_eq!(cutout["arguments"][0]["name"], "input");
    assert_eq!(cutout["arguments"][0]["required"], true);
}

/// 影の合成の 5 つのノブが契約に載ること。
///
/// **`--shadow-tolerance`（消す側）と綴りが並ぶ。** 6 つが同じ一覧に出て、
/// それぞれの summary が「消す」「足す」のどちらなのかを言えていないと、
/// エージェントは逆のノブを回す。
#[test]
fn schema_publishes_the_five_knobs_of_the_synthetic_shadow() {
    let v = schema_json();
    let cutout = v["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "cutout")
        .expect("cutout が無い");
    let option = |name: &str| -> Value {
        cutout["options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == name)
            .unwrap_or_else(|| panic!("{name} が無い"))
            .clone()
    };

    let accepts: Vec<String> = option("--shadow")["accepts"]
        .as_array()
        .unwrap_or_else(|| panic!("--shadow が accepts を返さない"))
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert_eq!(accepts, vec!["off", "synth"]);
    assert_eq!(option("--shadow")["default"], "off");
    assert_eq!(option("--shadow-offset")["default"], "0,12");
    assert_eq!(option("--shadow-blur")["default"], "10");
    assert_eq!(option("--shadow-color")["default"], "#000000");
    assert_eq!(option("--shadow-opacity")["default"], "0.25");

    // 足す側と消す側が、1 行目だけで見分けられること
    let adds = option("--shadow")["summary"].as_str().unwrap().to_string();
    let removes = option("--shadow-tolerance")["summary"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(adds.contains("合成"), "足す側だと分からない: {adds}");
    assert!(removes.contains("消す"), "消す側だと分からない: {removes}");
}

/// 反射の 4 つのノブが契約に載ること。
///
/// **影の 5 つと同じ理由でここを固定する。** `--reflect` は `--shadow` と
/// 名前が並ぶが**向きではなく写すものが違う**（影はアルファを塗り、反射は
/// 画素を写す）ので、summary の 1 行目でそれが分からないとエージェントは
/// 「色を指定するノブ」を探して 1 往復する。
///
/// `accepts` が埋まるのは `clap::ValueEnum` で書いたときだけなので、
/// この 1 本は綴りの一覧が配られていることの検査でもある。
#[test]
fn schema_publishes_the_four_knobs_of_the_reflection() {
    let v = schema_json();
    let cutout = v["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "cutout")
        .expect("cutout が無い");
    let option = |name: &str| -> Value {
        cutout["options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == name)
            .unwrap_or_else(|| panic!("{name} が無い"))
            .clone()
    };

    let accepts: Vec<String> = option("--reflect")["accepts"]
        .as_array()
        .unwrap_or_else(|| panic!("--reflect が accepts を返さない（ValueEnum で書くこと）"))
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert_eq!(accepts, vec!["off", "on"]);
    assert_eq!(option("--reflect")["default"], "off");
    assert_eq!(option("--reflect-height")["default"], "150");
    assert_eq!(option("--reflect-opacity")["default"], "0.25");
    assert_eq!(option("--reflect-gap")["default"], "0");

    // 写す側だと 1 行目で分かること。影の「合成」とも取り違えないように、
    // 鏡像であることを名乗る
    let mirrors = option("--reflect")["summary"].as_str().unwrap().to_string();
    assert!(mirrors.contains("鏡像"), "写す側だと分からない: {mirrors}");

    // px@1000 のノブは単位を名乗る。実寸と取り違えると 5 倍外れる
    for knob in ["--reflect-height", "--reflect-gap"] {
        let summary = option(knob)["summary"].as_str().unwrap().to_string();
        assert!(
            summary.contains("長辺 1000px 換算"),
            "{knob} が px@1000 だと言っていない: {summary}"
        );
    }

    // 長いヘルプは合成順を言う。指定の前に知っていないと出来上がりを
    // 予想できない（`--shadow` の long help と同じ役）
    let detail = option("--reflect")["detail"].as_str().unwrap().to_string();
    assert!(
        detail.contains("下地 → 影 → 反射 → 商品"),
        "--reflect の long help が合成順を言っていない"
    );
}

/// 契約に載っている code はすべて、実際に返りうる。
///
/// **返らない code を配るのは、誤った助言と同じ害を持つ。** エージェントはそれ用の
/// 分岐を書き、その枝は永久に死んだままになる。実装の側から使われているかを
/// 走査して、カタログに書いたまま使われていない code を落とす。
///
/// 走査はテストモジュールの手前までに限る。**テストの中の 1 回を「使われている」と
/// 数えると、実運用では返らない code が通ってしまう。** 実際にこの検査で
/// `NOT_FOUND` が見つかった（error.rs のテストでしか使われていなかった）。
#[test]
fn every_documented_code_is_actually_reachable() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut body = String::new();
    collect_source(&src, &mut body);

    let v = schema_json();
    let mut dead = Vec::new();
    for (section, prefix) in [("errors", "ErrorCode::"), ("warnings", "WarningCode::")] {
        for code in codes_of(&v, section) {
            let variant = format!("{prefix}{}", pascal_case(&code));
            if !body.contains(&variant) {
                dead.push(code);
            }
        }
    }
    assert!(
        dead.is_empty(),
        "契約に載っているが実装から返らない code: {dead:?}"
    );
}

/// `tests` 配下から `pub const X: &str = ...` の宣言だけを拾う。
///
/// 文書が名指しできるのは、テスト側では「契約として公開された綴り」だけで
/// ある（`KIRI_BENCH_DIR`）。それ以外の大文字の語がテストのどこかに現れたか
/// どうかは、文書の正しさと何の関係も無い。
fn collect_public_string_constants(dir: &Path, out: &mut String) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_public_string_constants(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with("pub const ") && line.contains(": &str") {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
    }
}

/// `src` 配下の Rust ソースを、各ファイルのテストモジュールの手前まで連結する。
fn collect_source(dir: &Path, out: &mut String) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_source(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).unwrap();
            out.push_str(text.split("#[cfg(test)]").next().unwrap_or(""));
        }
    }
}

/// `docs` 配下の Markdown を再帰で集める。返すのはリポジトリ相対のパスと本文。
///
/// **ファイル名を直書きしない。** 直書きだと、長くなった文書を分割した日に
/// 新しいファイルだけが検査の外へ出る——分割はいつか必ず起きるのに、
/// 漏れたことは誰にも分からない。歩いて集めれば足した文書は黙って入る
fn collect_markdown(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort(); // 落ちたときのメッセージを再現可能にする
    for path in entries {
        if path.is_dir() {
            collect_markdown(&path, root, out);
        } else if path.extension().is_some_and(|e| e == "md") {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, std::fs::read_to_string(&path).unwrap()));
        }
    }
}

/// 読み手に配る文書すべて——README と `docs` 配下の Markdown——をまとめて返す。
///
/// **README を直書きで読む検査は、文書を動かすたびに人質になる。** 落ちては
/// くれる（表が消えれば「載っていない code がある」で赤くなる）ので黙って無力化は
/// しないが、落ちる理由が「契約が破れた」ではなく「場所が変わった」になる。
/// 実際、README を `docs/commands/` へ分割したときに 3 つが同時に赤くなった。
/// **どのファイルに書いてあるかは契約ではない**——契約は「配る文書のどこかに
/// その表がある」ことだけである。
///
/// `collect_markdown` が「ファイル名を直書きしない」ために入れたのと同じ理屈を、
/// README 自身にも広げる。次に分割が起きても、足された文書は黙って入る
pub(crate) fn published_docs() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut docs = vec![(
        "README.md".to_string(),
        std::fs::read_to_string(root.join("README.md")).unwrap(),
    )];
    collect_markdown(&root.join("docs"), root, &mut docs);
    assert!(
        docs.len() > 3,
        "docs を歩けていない（{} 件しか集まっていない）",
        docs.len()
    );
    docs
}

fn pascal_case(screaming_snake: &str) -> String {
    screaming_snake
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_string() + &chars.as_str().to_lowercase(),
                None => String::new(),
            }
        })
        .collect()
}

/// 引数の書式や値域で落ちても、`--json` なら code 付きの JSON が返る（Phase 48）。
///
/// それまでは clap の検証が kiri のエラー型を通らず、stdout が空のまま exit 2 で
/// 終わっていた。**exit code は 2 のまま**で、code は `errors[]` に載っている。
/// 値が読めなかった項目が専用の code を持っていれば（`--angle` → `INVALID_ANGLE`）
/// それを名乗る。spec 経由で同じ値を渡したときと同じ code である。
#[test]
fn a_parser_level_failure_returns_json_with_a_code() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_jpeg(dir.path(), "product.jpg", &img);
    let output = dir.path().join("o.png");
    let (input, output) = (input.to_str().unwrap(), output.to_str().unwrap());

    let v = schema_json();
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (
            vec!["rotate", input, "-o", output, "--angle", "nan"],
            "INVALID_ANGLE",
        ),
        (
            vec!["rotate", input, "-o", output, "--angle", "sideways"],
            "INVALID_ANGLE",
        ),
        (
            vec!["cutout", input, "-o", output, "--tolerence", "20"],
            "UNKNOWN_ARGUMENT",
        ),
        (
            vec!["cutout", input, "-o", output, "--tolerance", "much"],
            "INVALID_ARGUMENT_VALUE",
        ),
        (
            vec!["cutout", input, "-o", output, "--profile", "amzon"],
            "UNKNOWN_PROFILE",
        ),
        (vec!["cutout", input], "MISSING_ARGUMENT"),
        (vec!["cutot", input], "UNKNOWN_COMMAND"),
        (vec!["schema", "cutout", "--summary"], "ARGUMENT_CONFLICT"),
        // --json はどこに置いてもよい（global）
        (vec![], "MISSING_ARGUMENT"),
    ];
    for (args, code) in cases {
        let out = kiri().arg("--json").args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let body = json_stdout(&out);
        assert_eq!(body["error"]["code"], code, "{args:?}");
        assert!(body["schema_version"].is_u64(), "{args:?}");
        let hint = body["error"]["hint"]
            .as_str()
            .unwrap_or_else(|| panic!("{args:?} に hint が無い"));
        assert!(hint.contains("kiri schema"), "{args:?}: {hint}");

        let documented = v["errors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["code"] == code)
            .unwrap_or_else(|| panic!("{code} が schema に載っていない"));
        assert_eq!(documented["exit_code"], 2, "{code}");
    }

    // 綴り違いには近い綴りと使い方を添える
    let out = kiri()
        .args(["cutout", input, "-o", output, "--tolerence", "20", "--json"])
        .output()
        .unwrap();
    let hint = json_stdout(&out)["error"]["hint"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(hint.contains("'--tolerance'"), "{hint}");
    assert!(hint.contains("使い方: kiri cutout"), "{hint}");
}

/// `--json` を付けなければ、これまでどおり clap の文面が stderr に出る。
///
/// 人が読む場面で clap より良い文面を組む理由が無い。`--help` は `--json` を
/// 付けても文面のヘルプのままで、exit 0 である（機械向けは `kiri schema`）。
#[test]
fn without_json_a_parser_level_failure_stays_with_clap() {
    let out = kiri()
        .args(["rotate", "a.jpg", "-o", "b.png", "--angle", "sideways"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("sideways"));

    // `--` より後ろの --json は値（ファイル名）なので数えない
    let out = kiri()
        .args(["info", "--", "--json", "extra"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());

    let out = kiri()
        .args(["cutout", "--help", "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(serde_json::from_slice::<Value>(&out.stdout).is_err());
    assert!(String::from_utf8_lossy(&out.stdout).contains("--tolerance"));

    let meaning = schema_json()["exit_codes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["code"] == 2)
        .unwrap()["meaning"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        meaning.contains("--json"),
        "exit 2 の説明が --json を付けない実行に触れていない: {meaning}"
    );
}

/// 計画書（docs/implementation-plan.md）だけが先に名指ししてよい、未実装の code。
/// **実装したら必ずここから消す**——実装済みのまま残っていると下の検査が落ちる。
/// README / design.md には許さない（エージェントが写し取る場所だから）
const PLANNED_CODES: &[&str] = &[
    // ROTATE_AUTO_SKIPPED と SET_SCALE_CLAMPED は Phase 23、
    // WHITE_BALANCE_SKIPPED は Phase 24 で実装済み。
    // REFLECT_CLIPPED は Phase 25 が**足さないと決めた**ので消した
    // （はみ出しは reflect.clipped が真偽で言う。計画書 §7.4 と §5 の Phase 25）。
    // **計画書から名前が消えたら、ここからも消す**——この表に残ると、
    // 次に誰かが同じ名前を計画書へ書いたとき検討されないまま素通しになる
    //
    // Phase 29（§10）の 5 つは実装済みなのでここから消した
    //
    // Phase 33（§14.5）が「この段でやらない」として次の段へ送った、下地の
    // ごちゃつきの警告
    "TEXT_BACKGROUND_BUSY",
];

/// ドキュメントが名指しする code は、実在する code か実在する定数のどちらかである。
///
/// `every_documented_code_is_actually_reachable` はカタログ → 実装の向きしか見ない。
/// **逆向き（文書 → カタログ）が抜けていて、実際に幽霊を 2 つ通した**
/// （README の `NOT_FOUND` と design.md の `BACKGROUND_NOT_UNIFORM`）。
/// 書き写した例は、エージェントが最も写し取りやすい場所にある。
///
/// 計画書だけは例外で、これから作る code を先に名指しする。そこを一律に落とすと
/// 計画を書いた時点で赤くなり、検査ごと外したくなる。**予定の code を表で数え上げ、
/// 計画書の中でだけ通す。** 表に載ったまま実装された code と、計画書から消えたのに
/// 表に残った code は別の表明で落とす——表が実態から少しずつずれないようにするため
#[test]
fn every_code_named_in_the_docs_exists() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let v = schema_json();
    let mut known: Vec<String> = codes_of(&v, "errors");
    known.extend(codes_of(&v, "warnings"));

    // ドキュメントは Rust の定数名にも触れる（`MAX_CLEANUP` など）。
    // 実装に存在する定数は code ではないので、幽霊と区別して通す。
    //
    // `tests` も見るのは、**ベンチの入口が環境変数だから**である
    // （`KIRI_BENCH_DIR`）。本体の挙動ではないので `src` には置き場所が無いが、
    // 文書が名指しする以上、実在することは確かめたい。**ただし拾うのは
    // `pub const X: &str` の宣言だけにする。** テストのソース全文を許すと、
    // 表明の文字列やコメントに大文字の語が 1 度でも出てきた時点で「実在する」
    // ことになってしまい、この検査は何も守らなくなる
    let mut source = String::new();
    collect_source(&root.join("src"), &mut source);
    collect_public_string_constants(&root.join("tests"), &mut source);

    // 見るのは README と `docs` 配下の Markdown すべてである。**3 つを直書きしていた
    // ものを歩く側へ直した**——`docs/design.md` と `docs/implementation-plan.md` を
    // 主題ごとに分割したとき、直書きのままなら新しい文書だけが検査の外へ出る。
    // エージェントが写し取る場所が増えるほど、幽霊の入り口も増える。
    // README を分割したときに同じ歩き方が 3 つへ増えたので `published_docs` へ寄せた
    let docs = published_docs();

    // 計画書だけが未実装の code を名指ししてよい。分割後の計画書は
    // `docs/implementation-plan.md` と `docs/phases/` に分かれているので、
    // **両方を計画書として扱う**
    let is_plan =
        |doc: &str| doc == "docs/implementation-plan.md" || doc.starts_with("docs/phases/");

    // 逆向きも見る。計画書が名指しをやめた code が表に残ると、次に誰かが同じ名前を
    // 計画書へ書いたとき、検討されないまま素通しになる
    let plan: Vec<String> = docs
        .iter()
        .filter(|(doc, _)| is_plan(doc))
        .flat_map(|(_, text)| all_caps_words(text))
        .collect();
    for p in PLANNED_CODES {
        assert!(
            !known.iter().any(|k| k == p),
            "{p} は実装済みなので PLANNED_CODES から消すこと"
        );
        assert!(
            plan.iter().any(|w| w == p),
            "{p} は計画書が名指ししていないので PLANNED_CODES から消すこと"
        );
    }

    for (doc, text) in &docs {
        for name in all_caps_words(text) {
            let is_code = known.contains(&name);
            let is_constant = source.contains(&format!("const {name}"));
            let is_planned = is_plan(doc) && PLANNED_CODES.contains(&name.as_str());
            assert!(
                is_code || is_constant || is_planned,
                "{doc} が実在しない code を名指ししている: {name}"
            );
        }
    }
}

/// 大文字とアンダースコアだけで綴られた語を拾う。
///
/// 引用符の内側だけを見ようとすると、**バッククォートと二重引用符が混ざった
/// 文書で区切りの数え方が崩れる**（実際に `NOT_FOUND` を取りこぼした）。
/// 囲みに頼らず、語の形だけで拾う。数字だけの区画を持つ語は除く——
/// `IMG_0251` のような実写素材のファイル名がそれで、code ではない。
fn all_caps_words(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for token in text.split(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')) {
        let segments: Vec<&str> = token.split('_').collect();
        let looks_like_a_code = segments.len() >= 2
            && segments
                .iter()
                .all(|seg| seg.chars().any(|c| c.is_ascii_uppercase()));
        if looks_like_a_code && !found.contains(&token.to_string()) {
            found.push(token.to_string());
        }
    }
    found
}

/// 値が決まっている項目は、受け付ける値も返す。
///
/// `--format` / `--fit` は選択肢のある項目で、**綴りを外すと exit 2 で落ちる。**
/// `--json` なら hint が候補を挙げるが、それは呼んで失敗した後のことなので、
/// 呼ぶ前に選択肢を知れることが要る。
#[test]
fn schema_lists_the_accepted_values_for_enum_options() {
    let v = schema_json();
    let find = |command: &str, option: &str| -> Value {
        v["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == command)
            .unwrap()["options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == option)
            .unwrap_or_else(|| panic!("{command} に {option} が無い"))
            .clone()
    };

    let format: Vec<String> = find("cutout", "--format")["accepts"]
        .as_array()
        .unwrap_or_else(|| panic!("--format が accepts を返さない"))
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert_eq!(format, vec!["avif", "png", "jpeg", "webp"]);

    assert!(
        find("resize", "--fit")["accepts"].is_array(),
        "--fit が accepts を返さない"
    );
    // 自由な値を取る項目には付けない。空配列は「選択肢が無い」と読めてしまう
    assert!(find("cutout", "--tolerance").get("accepts").is_none());
}

/// 全コマンドで受けるオプションは 1 箇所にまとめて返す。
///
/// `--json` は契約の中心にありながら、clap のサブコマンドの引数一覧には現れない
/// （グローバル引数は実行時に伝播する）。**素直に組むと schema から丸ごと
/// 落ちる。** 各コマンドへ複製するのではなく「全部で受ける」と 1 度言う。
#[test]
fn schema_lists_the_options_that_every_command_accepts() {
    let v = schema_json();
    let globals = v["global_options"].as_array().unwrap();

    let json = globals
        .iter()
        .find(|o| o["name"] == "--json")
        .unwrap_or_else(|| panic!("--json が無い: {v}"));
    assert_eq!(json["global"], true);
    assert_eq!(json["takes_value"], false);

    // コマンド側には重複させない
    let cutout = v["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "cutout")
        .unwrap();
    assert!(
        !cutout["options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["name"] == "--json"),
        "--json がコマンド側にも出ている"
    );
}

/// すべての結果 JSON が schema_version を名乗る。
///
/// 契約が動いたときに、古い読み手が黙って誤読するのを防ぐ。
#[test]
fn every_report_carries_the_schema_version() {
    let expected = schema_json()["schema_version"].clone();
    let dir = fixture_dir();
    let img = product_image(&ProductSpec::default());
    let input = write_jpeg(dir.path(), "product.jpg", &img);
    let spec = write_spec(
        dir.path(),
        r#"{"items":[{"input":"product.jpg","output":"out/a.png"}]}"#,
    );

    let runs: Vec<Vec<String>> = vec![
        vec!["info".into(), input.display().to_string()],
        vec![
            "convert".into(),
            input.display().to_string(),
            "-o".into(),
            dir.path().join("c.png").display().to_string(),
        ],
        vec![
            "cutout".into(),
            input.display().to_string(),
            "-o".into(),
            dir.path().join("k.png").display().to_string(),
        ],
        vec!["batch".into(), spec.display().to_string()],
    ];

    for mut args in runs {
        let name = args[0].clone();
        args.push("--json".into());
        let out = kiri().args(&args).output().unwrap();
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(json_stdout(&out)["schema_version"], expected, "{name}");
    }
}

/// エラーの JSON も版を名乗る。失敗の形だけ契約から外れる理由が無い。
#[test]
fn the_error_json_carries_the_schema_version_too() {
    let expected = schema_json()["schema_version"].clone();
    let dir = fixture_dir();

    let out = kiri()
        .args([
            "info",
            dir.path().join("missing.jpg").to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(json_stdout(&out)["schema_version"], expected);
}

/// `--json` を付けなければ人間向けの要約を返す。既存の規約と同じ。
#[test]
fn schema_without_json_is_a_human_summary() {
    let out = kiri().args(["schema"]).output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);

    assert!(
        serde_json::from_str::<Value>(&text).is_err(),
        "--json 無しで JSON を返している"
    );
    assert!(text.contains("LOW_UNIFORMITY"), "{text}");
    assert!(text.contains("OUTPUT_EXISTS"), "{text}");
}

/// `kiri schema` に引数を渡して JSON を得る。
fn schema_json_with(args: &[&str]) -> Value {
    let out = kiri()
        .arg("schema")
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    json_stdout(&out)
}

fn command_names(v: &Value) -> Vec<String> {
    v["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_string())
        .collect()
}

/// 何も付けなければ全体を返し、全体であることを名乗る。
#[test]
fn the_whole_schema_says_it_is_whole() {
    let v = schema_json();
    assert_eq!(v["scope"]["command"], Value::Null);
    assert_eq!(v["scope"]["brief"], false);
    assert_eq!(v["scope"]["summary"], false);
    for section in [
        "errors",
        "warnings",
        "fields",
        "lint_checks",
        "compose_spec",
    ] {
        assert!(v[section].is_array(), "全体から {section} が落ちている");
    }
}

/// `kiri schema <command>` はそのコマンドの分だけを返す。
///
/// **全体は 200KB を超える。** エージェントが呼ぶ前に要るのは使うコマンドの
/// 呼び方と、その結果の読み方だけである。code の表は結果を読むのに要るので絞らない。
#[test]
fn schema_can_be_narrowed_to_one_command() {
    let whole = schema_json();
    let v = schema_json_with(&["cutout"]);

    assert_eq!(v["scope"]["command"], "cutout");
    assert_eq!(command_names(&v), vec!["cutout"]);
    // 中身は全体の cutout と同じ。絞り込みは削るだけで、組み立て直さない
    let whole_cutout = whole["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "cutout")
        .unwrap();
    assert_eq!(&v["commands"][0], whole_cutout);

    // 全体のうち cutout に出る値が、過不足なく残る
    assert_eq!(
        v["fields"],
        Value::Array(fields_appearing_in(&whole, &["cutout"]))
    );
    assert!(!v["fields"].as_array().unwrap().is_empty());

    // 結果の code を読むための表は残す
    assert_eq!(v["errors"], whole["errors"]);
    assert_eq!(v["warnings"], whole["warnings"]);
    assert_eq!(v["exit_codes"], whole["exit_codes"]);
    // spec を書くのは compose だけ、lint の条件の綴りが出るのは lint だけ
    assert!(v.get("compose_spec").is_none(), "{}", v["compose_spec"]);
    assert!(v.get("lint_checks").is_none(), "{}", v["lint_checks"]);
    assert!(schema_json_with(&["compose"])["compose_spec"].is_array());
    assert_eq!(
        schema_json_with(&["lint"])["lint_checks"],
        whole["lint_checks"]
    );
}

fn fields_appearing_in(v: &Value, commands: &[&str]) -> Vec<Value> {
    fields_of(v)
        .into_iter()
        .filter(|f| {
            f["appears_in"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| commands.contains(&a.as_str().unwrap()))
        })
        .collect()
}

/// `kiri schema batch` は項目ごとの cutout の値の読み方も返す。
///
/// **batch の結果の本体は `results[].result` に入った cutout の結果である。**
/// `appears_in` に batch を持つ値（`set.*`）だけに絞ると、項目の `mask.*` の
/// しきい値が 1 つも読めない。
#[test]
fn schema_for_batch_carries_the_fields_of_each_cutout() {
    let whole = schema_json();
    let v = schema_json_with(&["batch"]);
    assert_eq!(
        v["fields"],
        Value::Array(fields_appearing_in(&whole, &["batch", "cutout"]))
    );
    let paths: Vec<&str> = v["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert!(paths.iter().any(|p| p.starts_with("set.")), "{paths:?}");
    assert!(paths.iter().any(|p| p.starts_with("mask.")), "{paths:?}");
}

/// 入れ子のコマンドは親の名前で引ける。`model` は葉の `model list` として並ぶ。
#[test]
fn schema_narrows_a_nested_command_by_its_parent() {
    let v = schema_json_with(&["model"]);
    assert_eq!(command_names(&v), vec!["model list"]);
}

/// `kiri schema` が受けるコマンド名は、実際に並ぶコマンドと同じ綴りである。
///
/// 候補は clap に持たせるために定数で置いてある。サブコマンドを足して候補を
/// 足し忘れると、**そのコマンドだけ絞って引けない**。
#[test]
fn schema_accepts_every_command_name() {
    let v = schema_json();
    let mut expected: Vec<String> = command_names(&v)
        .iter()
        .map(|n| n.split(' ').next().unwrap().to_string())
        .collect();
    expected.dedup();

    let schema = v["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "schema")
        .unwrap();
    let accepts: Vec<String> = schema["arguments"][0]["accepts"]
        .as_array()
        .expect("schema の COMMAND に候補が無い")
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect();
    assert_eq!(accepts, expected);
}

/// `--brief` は長い説明だけを落とす。綴り・既定値・候補・しきい値は残る。
#[test]
fn schema_brief_drops_only_the_prose() {
    let full = schema_json_with(&["cutout"]);
    let brief = schema_json_with(&["cutout", "--brief"]);
    assert_eq!(brief["scope"]["brief"], true);

    let full_options = full["commands"][0]["options"].as_array().unwrap();
    let brief_options = brief["commands"][0]["options"].as_array().unwrap();
    assert_eq!(full_options.len(), brief_options.len());
    assert!(
        full_options.iter().any(|o| o.get("detail").is_some()),
        "落とす対象がそもそも無い"
    );
    for (f, b) in full_options.iter().zip(brief_options) {
        assert!(b.get("detail").is_none(), "{} が detail を持つ", b["name"]);
        let mut f = f.clone();
        f.as_object_mut().unwrap().remove("detail");
        assert_eq!(&f, b);
    }

    let full_fields = full["fields"].as_array().unwrap();
    let brief_fields = brief["fields"].as_array().unwrap();
    assert_eq!(full_fields.len(), brief_fields.len());
    for (f, b) in full_fields.iter().zip(brief_fields) {
        assert!(b.get("notes").is_none(), "{} が notes を持つ", b["path"]);
        assert_eq!(f["warns"], b["warns"]);
    }

    let size = |v: &Value| serde_json::to_string(v).unwrap().len();
    assert!(size(&brief) * 2 < size(&full), "--brief が半分にもならない");
}

/// コマンドを絞らない `--brief` は、全コマンド共通のオプションの説明も落とし、
/// 節は 1 つも落とさない。
#[test]
fn schema_brief_without_a_command_keeps_every_section() {
    let v = schema_json_with(&["--brief"]);
    assert_eq!(v["scope"]["command"], Value::Null);
    for section in [
        "errors",
        "warnings",
        "fields",
        "lint_checks",
        "compose_spec",
    ] {
        assert!(v[section].is_array(), "{section} が落ちている");
    }
    for o in v["global_options"].as_array().unwrap() {
        assert!(o.get("detail").is_none(), "{o}");
    }
    assert_eq!(command_names(&v), command_names(&schema_json()));
}

/// `--summary` は入口だけを返す。何があるかを見て、続きを `<command>` で引く。
#[test]
fn schema_summary_is_the_entrance() {
    let whole = schema_json();
    let v = schema_json_with(&["--summary"]);

    assert_eq!(v["scope"]["summary"], true);
    // 入口は説明を持たないので、長い説明を落とした返答でもある
    assert_eq!(v["scope"]["brief"], true);
    assert_eq!(command_names(&v), command_names(&whole));
    for c in v["commands"].as_array().unwrap() {
        assert!(c["about"].is_string(), "{c}");
        assert!(c.get("options").is_none(), "{c}");
        assert!(c.get("arguments").is_none(), "{c}");
    }
    // 空の配列にせず、キーごと落とす。空だと「code が 1 つも無い」と読める
    for section in [
        "errors",
        "warnings",
        "fields",
        "lint_checks",
        "compose_spec",
    ] {
        assert!(v.get(section).is_none(), "{section} が載っている");
    }
    assert_eq!(v["exit_codes"], whole["exit_codes"]);
    assert_eq!(v["profiles"], whole["profiles"]);

    let size = serde_json::to_string(&v).unwrap().len();
    assert!(size < 8 * 1024, "入口が {size} バイトある");
}

/// テキストの要約も、絞ったことと落としたことを名乗る。
#[test]
fn the_text_schema_says_what_it_left_out() {
    let text = |args: &[&str]| {
        let out = kiri().arg("schema").args(args).output().unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    let narrowed = text(&["cutout"]);
    assert!(narrowed.contains("cutout の分だけ"), "{narrowed}");
    assert!(narrowed.contains("LOW_UNIFORMITY"), "{narrowed}");

    let summary = text(&["--summary"]);
    assert!(!summary.contains("LOW_UNIFORMITY"), "{summary}");
    assert!(
        summary.contains("警告・エラーの一覧は kiri schema が返す"),
        "{summary}"
    );
}

/// 知らないコマンド名と、絞り込みと入口の同時指定は引数の誤りとして断る。
#[test]
fn schema_rejects_an_unknown_command_and_a_contradiction() {
    kiri().args(["schema", "cutuot", "--json"]).assert().code(2);
    kiri()
        .args(["schema", "cutout", "--summary", "--json"])
        .assert()
        .code(2);
}
