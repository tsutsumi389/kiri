//! `batch` の根に付く値（`set.*` / `results[].*`）。

use crate::color::match_color;
use crate::report::{FieldEntry, FieldThreshold};
use crate::warning::WarningCode;

/// セット内の統一（`set.*`）と項目ごとの結果（`results[].*`）の値。
pub(super) fn entries() -> Vec<FieldEntry> {
    vec![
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
    ]
}
