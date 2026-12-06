//! 規格（`--profile`）を引数へ当て、利用者の指定が規格を押しのけたことを報せる。
//!
//! 派生（`--derive`）の形式と寸法が規格から外れたときの警告もここで組む。

use std::path::Path;

use serde_json::{Value, json};

use crate::batch::SetPlacement;
use crate::cli::{CutoutArgs, OutputOpts};
use crate::commands::output::{self, round4};
use crate::image_io::OutputFormat;
use crate::profile;
use crate::warning::{Warning, WarningCode};

/// profile の値を設定へ当てる。**優先順位は「明示指定 > profile > 既定」の 1 本。**
///
/// 返すのは当て終えた `CutoutArgs` で、`--profile` を渡していなければ `None`
/// ——そのときは複製も起きず、結果 JSON も 1 バイト変わらない。
///
/// **当てるのは `write_defaults` が返した項目だけである。** 何を書くかは
/// `profile::Rules` が唯一の定義で、ここは写し取るだけ——この関数に
/// 「amazon なら 1600」のような数が 1 つでも現れたら、表が 2 つになっている。
///
/// **上書きは項目ごとに 1 件ずつ報せる。** まとめて 1 件にすると、どの指定が
/// profile を押しのけたのかを `message` の散文から抜き直すことになる。
pub(super) fn apply_profile(args: &CutoutArgs, warnings: &mut Vec<Warning>) -> Option<CutoutArgs> {
    let profile = args.profile?;
    let want = profile.write_defaults();
    let explicit = args.explicit;
    let mut out = args.clone();

    // **canvas はここで当てない。** 段の選択に切り抜き後の商品の長辺が要る
    // ので、画像を読む前のこの関数では寸法が決まらない（`resolve_canvas`）。
    // `want.canvas` を読まないのはそのためで、`write_defaults` が返す
    // `CanvasChoice` は「決めるか否か」しか言わない

    // **優先順位は 明示指定 > set > profile > 既定。** `set` は
    // `--fill-ratio` と同じ席を争うので、どちらかがあれば profile の占有率は
    // 効かない。明示のほうを先に見るのは、両方あるときに勝つのが明示だから
    // である（spec では両方書けないよう `batch::validate_set` が断っている
    // ので、ここへ届くのは CLI から `--fill-ratio` を明示した実行だけになる）
    if let Some(ratio) = want.fill_ratio {
        match args.set {
            _ if explicit.fill_ratio => warnings.extend(overridden(
                profile,
                "fill_ratio",
                "--fill-ratio",
                json!(round4(ratio)),
                json!(round4(args.fill_ratio)),
            )),
            Some(set) => warnings.push(overridden_by_set(profile, set, ratio)),
            None => out.fill_ratio = ratio,
        }
    }

    // **出力先の拡張子は「形式の明示指定」として扱う。** 優先順位は
    // `--format` > `--output` の拡張子 > profile > 既定 の 4 段になる。
    //
    // 拡張子を「未指定なら」の推論（＝既定の振る舞い）と読むと、優先順位の
    // 1 本に素直に従って profile が勝ち、`-o out.png --profile amazon` が
    // **`.png` という名前のファイルに JPEG を書く**。拡張子と中身が食い違う
    // ファイルは `outputs[].path` が嘘をつくことになり、配信側も他のツールも
    // 拡張子で形式を判断するので、その嘘は kiri の外まで運ばれる。
    // **綴った名前のほうが profile より具体的な指示である**と読むのが、
    // 「指定したのに効かない」を作らないという `cli/` 全体の姿勢に合う。
    //
    // profile の形式で書きたいなら拡張子をそちらに揃える。押しのけたことは
    // `--format` で押しのけたときとまったく同じ `PROFILE_OVERRIDDEN` で言う
    // ——「profile が求めた値」と「実際に効いた値」が要るという理由は、
    // どちらが押しのけたかで 1 つも変わらない
    if let Some(wanted) = want.format {
        let by_flag = explicit.format.then_some(args.out.format).flatten();
        match (by_flag, OutputFormat::from_path(&args.out.output)) {
            (Some(used), _) => warnings.extend(overridden(
                profile,
                "format",
                "--format",
                json!(wanted.as_str()),
                json!(used.as_str()),
            )),
            (None, Some(used)) => warnings.extend(overridden_by_extension(
                profile,
                &args.out.output,
                wanted,
                used,
            )),
            // 拡張子を綴っていない（`--naming` の雛形など）。
            // ここで初めて profile が形式を決める
            (None, None) if !spells_an_extension(&args.out.output) => out.out.format = Some(wanted),
            // **拡張子はあるが kiri の知らない綴りである。** ここで profile に
            // 決めさせると、`-o out.xyz --profile amazon` が `.xyz` という
            // 名前の JPEG を黙って書く——`--profile` を付けたかどうかだけで
            // `UNKNOWN_OUTPUT_FORMAT` が消えることになり、すぐ上のコメントが
            // 宣言している「拡張子と中身が食い違うファイルを作らない」を
            // 同じ if 式の最後の枝が破る。
            //
            // 何もせずに抜けると `out.out.format` は `None` のままなので、
            // `output::resolve_format` が profile の有無に関わらず同じ
            // `UNKNOWN_OUTPUT_FORMAT` で断る。**断る場所を増やさない**のは、
            // 同じ失敗の文面と code を 2 箇所で綴らないためである
            (None, None) => {}
        }
    }

    if let Some(color) = want.background {
        if explicit.background {
            warnings.extend(overridden(
                profile,
                "background",
                "--background",
                json!(color),
                json!(args.out.background),
            ));
        } else {
            out.out.background = color;
        }
    }

    // `--flatten` は CLI では真偽のフラグなので、コマンドラインから明示できる
    // のは真だけである（`--flatten false` とは書けない）。**spec は偽も書ける**
    // ——`ItemSettings.flatten` は `Option<bool>` なので、
    // `{"profile":"amazon","flatten":false}` は「偽を明示した」として届き、
    // profile が求める真を押しのけて `PROFILE_OVERRIDDEN {key: flatten}` が
    // 実際に出る。**明示を黙って無視する枝を 1 つも作らない**という規約が、
    // ここでは spec 経由で現に効いている
    if let Some(flatten) = want.flatten {
        if explicit.flatten {
            warnings.extend(overridden(
                profile,
                "flatten",
                "--flatten",
                json!(flatten),
                json!(args.out.flatten),
            ));
        } else {
            out.out.flatten = flatten;
        }
    }

    // **派生が自分で書いた形式は、上の 3 段（`--format` > 拡張子 > profile）を
    // 1 つも通らない。** 通らないものを黙って通すと、`--profile amazon` で
    // 書いた AVIF が同じ amazon の `kiri lint` で落ちる。押しのけたことを
    // 派生ごとに名乗らせる理由は `derivation_overridden` の doc に書いた。
    //
    // **`formats` が空（＝形式の規定なし）の規格では 1 件も出ない。** 規定が
    // 無いものを上書きと呼ぶと、`PROFILE_OVERRIDDEN` が「profile を指定した
    // のに効かなかった項目」以外を語り始める
    if !profile.rules.formats.is_empty() {
        for (index, spec) in output::specs(&args.out).iter().enumerate() {
            match spec.format {
                Some(used) if !profile.rules.formats.contains(&used) => warnings.push(
                    derivation_overridden(profile, index, spec.role.as_deref(), used),
                ),
                // 形式を書かなかった派生は `--output` の解決結果を継ぐので、
                // profile の形式はそこから届く（`derivation_overridden` の doc）
                _ => {}
            }
        }
    }

    if let Some(bytes) = want.max_bytes {
        if explicit.max_bytes {
            let used = args.out.max_bytes.map_or(Value::Null, Value::from);
            warnings.extend(overridden(
                profile,
                "max_bytes",
                "--max-bytes",
                json!(bytes),
                used,
            ));
        } else {
            out.out.max_bytes = Some(bytes);
        }
    }

    Some(out)
}

/// キャンバスの寸法を確定させる。**profile が決める実行では、ここが初めて
/// 寸法を知る場所である。**
///
/// # なぜ `apply_profile` ではないか
///
/// profile の canvas は「占有率を通したときに拡大にならない最大の段」で決まり
/// （`profile::Profile::canvas_for`）、その判断には**切り抜いて回した後の商品の
/// 外接矩形**が要る。`apply_profile` は画像を読む前に走るので、そこでは決めら
/// れない。`args.canvas` が読まれるのはこの後の 2 箇所（長辺の換算と配置の分岐）
/// だけなので、遅らせても読む側から見た順序は変わらない。
///
/// # `PROFILE_OVERRIDDEN`（canvas）がここに来る理由
///
/// `--canvas` を明示した実行では「profile が求めた値」と「実際に効いた値」を
/// 並べるが、**前者は切り抜いた後にしか分からない。** そのため canvas の
/// 1 件だけが `run()` の先頭（`profile_warnings`）ではなくここで積まれ、
/// 結果の警告の後・キャンバス配置の警告（`SET_SCALE_CLAMPED` /
/// `CANVAS_UPSCALED`）の前に並ぶ。
///
/// 他の項目は `run()` の先頭に並ぶ。「指示についての警告を先に出す」という規約を
/// canvas だけが外れるのは、それが指示ではなく**結果が出てから分かる事実**
/// だからである。並びとしても canvas の話が 1 箇所にまとまる。
///
/// # 効かせる占有率
///
/// 段の選択には `args.fill_ratio`——`apply_profile` を通った後の、実際に効く
/// 占有率——を渡す。profile の値ではないのは、`--fill-ratio` で押しのけられた
/// 実行と、占有率を規定しない規格（shopify）では効く値がそちらではないから
/// である。
///
/// **`set` がある実行だけは 1.0 を渡す。** `set` の占有率は点ごとに
/// キャンバス寸法から逆算されるので（`SetPlacement::fill_ratio`）、段を選ぶ
/// 時点では確定しない。ここで `args.fill_ratio`（`set` がある実行では CLI の
/// 既定 0.85 のまま）を読むと、**実効占有率がそれを超えたときに選んだ段が
/// 「拡大にならない最大の段」でなくなる**（`align: "height"` と横長の商品、
/// `align: "bbox"` と高い目標占有率がこれに当たる）。1.0 は最も安全側で、
/// `canvas ≤ 商品の長辺` を満たす段しか選ばないので拡大が増えることはない。
/// `set` の目的（占有率はキャンバス寸法から逆算される）とも整合する
pub(super) fn resolve_canvas(
    args: &CutoutArgs,
    content: Option<(u32, u32, u32, u32)>,
    warnings: &mut Vec<Warning>,
) -> Option<(u32, u32)> {
    let Some(profile) = args.profile else {
        return args.canvas;
    };
    if !profile.decides_canvas() {
        return args.canvas;
    }
    // 前景が 1 画素も無い実行では最小の段になるが、この後 `place_on_canvas` が
    // `NO_FOREGROUND` で断るので、選んだ段が成果物に出ることはない
    let subject_long_side = content.map_or(0, |(x1, y1, x2, y2)| (x2 - x1 + 1).max(y2 - y1 + 1));
    let fill_for_rung = if args.set.is_some() {
        1.0
    } else {
        args.fill_ratio
    };
    let (cw, ch) = profile.canvas_for(subject_long_side, fill_for_rung);
    if args.explicit.canvas {
        let used = args.canvas.map_or(Value::Null, |(w, h)| json!([w, h]));
        warnings.extend(overridden(
            profile,
            "canvas",
            "--canvas",
            json!([cw, ch]),
            used,
        ));
        return args.canvas;
    }
    Some((cw, ch))
}

/// 出力先が**拡張子を綴っているか**。
///
/// **`OutputFormat::from_path` の `None` は 2 つの意味を持つ。** 「拡張子が
/// 無い」（`--naming` の雛形や、これから綴る名前）と「拡張子はあるが kiri の
/// 知らない綴り」で、前者は profile が形式を決めてよく、後者は誰が決めても
/// 拡張子と中身が食い違う。`from_path` の戻り値だけを見ていると 2 つが同じ形に
/// なるので、ここで割る。
///
/// UTF-8 でない拡張子も「綴っている」側に数える。kiri は形式として読めないが、
/// 綴られている以上それは名前の一部であり、**断る向きが安全側**である。
fn spells_an_extension(path: &Path) -> bool {
    path.extension().is_some()
}

/// 派生が profile の許す形式の外へ出たことを報せる。
///
/// # なぜ派生ごとに 1 件出すか
///
/// `--derive 'format=avif'` や `--formats` は `--output` の拡張子も `--format`
/// も通らないので、**profile の形式指定を丸ごと迂回する**。黙って通すと
/// `--profile amazon` で書いたものが同じ amazon の `kiri lint` で落ちる——
/// `FILL_RATIO_MARGIN` の doc が「最も高くつく失敗」と名指ししているものである。
/// まとめて 1 件にすると、どの出力が規格の外なのかを散文から抜き直すことになる
/// （`apply_profile` が項目ごとに 1 件出すのと同じ理由）。
///
/// # どの出力の話かを名乗る
///
/// **パスはまだ綴れない。** 多派生のパスは最終画像の寸法が決まってから
/// `output::resolve` が決める（`{width}` を含む雛形があるため）ので、ここでは
/// `derive`（`specs()` の並びの添字＝ `outputs[]` の並びの添字）と、書いて
/// あれば `role`（`outputs[].role` と同じ文字列）で指す。書き出した後の
/// 警告が `data.output` でパスを名乗るのと役目は同じで、指せるものが違うだけ
/// である。
///
/// # 形式を書かなかった派生
///
/// `output::resolve` は `spec.format.unwrap_or(plan.format)` で継ぐ。
/// `plan.format` は `--format` > `--output` の拡張子 > profile の順に解決した
/// 1 つなので、**profile の形式はそこから派生へ届く**。つまり迂回しうるのは
/// 形式を自分で書いた派生だけで、ここが見るのもそれだけでよい。
fn derivation_overridden(
    profile: &profile::Profile,
    index: usize,
    role: Option<&str>,
    used: OutputFormat,
) -> Warning {
    let allowed: Vec<&str> = profile.rules.formats.iter().map(|f| f.as_str()).collect();
    let warning = Warning::new(
        WarningCode::ProfileOverridden,
        format!(
            "--profile {} が許すのは {} ですが、{} {} で書きます",
            profile.name,
            allowed.join(" / "),
            which_derivation(index, role),
            used.as_str()
        ),
    )
    .with_hint(format!(
        "この出力は同じ --profile {} の kiri lint で format が fail になります。\
         規格の内側で書くなら派生の format を外すか {} のどれかにしてください",
        profile.name,
        allowed.join(" / ")
    ))
    .with_data("key", "format")
    // **求めた値は許容の並びそのものである。** 第一候補 1 つを出すと
    // 「png でも通る」ことが結果から読めなくなる
    .with_data("profile", json!(allowed))
    .with_data("used", used.as_str())
    .with_data("derive", index);
    tag_derivation(warning, role)
}

/// 文面の中でその派生を指す語。**係助詞まで含めて返す。**
///
/// 役目を書いた派生では `（role thumb）` が付くので、呼ぶ側が
/// `「{} は」` と綴ると全角の `）` の後に半角スペースが 1 つ残る
/// （`派生 1（role thumb） は avif で書きます`）。**配る文面に
/// 連続スペースや浮いたスペースを入れない**という規約なので、区切りの
/// 有無をここで吸収する——呼ぶ側は `{}` の後に半角スペースを 1 つ置いて
/// 次の語を続ければ、どちらの形でも正しい間隔になる。
fn which_derivation(index: usize, role: Option<&str>) -> String {
    match role {
        Some(role) => format!("派生 {index}（role {role}）は"),
        None => format!("派生 {index} は"),
    }
}

/// 派生を指す警告に `role` を添える。**役目を書いていない派生には足さない。**
///
/// 派生を必ず指せるのは `data.derive`（並びの添字）で、`role` はそれを人が
/// 読めるようにする添え物である。**形式の警告と寸法の警告で同じ足し方をする**
/// ——片方だけが `role` を落とすと、受け手は警告の `key` ごとに別の当て方を
/// 書かされる。
fn tag_derivation(warning: Warning, role: Option<&str>) -> Warning {
    match role {
        Some(role) => warning.with_data("role", role),
        None => warning,
    }
}

/// 派生が profile の**寸法**の外へ出たことを報せる。
///
/// # なぜ形式と同じ場所で出さないか
///
/// 形式は最終画像の寸法を 1 つも見ないので `apply_profile`（設定が確定する
/// 場所）で決まる。**寸法はそうはいかない**——`--derive 'width=800'` が
/// 実際に何 px になるかは、元の縦横比・`fit`・`allow_upscale` で決まるので、
/// 最終画像ができるまで 1 つに定まらない。`--sizes 400` を「長辺 400」と
/// 決めつけて報せると、縦長の素材で長辺が 1200 になる実行にまで
/// 「規格の外です」と言うことになる——**測っていないものを測ったと言わない。**
///
/// そこで書き出しの直前に `resize::plan`（`output::resolve` と `render` が
/// 使うのと同じ純関数）で出力寸法を出してから照らす。同じ関数を通すので、
/// ここが言う寸法と `outputs[].width` / `height` が食い違うことはない。
///
/// # 寸法を書かなかった派生
///
/// `DeriveSpec::resize()` が `None` を返す派生（`width` も `height` も無い）は
/// **最終画像をそのまま書く**。最終画像は `--canvas` / `--fill-ratio` /
/// `--longest-side` を profile が決めた結果なので、規格の寸法はそこから
/// 届いている——形式を書かなかった派生が `--output` の解決結果を継ぐのと
/// まったく同じ関係である。だからここは見ない。
///
/// # 何を照らすか
///
/// `longest_side_min` / `longest_side_max` / `max_pixels` の 3 つで、これは
/// `Rules` のうち**寸法だけで決まる条件のすべて**である（`square` は
/// `Check::Square` が見るが、縦横比を変える派生は `fit exact` だけで、
/// `--derive` はそれを受け付けない）。`lint` が見る条件を 2 箇所で数え直す
/// ことになるが、照らす値そのものは `Rules` の 1 つの表から読む。
pub(super) fn derivation_size_warnings(
    profile: &profile::Profile,
    opts: &OutputOpts,
    source: (u32, u32),
) -> Vec<Warning> {
    let rules = &profile.rules;
    let mut out = Vec::new();
    for (index, spec) in output::specs(opts).iter().enumerate() {
        let Some(resize) = spec.resize() else {
            continue;
        };
        // **断られる指定はここでは黙る。** `--allow-upscale` を付けずに
        // 拡大を求めた派生は `output::resolve` が同じ `plan` で断るので、
        // ここが先に「規格の外です」と言うと、実際には 1 枚も書かれない
        // 出力について警告だけが残る
        let Ok(plan) = crate::transform::resize::plan(source, &resize) else {
            continue;
        };
        let (w, h) = plan.output;
        let long = u64::from(w.max(h));
        let pixels = u64::from(w) * u64::from(h);
        let size = format!("{w}x{h}");

        let below = rules
            .longest_side_min
            .is_some_and(|min| long < u64::from(min));
        let above = rules
            .longest_side_max
            .is_some_and(|max| long > u64::from(max));
        if below || above {
            out.push(derivation_size_overridden(
                profile,
                index,
                spec.role.as_deref(),
                "longest_side",
                json!({ "min": rules.longest_side_min, "max": rules.longest_side_max }),
                json!(long),
                &spell_longest_side(rules.longest_side_min, rules.longest_side_max),
                &format!("{size}（長辺 {long}）"),
            ));
        }
        if rules.max_pixels.is_some_and(|max| pixels > max) {
            out.push(derivation_size_overridden(
                profile,
                index,
                spec.role.as_deref(),
                "max_pixels",
                json!(rules.max_pixels),
                json!(pixels),
                &format!("総画素数 {} 以下", rules.max_pixels.unwrap_or_default()),
                &format!("{size}（{pixels} 画素）"),
            ));
        }
    }
    out
}

/// 長辺の規定を人が読む 1 つの語にする。**片方しか無い規格でもそう名乗る。**
///
/// `500〜10000 の範囲` と `5000 以下` を同じ形へ畳むと、上限だけの規格
/// （shopify）に下限があるように読める。**語尾は必ず日本語で終える**
/// ——呼ぶ側が `{demand}ですが` と続けるので、`10000` で終わると
/// 数字と仮名が地続きになる。
fn spell_longest_side(min: Option<u32>, max: Option<u32>) -> String {
    match (min, max) {
        (Some(min), Some(max)) => format!("長辺 {min}〜{max} の範囲"),
        (Some(min), None) => format!("長辺 {min} 以上"),
        (None, Some(max)) => format!("長辺 {max} 以下"),
        // 規定が無ければ呼ばれない（`below` も `above` も偽になる）
        (None, None) => String::new(),
    }
}

/// 寸法の `PROFILE_OVERRIDDEN` を 1 件組む。
///
/// **`data` の形は形式の警告と同じ**（`key` / `profile` / `used` / `derive` /
/// `role`）にする。受け手が答えたいのは「profile を指定したのに効かなかった
/// 項目はどれか」で、効かなかったのが形式か寸法かで拾い方を変える理由が無い。
#[expect(clippy::too_many_arguments, reason = "文面と data を 1 箇所で組むため")]
fn derivation_size_overridden(
    profile: &profile::Profile,
    index: usize,
    role: Option<&str>,
    key: &'static str,
    wanted: Value,
    used: Value,
    demand: &str,
    written: &str,
) -> Warning {
    let warning = Warning::new(
        WarningCode::ProfileOverridden,
        format!(
            "--profile {} が求めるのは{demand}ですが、{} {written}で書きます",
            profile.name,
            which_derivation(index, role),
        ),
    )
    .with_hint(format!(
        "この出力は同じ --profile {} の kiri lint で {key} が fail になります。\
         規格の内側で書くなら派生の width / height を{demand}に収まる値にしてください",
        profile.name,
    ))
    .with_data("key", key)
    .with_data("profile", wanted)
    .with_data("used", used)
    .with_data("derive", index);
    tag_derivation(warning, role)
}

/// 明示指定が profile の値を押しのけたことを報せる。
///
/// **同じ値なら黙っている。** この警告が答えているのは「profile を指定したのに
/// 効かなかった項目はどれか」であり、同じ値に落ち着いた項目について
/// `profile` と `used` に同じ数を並べても、読む側の次の一手は 1 つも変わらない。
///
/// `data` のキーは spec の綴り（`fill_ratio` / `max_bytes`）に合わせる。
/// 結果 JSON の他のキーがすべて snake_case なので、ここだけ `--fill-ratio` と
/// 綴ると受け手はどちらでも拾える分岐を書かされる。CLI の綴りは `message` が言う。
///
/// **`profile` と `used` の両方を入れる。** 片方だけでは、規格が求めた値から
/// どれだけ外したのかを呼び出し側が測れない。
fn overridden(
    profile: &profile::Profile,
    key: &str,
    flag: &str,
    wanted: Value,
    used: Value,
) -> Option<Warning> {
    let message = format!(
        "--profile {} は {flag} {} を求めましたが、明示した {} が効きます",
        profile.name,
        spell(&wanted),
        spell(&used)
    );
    let hint = format!(
        "profile の値で書くなら {flag} を外してください（規格の条件と出典は kiri schema の profiles[] にあります）"
    );
    overridden_with(key, wanted, used, message, hint)
}

/// 出力先の拡張子が profile の求めた形式を押しのけたことを報せる。
///
/// **`--format` で押しのけたときと同じ `code` / 同じ `data` の形にする。**
/// 呼び出し側が答えたいのは「profile を指定したのに効かなかった項目はどれか」
/// であり、押しのけた主が指定だったか綴った名前だったかで分岐を増やす理由は
/// 無い（その違いは `message` と `hint` が言う）。
fn overridden_by_extension(
    profile: &profile::Profile,
    path: &Path,
    wanted: OutputFormat,
    used: OutputFormat,
) -> Option<Warning> {
    let message = format!(
        "--profile {} は --format {} を求めましたが、出力先 {} の拡張子が示す {} で書きます",
        profile.name,
        wanted.as_str(),
        path.display(),
        used.as_str()
    );
    let hint = format!(
        "profile の形式で書くなら出力先の拡張子を .{} にしてください\
         （拡張子と中身が食い違うファイルを作らないため、拡張子は形式の明示指定として扱います）",
        wanted.as_str()
    );
    overridden_with(
        "format",
        json!(wanted.as_str()),
        json!(used.as_str()),
        message,
        hint,
    )
}

/// profile の占有率を batch の `set` が押しのけたことを報せる。
///
/// **`data` の形は他の `PROFILE_OVERRIDDEN` と同じ**（`key` / `profile` /
/// `used`）で、押しのけた主が `set` であることは `by` が言う。code を分けない
/// のは、受け手が答えたい問い——「profile を指定したのに効かなかった項目は
/// どれか」——が 1 つも変わらないためである。
///
/// **`overridden_with` の「同じ値なら黙る」は通さない。** `set` が実際に
/// 効かせるのは点ごとの `f_i` で、T が偶然 profile の値と一致しても、
/// 効く値は点ごとに違う。黙ると「規格の占有率で揃えたはず」が成果物を並べて
/// 見るまで分からない。`used` に入れるのは T（セット全体の目標）で、
/// **その点で実際に効いた値は `canvas.fill_ratio` のほう**が返す。
fn overridden_by_set(profile: &profile::Profile, set: SetPlacement, wanted: f64) -> Warning {
    Warning::new(
        WarningCode::ProfileOverridden,
        format!(
            "--profile {} は --fill-ratio {} を求めましたが、set の目標 {} が効きます\
             （実際の占有率は点ごとに決まり、canvas.fill_ratio が返します）",
            profile.name,
            round4(wanted),
            round4(set.target)
        ),
    )
    .with_hint(format!(
        "profile の占有率で書くなら spec の set を外してください\
         （規格の条件と出典は kiri schema の profiles[] にあります）。\
         set は全点を 1 つの目標へ揃えるものなので、規格の占有率とは両立しません。\
         いま効いているのは align={} の目標 {}",
        set.align.as_str(),
        round4(set.target)
    ))
    .with_data("key", "fill_ratio")
    .with_data("profile", round4(wanted))
    .with_data("used", round4(set.target))
    .with_data("by", "set")
    .with_data("align", set.align.as_str())
}

/// 上書き 1 件を警告へ組む。**「同じ値なら黙る」規則はここ 1 箇所にしか無い。**
///
/// `data` の形（`key` / `profile` / `used`）もここが決める。押しのけた主ごとに
/// 組み立てを分けると、片方にだけキーを足したときに受け手が両方を読める分岐を
/// 書かされる。
fn overridden_with(
    key: &str,
    wanted: Value,
    used: Value,
    message: String,
    hint: String,
) -> Option<Warning> {
    if wanted == used {
        return None;
    }
    Some(
        Warning::new(WarningCode::ProfileOverridden, message)
            .with_hint(hint)
            .with_data("key", key)
            .with_data("profile", wanted)
            .with_data("used", used),
    )
}

/// 値を人間向けの 1 行へ綴る。
///
/// **文字列の引用符を外すだけ。** `Value` の `Display` は `"jpeg"` と綴るので、
/// そのまま文へ埋めると `--format "jpeg" を求めました` になり、利用者が
/// **引用符ごと書き写せる指定だと読む**。`data` の側は JSON のまま返るので、
/// 機械可読な値はそちらが持つ。
fn spell(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
