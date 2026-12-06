//! --max-bytes（Phase 19）

use super::*;

/// 梯子を回す素材。**圧縮しにくいノイズを載せる。**
///
/// 真っ平らな合成画像は品質 25 でも 75 でも数百バイトに収まってしまい、
/// 「段を降りた」と「最初から収まっていた」の区別が付かない。200x200 に
/// 抑えるのは、AVIF の梯子を大きな画像で回すと CI がそのぶん伸びるためである
pub(crate) fn budget_input(dir: &Path) -> PathBuf {
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        shadow: true,
        ..Default::default()
    });
    write_jpeg(dir, "budget.jpg", &img)
}

/// 品質の梯子。**実装の定数をそのまま引く。** 文面もテストも同じ 1 つの表を
/// 見ていないと、段を動かしたときに片方だけが古いまま緑になる
pub(crate) fn ladder() -> &'static [f32] {
    kiri::image_io::derive::QUALITY_LADDER
}

/// `--quality` の既定。**梯子と同じ理由で実装の定数をそのまま引く。**
/// ここを手書きしていたので、Phase 26 で 75 → 90 へ動かしたときに
/// 「梯子を降りたか」を見ているだけのテストまで落ちた
fn default_quality() -> f32 {
    kiri::image_io::DEFAULT_QUALITY
}

/// 既定の `--quality` から降りる段（要求品質より小さい段）。
fn rungs_below_default() -> Vec<f32> {
    ladder()
        .iter()
        .copied()
        .filter(|&q| q < default_quality())
        .collect()
}

/// 要求品質では収まらず、梯子のどこかでは収まる上限を 2 点返す。
///
/// **「基準の半分」のような割合で決め打ちにしない。** 素材は 200x200 と小さく、
/// JPEG には ICC の APP2 が 534 バイト固定で乗る。半分は品質 25 でも届かない
/// ことがあり、そこで固定すると (a) の検査が未達の道を通ったまま緑になる
/// （実際そうなった）。梯子の下限で何バイトになるかを測ってから決める。
///
/// 2 点返すのは、1 点だけだと「どんな上限でも最下段まで降りる」実装が通って
/// しまうためである。**どちらも実測から相対で決める**——絶対値のゆとりを
/// 足すと、素材が変わったときに意味が変わる
fn reachable_budgets(input: &Path, output: &Path, format: &str) -> [u64; 2] {
    let at = |quality: &str| {
        convert_json(input, output, &["--format", format, "--quality", quality])["outputs"][0]
            ["bytes"]
            .as_u64()
            .unwrap()
    };
    // 要求品質は CLI の既定、下限は梯子のいちばん下の段
    let baseline = at(&default_quality().to_string());
    let floor = at(&ladder().last().unwrap().to_string());
    assert!(
        floor < baseline,
        "{format}: 品質を落としても縮まない素材では梯子を試せない（{floor} / {baseline}）"
    );
    // いちばんきつい達成可能な上限と、そこから基準までの中点
    [floor, floor + (baseline - floor) / 2]
}

/// 達成できる上限を 1 つだけ要るとき用。緩いほうを使う
fn reachable_budget(input: &Path, output: &Path, format: &str) -> u64 {
    reachable_budgets(input, output, format)[1]
}

/// 受け入れ基準 (a)。**達成したら必ず `--max-bytes` 以下**である。
///
/// 報告と実ファイルの両方を見る。`render` が探索した大きさと書いたバイト列が
/// 食い違っても、報告だけを見る検査は素通りする。AVIF を 1 ケースに絞るのは、
/// 梯子 1 段あたりのエンコードが JPEG より桁で重いためである
#[test]
fn a_reachable_budget_always_lands_under_the_limit() {
    let dir = fixture_dir();
    let input = budget_input(dir.path());

    for format in ["jpeg", "avif"] {
        let output = dir.path().join(format!("out.{format}"));
        // 上限は 1 形式につき 1 度だけ測る。同じ値を 2 度測り直す理由が無い
        for max in reachable_budgets(&input, &output, format) {
            let v = convert_json(
                &input,
                &output,
                &["--format", format, "--max-bytes", &max.to_string()],
            );
            let out = &v["outputs"][0];
            let label = format!("{format} max={max}");
            assert!(
                out["bytes"].as_u64().unwrap() <= max,
                "{label}: 報告が上限を超えた: {out}"
            );
            assert_eq!(
                std::fs::metadata(&output).unwrap().len(),
                out["bytes"].as_u64().unwrap(),
                "{label}: 実ファイルと報告がずれた"
            );

            let quality = out["quality_used"].as_f64().unwrap() as f32;
            assert!(
                ladder().contains(&quality) && quality < default_quality(),
                "{label}: {quality} は要求品質より下の梯子の段ではない"
            );
            assert!(out["attempts"].as_u64().unwrap() > 1, "{label}: {out}");
            assert!(has_warning(&v, "QUALITY_REDUCED"), "{label}: {v}");
            assert!(
                !has_warning(&v, "MAX_BYTES_UNREACHABLE"),
                "{label}: 収まったのに未達と言っている"
            );
        }
    }
}

/// 受け入れ基準 (i)。`QUALITY_REDUCED` の `data` が揃っていること。
///
/// **エージェントは `message` を読まない。** 落とした事実だけでは次の判断が
/// できず、「いくつからいくつへ」「何バイトになったか」が要る
#[test]
fn the_quality_reduced_warning_carries_every_number() {
    let dir = fixture_dir();
    let input = budget_input(dir.path());
    let output = dir.path().join("reduced.jpg");
    let max = reachable_budget(&input, &output, "jpeg");

    let v = convert_json(&input, &output, &["--max-bytes", &max.to_string()]);
    let warning = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "QUALITY_REDUCED")
        .unwrap_or_else(|| panic!("QUALITY_REDUCED が無い: {v}"));
    let data = &warning["data"];
    let out = &v["outputs"][0];

    assert_eq!(data["requested"], default_quality());
    assert_eq!(data["quality_used"], out["quality_used"]);
    assert_eq!(data["max_bytes"], max);
    assert_eq!(data["bytes"], out["bytes"]);
    assert_eq!(data["attempts"], out["attempts"]);
    assert_eq!(data["format"], "jpeg");
}

/// 既定の `--quality` から降りはじめる段が、梯子の**最上段**であること。
///
/// Phase 26 で既定が 75 → 90 へ上がり、**梯子（85 が最上段）の全体が要求品質より
/// 下に来た。** 梯子そのものは 1 段も動かしていない——梯子は「降りる先」の集合で、
/// 出発点が上がったことと段の位置は別の話である。変わったのは
/// 「85 も降りる先になった」ことだけで、それをここで固定する。
///
/// 上限は最上段で実際に書けたバイト数をそのまま使う。割合で決め打ちにすると
/// 素材が変わったときに降りる段数が変わって意味を失う
#[test]
fn the_search_starts_from_the_top_rung_of_the_ladder() {
    let dir = fixture_dir();
    let input = budget_input(dir.path());
    let output = dir.path().join("top.jpg");

    let top = ladder()[0];
    assert!(
        top < default_quality(),
        "梯子の最上段 {top} が既定 {} より上にある",
        default_quality()
    );

    let bytes = |extra: &[&str]| {
        convert_json(&input, &output, extra)["outputs"][0]["bytes"]
            .as_u64()
            .unwrap()
    };
    let at_top = bytes(&["--quality", &top.to_string()]);
    let at_default = bytes(&[]);
    assert!(
        at_top < at_default,
        "既定と最上段で大きさが変わらない素材では梯子の 1 段目を試せない（{at_top} / {at_default}）"
    );

    let v = convert_json(&input, &output, &["--max-bytes", &at_top.to_string()]);
    let out = &v["outputs"][0];
    assert_eq!(
        out["quality_used"], top,
        "最初に降りる段が最上段ではない: {v}"
    );
    assert_eq!(out["attempts"], 2, "要求品質の 1 回 + 最上段の 1 回: {out}");
    assert!(has_warning(&v, "QUALITY_REDUCED"), "{v}");
}

/// 受け入れ基準 (b)。**未達なら要求品質のものを書く。**
///
/// 書いたファイルが `--max-bytes` 無しの出力と 1 バイトも違わないことで、
/// 「どうせ制約は破れているので画質まで捨てない」という決定を固定する。
/// 成果物は残り、終了コードも変わらない——合否で落とすのは別の仕事である
#[test]
fn an_unreachable_budget_writes_the_requested_quality_file() {
    let dir = fixture_dir();
    let input = budget_input(dir.path());
    let plain_path = dir.path().join("plain.jpg");
    let plain = convert_json(&input, &plain_path, &[]);
    let expected = std::fs::read(&plain_path).unwrap();

    let output = dir.path().join("tiny.jpg");
    let v = convert_json(&input, &output, &["--max-bytes", "64"]);
    assert_eq!(
        std::fs::read(&output).unwrap(),
        expected,
        "未達のときに書くものが --max-bytes 無しの出力と違う"
    );

    let out = &v["outputs"][0];
    assert_eq!(out["bytes"], plain["outputs"][0]["bytes"]);
    assert_eq!(out["quality_used"], default_quality(), "要求品質へ戻る");
    // 要求品質の 1 回 + 既定より下の段（既定 90 なら 85 / 75 / 65 / 55 / 45 / 35 / 25 の 7 段）
    assert_eq!(out["attempts"], 1 + rungs_below_default().len() as u64);

    let warning = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "MAX_BYTES_UNREACHABLE")
        .unwrap_or_else(|| panic!("MAX_BYTES_UNREACHABLE が無い: {v}"));
    let data = &warning["data"];
    assert_eq!(data["max_bytes"], 64);
    assert_eq!(data["bytes"], out["bytes"], "書いたファイルの大きさを言う");
    assert_eq!(data["attempts"], out["attempts"]);
    assert_eq!(data["format"], "jpeg");
    let smallest = data["smallest_bytes"].as_u64().unwrap();
    assert!(
        smallest > 64 && smallest <= out["bytes"].as_u64().unwrap(),
        "あとどれだけ足りないかを言えていない: {data}"
    );
    // **未達なので梯子は最下段まで降りきっている。** `<= 75` だと旧既定の
    // 名残りで、降りきったことを言えていない（実際に来るのは最下段の 25）
    assert_eq!(
        data["smallest_quality"].as_f64().unwrap() as f32,
        *ladder().last().unwrap(),
        "未達なのに梯子を降りきっていない: {data}"
    );
    assert!(warning["hint"].is_string(), "次の一手が要る: {warning}");
}

/// 受け入れ基準 (c)。同じ入力からは毎回同じ着地点になる。
///
/// **決定性は kiri の中核の約束である。** 梯子が時刻やタイムアウトを見た
/// 瞬間にここが割れる
#[test]
fn the_same_input_lands_on_the_same_rung_every_time() {
    let dir = fixture_dir();
    let input = budget_input(dir.path());
    let output = dir.path().join("stable.jpg");
    let max = reachable_budget(&input, &output, "jpeg").to_string();

    let once = || {
        let out = convert_json(&input, &output, &["--max-bytes", &max])["outputs"][0].clone();
        (
            out["quality_used"].clone(),
            out["attempts"].clone(),
            out["bytes"].clone(),
        )
    };
    let first = once();
    assert_eq!(once(), first);
    assert_eq!(once(), first);
}

/// 受け入れ基準 (f)。`--dry-run` でも探索は走る。
///
/// 書かないだけで、`bytes` / `quality_used` / `attempts` は本番と同じ実測値で
/// ある。ここが見積もりになると、dry-run は品質とサイズを決める用に使えない
#[test]
fn a_dry_run_searches_for_the_budget_without_writing() {
    let dir = fixture_dir();
    let input = budget_input(dir.path());
    let output = dir.path().join("real.jpg");
    let max = reachable_budget(&input, &output, "jpeg").to_string();

    let real = convert_json(&input, &output, &["--max-bytes", &max]);
    let dry_path = dir.path().join("dry.jpg");
    let dry = convert_json(&input, &dry_path, &["--max-bytes", &max, "--dry-run"]);

    assert!(!dry_path.exists(), "dry-run が書いている");
    assert!(
        real["outputs"][0]["attempts"].as_u64().unwrap() > 1,
        "探索が走らない上限では dry-run と本番の一致を見たことにならない"
    );
    for key in ["bytes", "quality_used", "attempts"] {
        assert_eq!(
            dry["outputs"][0][key], real["outputs"][0][key],
            "{key} が本番と食い違う"
        );
    }
    assert_eq!(warning_codes(&dry), warning_codes(&real));
}

/// 受け入れ基準 (e)。PNG は無損失なので段を降りない。
///
/// ファイルは `--max-bytes` 無しの PNG と 1 バイトも変わらず、`attempts` は 1、
/// `quality_used` は null になる。**同じバイト列を 8 回作らない**ことが要点で、
/// 「試したが変わらなかった」と「試す意味が無い」は結果が同じでも報告が違う
#[test]
fn png_ignores_the_budget_but_says_why() {
    let dir = fixture_dir();
    let input = budget_input(dir.path());
    let plain_path = dir.path().join("plain.png");
    convert_json(&input, &plain_path, &[]);
    let expected = std::fs::read(&plain_path).unwrap();

    let output = dir.path().join("budget.png");
    let v = convert_json(&input, &output, &["--max-bytes", "1k"]);
    assert_eq!(std::fs::read(&output).unwrap(), expected);

    let out = &v["outputs"][0];
    assert_eq!(out["attempts"], 1, "段を降りてはいけない");
    assert!(out["quality_used"].is_null(), "PNG に品質は無い: {out}");
    let warning = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "MAX_BYTES_UNREACHABLE")
        .unwrap_or_else(|| panic!("MAX_BYTES_UNREACHABLE が無い: {v}"));
    assert_eq!(warning["data"]["attempts"], 1);
    assert!(
        warning["data"].get("smallest_bytes").is_none(),
        "段を降りていないのに最小を語っている: {warning}"
    );
    let hint = warning["hint"].as_str().unwrap();
    assert!(hint.contains("jpeg"), "品質で収める道を示すべき: {hint}");
}

/// 同じ品質が、結果と警告の `data` で同じ字面になる。
///
/// **`f32` をそのまま JSON へ出すと綴りが割れる。** serde は `33.3` と書くが、
/// `serde_json::Value` へ入れると `f64` へ広がって `33.29999923706055` になる。
/// `outputs[].quality_used` と `data.quality_used` は同じ値を指しているので、
/// エージェントが突き合わせたときに一致しなければならない。
///
/// **JPEG の報告は「エンコーダが受け取った値」である。** `image` の JPEG
/// エンコーダは `u8` しか受けず、`--quality 33.3` は 33 として効く
#[test]
fn a_fractional_quality_is_spelled_the_same_everywhere() {
    let dir = fixture_dir();
    let input = budget_input(dir.path());

    // AVIF は f32 をそのまま受けるので 33.3 が残る
    let avif = dir.path().join("frac.avif");
    let v = convert_json(&input, &avif, &["--format", "avif", "--quality", "33.3"]);
    assert_eq!(v["outputs"][0]["quality_used"], 33.3, "{v}");

    let jpeg = dir.path().join("frac.jpg");
    let v = convert_json(&input, &jpeg, &["--format", "jpeg", "--quality", "33.3"]);
    assert_eq!(
        v["outputs"][0]["quality_used"], 33.0,
        "JPEG は整数へ丸めて渡している: {v}"
    );

    // 落とした実行では requested も同じ規約で綴られる
    let at = |quality: &str| {
        convert_json(&input, &jpeg, &["--format", "jpeg", "--quality", quality])["outputs"][0]
            ["bytes"]
            .as_u64()
            .unwrap()
    };
    let bottom = ladder().last().unwrap().to_string();
    let (baseline, floor) = (at("33.3"), at(&bottom));
    assert!(floor < baseline, "品質を落としても縮まない素材");
    let max = floor + (baseline - floor) / 2;

    let v = convert_json(
        &input,
        &jpeg,
        &[
            "--format",
            "jpeg",
            "--quality",
            "33.3",
            "--max-bytes",
            &max.to_string(),
        ],
    );
    let warning = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "QUALITY_REDUCED")
        .unwrap_or_else(|| panic!("QUALITY_REDUCED が無い: {v}"));
    assert_eq!(
        warning["data"]["requested"], 33.3,
        "要求した値をそのまま言う: {warning}"
    );
    assert_eq!(
        warning["data"]["quality_used"], v["outputs"][0]["quality_used"],
        "同じ品質が 2 通りに綴られている: {v}"
    );
    // 33.3 より下の段は下限だけ
    assert_eq!(
        v["outputs"][0]["quality_used"],
        *ladder().last().unwrap() as f64
    );
}

/// 受け入れ基準 (h)。spec の `max_bytes` は数値でも文字列でも書ける。
///
/// エージェントが書く JSON には両方が現れる。片方を断ると、CLI では通る
/// 書き方が spec でだけ通らない道具になる
#[test]
fn a_spec_takes_the_budget_as_a_number_or_a_string() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 200,
        height: 200,
        shadow: true,
        ..Default::default()
    });
    write_jpeg(dir.path(), "p.jpg", &img);

    // 要求品質と梯子の下限を先に測って、届く上限を決める（`reachable_budget`
    // と同じ理由。割合で決め打ちにすると未達の道を通ったまま緑になる）
    let spec = write_spec(
        dir.path(),
        r#"{"defaults":{"format":"jpeg"},
            "items":[{"input":"p.jpg","output":"out/plain.jpg"},
                     {"input":"p.jpg","output":"out/floor.jpg","quality":25}]}"#,
    );
    let probe = json_stdout(&run_batch(&spec, &[]));
    let bytes = |i: usize| {
        probe["results"][i]["result"]["outputs"][0]["bytes"]
            .as_u64()
            .unwrap()
    };
    let (baseline, floor) = (bytes(0), bytes(1));
    assert!(floor < baseline, "品質を落としても縮まない素材");
    let max = (baseline + floor) / 2;

    let spec = write_spec(
        dir.path(),
        &format!(
            r#"{{"defaults":{{"format":"jpeg"}},
                 "items":[{{"input":"p.jpg","output":"out/n.jpg","max_bytes":{max}}},
                          {{"input":"p.jpg","output":"out/s.jpg","max_bytes":"{max}"}}]}}"#
        ),
    );
    let v = json_stdout(&run_batch(&spec, &[]));
    assert_eq!(v["failed"], 0, "{v}");
    for i in 0..2 {
        let result = &v["results"][i]["result"];
        let out = &result["outputs"][0];
        assert!(out["bytes"].as_u64().unwrap() <= max, "{i}: {out}");
        assert!(has_warning(result, "QUALITY_REDUCED"), "{i}: {result}");
    }
    assert_eq!(
        v["results"][0]["result"]["outputs"][0]["quality_used"],
        v["results"][1]["result"]["outputs"][0]["quality_used"],
        "数値と文字列で着地点が違う"
    );
}

/// 受け入れ基準 (h)。読めない `max_bytes` はその項目を落とす。
///
/// **黙って無視しない。** 上限が効かないまま数百点が処理されると、気づけるのは
/// 配信の段になる。CLI では clap が code 無しの exit 2 で断るので、
/// `INVALID_MAX_BYTES` が出るのは spec 経由だけである（batch は 1 件の失敗で
/// 全体を止めないので、終了コードは処理失敗の 4 になる）
#[test]
fn a_malformed_budget_in_a_spec_is_refused() {
    let dir = fixture_dir();
    let img = product_image(&ProductSpec {
        width: 60,
        height: 60,
        ..Default::default()
    });
    write_jpeg(dir.path(), "p.jpg", &img);

    for written in ["\"1.5m\"", "\"500g\"", "\"\"", "0", "-1", "1.5", "true"] {
        let spec = write_spec(
            dir.path(),
            &format!(
                r#"{{"items":[{{"input":"p.jpg","output":"out/x.jpg","max_bytes":{written}}}]}}"#
            ),
        );
        let out = run_batch(&spec, &[]);
        assert_eq!(out.status.code(), Some(4), "max_bytes:{written}");
        let v = json_stdout(&out);
        assert_eq!(
            v["results"][0]["error"]["code"], "INVALID_MAX_BYTES",
            "max_bytes:{written}"
        );
    }
}

/// CLI 側の書式違いは clap が断る。**code は伴わない**（`ErrorKind::Argument`
/// の説明がそう述べている唯一の失敗である）ので、stdout は空のままになる
#[test]
fn a_malformed_budget_on_the_command_line_is_refused_by_the_parser() {
    let dir = fixture_dir();
    let input = budget_input(dir.path());
    for written in ["1.5m", "0", "500g", "-1"] {
        let out = kiri()
            .args([
                "convert",
                input.to_str().unwrap(),
                "-o",
                dir.path().join("x.jpg").to_str().unwrap(),
                "--max-bytes",
                written,
                "--json",
            ])
            .output()
            .unwrap();
        let code = argument_error(&out).0;
        // `-1` は値ではなくオプションとして読まれる（Phase 48 の 29.4）
        let expected = if written == "-1" {
            "UNKNOWN_ARGUMENT"
        } else {
            "INVALID_MAX_BYTES"
        };
        assert_eq!(code, expected, "--max-bytes {written}");
    }
}
