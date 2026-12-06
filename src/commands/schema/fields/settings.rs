//! 切り抜きで効いた設定（`settings.*` / `optimize.*` / `edge_repair.*`）。

use crate::report::FieldEntry;

/// 効いた設定と、探索・解き直しの成果の値。
pub(super) fn entries() -> Vec<FieldEntry> {
    vec![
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
    ]
}
