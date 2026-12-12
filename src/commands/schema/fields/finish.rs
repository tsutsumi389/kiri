//! 切り抜きの仕上げと書き出し（`shadow.*` / `outputs.*` / `color.*` / `rotate.*` / `reflect.*`）。

use crate::report::FieldEntry;

/// 影・反射・回転・色の正規化と、書き出した成果の値。
pub(super) fn entries() -> Vec<FieldEntry> {
    vec![
        FieldEntry {
            path: "shadow.offset",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "影を実際にずらした量 [dx, dy]",
            notes: Some(
                "**指定値ではない。** --shadow-offset は長辺 1000px 換算で、基準は最終画像の長辺\
                 （--canvas があればキャンバスの長辺、無ければ --rotate まで済ませた画像の長辺。\
                 --rotate を渡さなければ元画像の長辺と同じ）である。24.5MP の素材に既定の \
                 0,12 を渡すと 0,69 になる。負値は上・左へ出したことを意味する",
            ),
        },
        FieldEntry {
            path: "outputs[].path",
            appears_in: vec!["convert", "resize", "rotate", "crop", "cutout"],
            unit: "path",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "この派生を書き出した先（--dry-run ならファイルは無い）",
            notes: Some(
                "**outputs[] は派生ごとに 1 要素である**（schema_version 2）。--derive / \
                 --sizes / --formats / --naming のどれも渡さない実行では 1 要素で、値は \
                 --output そのものになる。順序は指定した順で、--sizes と --formats を\
                 併せたときは size が外・format が内の直積になる（--naming の {index} と\
                 同じ番号）。\
                 **派生ごとに出うる警告は、どれも data.output で「どの出力の話か」を名乗る**\
                 ——ALPHA_FLATTENED / QUALITY_REDUCED / MAX_BYTES_UNREACHABLE / \
                 ICC_NOT_EMBEDDED / UPSCALED / DRY_RUN_OUTPUT_EXISTS の 6 つで、\
                 1 実行に複数回出うるので、どの出力の話かはその値で引く。\
                 値は outputs[].path か、--manifest のパスである——目録も\
                 上書きの規約に従うので、--dry-run で既にあれば \
                 DRY_RUN_OUTPUT_EXISTS がそのパスを名乗る。\
                 UPSCALED だけは data.output を持たないことがある。\
                 **持たないものは出どころが違う**——kiri resize --allow-upscale \
                 そのものの拡大は最終画像に起きたことで、派生ごとの事象ではない。\
                 派生のリサイズで出たものは持つので、data.output の有無が\
                 そのまま出どころの区別になる",
            ),
        },
        FieldEntry {
            path: "outputs[].role",
            appears_in: vec!["convert", "resize", "rotate", "crop", "cutout"],
            unit: "enum",
            nullable: true,
            null_means: Some("この派生に --derive の role を書かなかった（役目を付けていない）"),
            warns: vec![],
            gates: None,
            summary: "この派生の役目（--derive の role にそのまま書いた文字列）",
            notes: Some(
                "kiri は中身を解釈しない。配信側が outputs[] のどれを使うかを選ぶための札で、\
                 thumb / hero のような綴りを自由に置ける。--naming の {role} で\
                 ファイル名にも使える（役目を持たない派生があるのに書くと \
                 INVALID_NAMING_TEMPLATE で断る）。**キーは常に出す**ので、null は\
                 「役目を付けなかった」を意味し、キーが無ければ schema_version 1 の\
                 古い kiri で走ったことを意味する",
            ),
        },
        FieldEntry {
            path: "outputs[].icc",
            appears_in: vec!["convert", "resize", "rotate", "crop", "cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "出力が色空間をどう名乗っているか（embedded / nclx / none）",
            notes: Some(
                "**outputs[] は派生ごとに 1 要素である**（schema_version 2）。名乗りは形式で\
                 変わるので、AVIF と PNG を同時に書く実行ではここが要素ごとに違う。\
                 embedded は PNG の iCCP、JPEG の APP2、WebP の ICCP のどれかに sRGB の ICC を埋めた。nclx は AVIF で、\
                 ICC ではなく AV1 の色情報（BT.709 の原色と sRGB の転送特性）で sRGB を名乗る——\
                 colr ボックスは既定値と同じなので省かれ、コンテナには現れない。none は何も名乗って\
                 いない。--no-color-convert で画素を sRGB へ変換しなかったときだけこうなり、\
                 ICC_NOT_EMBEDDED が理由を言う（AVIF はそのときも nclx のまま）。--dry-run でも\
                 実際にエンコードした結果を言う",
            ),
        },
        FieldEntry {
            path: "outputs[].quality_used",
            appears_in: vec!["convert", "resize", "rotate", "crop", "cutout"],
            // 0-100 の品質は既存のどの綴りでもない。`ratio` と名乗ると 0.0-1.0 に
            // 読めてしまうので、`delta_e` / `px_at_1000` と同じく専用の綴りを置く
            unit: "quality",
            nullable: true,
            null_means: Some(
                "PNG と WebP（kiri は lossless のみ書く）は無損失で品質を持たない（--quality も --max-bytes も効かない）",
            ),
            // **しきい値では出ない警告なので warns には載せない。**
            // ここは「この値がいくつを超えたら鳴るか」を配る欄で、
            // QUALITY_REDUCED / MAX_BYTES_UNREACHABLE はどちらも
            // 「--max-bytes に収まったか」で決まる。notes で名指しする
            warns: vec![],
            gates: None,
            summary: "実際に使った品質（--quality の指定値、--max-bytes で落としたならその段）",
            notes: Some(
                "**outputs[] は派生ごとに 1 要素である**（schema_version 2）。--derive で\
                 派生ごとに quality / max_bytes を変えれば、ここも要素ごとに違う値になる。\
                 --max-bytes が無ければ --quality の指定値がそのまま出る。収まらなかったときは\
                 固定の梯子 85 / 75 / 65 / 55 / 45 / 35 / 25 のうち --quality より小さい段を\
                 上から試し、最初に収まった段がここに出て QUALITY_REDUCED が落とした事実を言う。\
                 **下限まで降りても届かなければ要求品質のものを書く**ので、ここは --quality の\
                 指定値に戻り、MAX_BYTES_UNREACHABLE が未達を言う（成果物は残り、終了コードも\
                 変わらない）。段は時刻にもタイムアウトにも依存しないので、同じ入力からは\
                 毎回同じ値が出る。--dry-run でも実際にエンコードした結果である",
            ),
        },
        FieldEntry {
            path: "outputs[].attempts",
            appears_in: vec!["convert", "resize", "rotate", "crop", "cutout"],
            unit: "count",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "この出力をエンコードした回数",
            notes: Some(
                "**outputs[] は派生ごとに 1 要素で、ここはその 1 本ぶんの回数である**\
                 （schema_version 2）。実行全体の費用を見るなら全要素の和を取ること。\
                 --max-bytes が無ければ必ず 1 である。探索が走ると、要求品質の 1 回に\
                 降りた段の数が積む（既定の --quality 90 なら降りる段は 85 から下の 7 つで\
                 最大 8 回。既定が梯子の最上段 85 より上にあるので、**これが上限でもある**\
                 ——--quality 100 でも 8 回を超えない）。PNG と WebP は品質を持たず\
                 段を降りないので --max-bytes を渡しても 1 のまま。**時間の見積もりに使える\
                 唯一の値**で、24.5MP の AVIF では 1 回あたり数秒かかる。\
                 --optimize と併せても掛け算にはならない——候補はマスクの指標で選ばれ、\
                 エンコードするのは決まった 1 枚だけなので、この回数は探索の後ろに 1 度だけ積む",
            ),
        },
        FieldEntry {
            path: "outputs[].source_rect",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "入力のどの矩形がこの出力に写ったか（[x1, y1, x2, y2]、両端を含む入力の画素）",
            notes: Some(
                "content_rect と組で読む。座標系は applied_bbox と警告の data.regions と同じ\
                 （EXIF の向きを適用した後、--rotate の前の入力画素）なので、regions の\
                 矩形を出力の上に描くのに使う。キャンバスが無ければ入力の全面、あれば\
                 キャンバスへ載せるために切り詰めた範囲で、派生のリサイズが cover で\
                 切り取った分はここも詰める。**--rotate で回した実行ではキーごと出ない**\
                 ——0 度以外の回転は矩形を矩形へ写さないので、2 つの矩形の組では言えない\
                 （回したことは rotate ブロックが言う）。--manifest の目録の outputs[] にも\
                 同じ値が載る（目録の要素は結果 JSON とまったく同じ）",
            ),
        },
        FieldEntry {
            path: "outputs[].content_rect",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "source_rect が写った出力の矩形（[x1, y1, x2, y2]、両端を含む出力の画素）",
            notes: Some(
                "写像は軸ごとの一様な拡縮で、入力の画素 x は出力の \
                 c.x1 + (x - s.x1) × (c.x2 - c.x1 + 1) / (s.x2 - s.x1 + 1) に来る\
                 （s が source_rect、c がこれ。y も同じ）。キャンバスでは canvas.offset から\
                 canvas.content の寸法の矩形で、派生のリサイズはその上に掛かる。端は外側へ\
                 丸めるので 1px 未満の食い違いはありうる。出ない条件は source_rect と同じ",
            ),
        },
        // `color` ブロックは `--white-balance` / `--exposure` のどちらかに
        // `auto` を渡した実行にしか現れない（`optimize` / `shadow` と同じ規約）。
        // **要求したモードもここが持つ**——`settings` へ足すと、正規化を
        // 使わない既定の実行の JSON にまで項目が増える
        FieldEntry {
            path: "color.white_balance",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "要求した白点の正し方（auto / off）",
            notes: Some(
                "**要求値であって効いた値ではない。** 効いたかどうかは status と gain が言う\
                 ——段ごとに落ちることがあるので（色かぶりは直ったが露出は断った、など）、\
                 auto を渡したことから当たったことは導けない。off でもこのブロックが出るのは、\
                 --exposure auto だけを渡した実行があるためである",
            ),
        },
        FieldEntry {
            path: "color.exposure",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "要求した露出の正し方（auto / off）",
            notes: Some("color.white_balance と同じ規約で、要求値である"),
        },
        FieldEntry {
            path: "color.status",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            // **warns には載せない。** `skipped` は「しきい値をまたいだ」結果では
            // なく 4 通りの理由（`data.reason`）の総称で、`threshold` に書く数が無い
            warns: vec![],
            gates: None,
            summary: "applied（画素が動いた） / no_change（すでに正しかった） / skipped（当てられなかった）",
            notes: Some(
                "**no_change と skipped は別である。** no_change は背景がすでに中性で狙いの\
                 明るさだったということで、直すものが無い（警告も出ない）。skipped は門が\
                 閉じたということで、WHITE_BALANCE_SKIPPED / EXPOSURE_SKIPPED が理由を言う。\
                 **片方の段だけが落ちた実行は applied である**——絵は変わっているので、\
                 落ちた段は警告のほうで読む",
            ),
        },
        FieldEntry {
            path: "color.source",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "白点をどこから測ったか（field / flat）",
            notes: Some(
                "field は照明場の格子セルの線形 RGB のチャンネル中央値、flat は外周の\
                 中央値 1 色。**background.model と食い違うことがある**（異常ではない）\
                 ——こちらは正規化**前**の画素から測った見立て、あちらは正規化**後**の\
                 画素から測り直した見立てで、--background-model auto の分岐は\
                 background.uniformity で決まる。対角ゲインは Lab 距離を変えるので、\
                 分岐の境目にいる素材では前後で裏返りうる。どちらのモデルが切り抜きに\
                 効いたかは background.model のほうが言う",
            ),
        },
        FieldEntry {
            path: "color.white_point",
            // 3 要素の数の並びに対して既存の語彙が持っているのは `list` である。
            // **`srgb` を新設しない**——この 1 項目のためだけに 3 つ目の新しい
            // 綴りを契約へ足すことになり、値の読み方は notes で足りる
            appears_in: vec!["cutout"],
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "推定した白点 [R, G, B]（sRGB 8bit。background.rgb と同じ形）",
            notes: Some(
                "**status が skipped でも入る。** 断った理由を数で言うためで、\
                 どんな色を白として測ったのかが分からないと次の一手が決まらない。\
                 当てた実行では、この色が (Y,Y,Y) の無彩色へ移る",
            ),
        },
        FieldEntry {
            path: "color.white_point_shift",
            appears_in: vec!["cutout"],
            unit: "delta_e",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "白点と同輝度の無彩色との ΔE76（当てる前）",
            notes: Some(
                "**中性度の門が見た数そのものである**（Lab の C* と同じ値になる——同輝度の\
                 無彩色は a*=b*=0 で L* が白点と一致するため）。これが上限を超えると\
                 WHITE_BALANCE_SKIPPED（reason=not_neutral）になる。小さいほど背景が\
                 もともと無彩色だったということで、0 に近ければ白点を当てても絵は変わらない",
            ),
        },
        FieldEntry {
            path: "color.gain",
            appears_in: vec!["cutout"],
            // **新しい unit である。** 線形 RGB へ掛ける倍率で、ratio（0-1 の
            // 割合）とも quality とも値域が違う。同じ綴りへ寄せると、受け手は
            // 「1.02」を割合として読んで 102% と解釈する
            unit: "gain",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に掛けた合成ゲイン [R, G, B]（線形）",
            notes: Some(
                "白点のゲインと露出のスカラーを掛け合わせた 1 つの対角ゲインである。\
                 当てなかったなら [1, 1, 1]。**3 つの積から露出が効いたかは読めない。**\
                 白点が保つのは輝度（係数つきの重み付き和）であって積ではないので、\
                 白点だけを当てた実行でも積は 1 から離れる。露出が効いたかは\
                 color.exposure_stops が 0 かどうかで見ること",
            ),
        },
        FieldEntry {
            path: "color.exposure_stops",
            appears_in: vec!["cutout"],
            // **新しい unit である。** 2 の対数なので、px でも ratio でもない。
            // 0 が「動かしていない」を意味する点も他の語彙と違う
            unit: "stops",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "露出で動かした段数（log2(k)）",
            notes: Some(
                "正なら明るくした、負なら暗くした。0 は「当てなかった」か「すでに狙いに\
                 乗っていた」のどちらかで、どちらかは EXPOSURE_SKIPPED が出ているかで分かる。\
                 **背景の明度が狙いより高い素材では負になる**——正規化は持ち上げるだけの\
                 段ではない",
            ),
        },
        FieldEntry {
            path: "color.clipped_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "正規化で新たに白へ飽和した（線形の 1.0 を超えた）画素の割合",
            notes: Some(
                "数えるのは**線形値が 1.0 を超えた**画素で、8bit へ丸めた結果が 255 になった\
                 画素とは厳密には一致しない（線形 0.9923 以上は丸めで 255 になる）。\
                 守りたいのは「情報が失われた量」で、超えた分は二度と戻らないのに対し、\
                 丸めで 255 に乗った画素は元の値をまだ保っている。\
                 **元から 255 だったチャンネルも数えない**——張り付きは元の露出の結果で、\
                 正規化の責任ではない（数えると白飛びした素材では門が常に閉じて色かぶりも\
                 直せなくなる）。これが予算を超えるゲインは当てずに WHITE_BALANCE_SKIPPED / \
                 EXPOSURE_SKIPPED（reason=would_clip）を返すので、**ここに出るのは予算内に\
                 収まった値だけ**である（断られた量は警告の data.clipped_ratio のほう）",
            ),
        },
        FieldEntry {
            path: "rotate.angle",
            // `kiri rotate` と `cutout --rotate` が同じブロックを返す。
            // 順序を固定したいなら後者を使う
            // （`docs/commands/05-5-finishing.md` の「切り抜いた後に回す」）
            appears_in: vec!["cutout", "rotate"],
            unit: "deg",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に適用した時計回りの角度",
            notes: Some(
                "**指定値ではない。** -90 と 270 と 630 は同じ操作なので [0, 360) へ正規化した\
                 値が入る。回らない指定（0 と 360）では rotate ブロックごと現れない——\
                 渡した値は settings.rotate のほうが常に持つ。cutout では mask / background / \
                 subject の座標は**回す前**のものである",
            ),
        },
        FieldEntry {
            path: "rotate.resampled",
            appears_in: vec!["cutout", "rotate"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "画素を補間し直したか",
            notes: Some(
                "90 度単位なら false で、色は 1 バイトも変わらない（入れ替えだけで回る）。\
                 true なら Catmull-Rom で引き直しており、四隅に透過の余白が出る",
            ),
        },
        FieldEntry {
            path: "shadow.blur",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "影に実際に掛けたぼかしの σ",
            notes: Some(
                "shadow.offset と同じく長辺 1000px 換算からの掛け戻し。0 ならぼかしていない。\
                 箱型フィルタ 3 回の近似なので、値をいくつにしても所要時間は変わらない",
            ),
        },
        FieldEntry {
            path: "shadow.bounds",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: true,
            null_means: Some("影が 1 画素も残らなかった。矩形が空（面積 0）ではない"),
            warns: vec![],
            gates: None,
            summary: "影のアルファが 0 より大きい画素の外接矩形 [x1, y1, x2, y2]",
            notes: Some(
                "商品ではなく影の占める範囲である。--shadow-opacity 0 や、ずらし量が画像より\
                 大きいときに null になる。どちらだったかは shadow.clipped が分ける\
                 （前者は false、後者は true）",
            ),
        },
        FieldEntry {
            path: "shadow.clipped",
            appears_in: vec!["cutout"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "影の一部が画像（またはキャンバス）の外にあるか",
            notes: Some(
                "**最終の影のアルファで決める。** ずらしただけで画像の外へ落ちた画素があるか、\
                 外周の 1 列・1 行に影が残っている（= その先へ続いていた）ときに true になる。\
                 ぼかしの台が縁を跨いだかどうかでは決めない——箱型の台は約 3σ あるので、\
                 裾が丸めで消えている場合まで true になってしまう。\
                 **shadow.bounds が null でも true になりうる**——ずらし量が画像より大きければ\
                 影は 1 画素も残らないが、それは「影を置かなかった」のではなく「全部はみ出した」\
                 である。--shadow-opacity 0 は影を置かない指定なので必ず false。\
                 true のときに影を収めたければ --canvas を広げるか、--shadow-offset / \
                 --shadow-blur を小さくする——**商品は影のために動かさない**ので、kiri が\
                 勝手に縮めることはない",
            ),
        },
        FieldEntry {
            path: "reflect.height",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "要求した反射の高さを実寸へ掛け戻した px",
            notes: Some(
                "**指定値でも、実際に敷いた行数でもない。** --reflect-height は長辺 1000px 換算で、\
                 基準は最終画像の長辺（--canvas があればキャンバスの長辺、無ければ --rotate まで\
                 済ませた画像の長辺）。ここに出るのはその掛け戻しである。\
                 **実際に占めた範囲は reflect.bounds で読むこと**——写せる行は商品のアルファの\
                 下端より上にある分しかなく、足元の数行は減衰が 8bit の丸めで 0 になるので、\
                 bounds の高さはこれより小さいのが普通である（収まりきらなければ \
                 reflect.clipped も true になる）",
            ),
        },
        FieldEntry {
            path: "reflect.gap",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "要求した隙間を実寸へ掛け戻した px",
            notes: Some(
                "reflect.height と同じく長辺 1000px 換算からの掛け戻し。0 なら商品の真下から\
                 続く。隙間が画像の外まで届けば反射は 1 画素も残らず、reflect.bounds が null で\
                 reflect.clipped が true になる",
            ),
        },
        FieldEntry {
            path: "reflect.opacity",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "商品に接する側（反射の 1 行目）の不透明度",
            notes: Some(
                "**反射の中で一様ではない。** ここに出るのは商品に接する側の濃さで、足元へ\
                 向かって 0 まで線形に薄まる（j 行目の係数は (height - j) / height）。0 は\
                 「反射を敷かない」指定なので、reflect.bounds は null で reflect.clipped は\
                 必ず false になる",
            ),
        },
        FieldEntry {
            path: "reflect.bounds",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: true,
            null_means: Some("反射が 1 画素も残らなかった。矩形が空（面積 0）ではない"),
            warns: vec![],
            gates: None,
            summary: "反射のアルファが 0 より大きい画素の外接矩形 [x1, y1, x2, y2]",
            notes: Some(
                "商品ではなく反射の占める範囲である。--reflect-opacity 0 / --reflect-height 0 や、\
                 隙間が画像より大きいときに null になる。どちらだったかは reflect.clipped が\
                 分ける（前者は false、後者は true）",
            ),
        },
        FieldEntry {
            path: "reflect.clipped",
            appears_in: vec!["cutout"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "反射の一部が画像（またはキャンバス）の外にあるか",
            notes: Some(
                "**最終の反射のアルファで決める**（shadow.clipped と同じ規約）。真になるのは \
                 (a) インクの出る行が画像の外へ落ちた、(b) 下端の行に反射が残っている\
                 （= その先へ続いていた）、(c) 左右の 1 列に反射が残っている、の 3 つ。\
                 **(c) は切られたことを意味しない。** 反射は横へ広がらないので、左右にインクが\
                 残るのは商品が画像の左右の縁に触れているという意味であり、1 画素も切られて\
                 いなくても true になる（--shadow の offset 0,0 とまったく同じ振る舞い）。\
                 縦に収まっているかを知りたければ reflect.bounds の y2 を画像の高さと\
                 突き合わせること。**reflect.bounds が null でも true になりうる**——隙間が\
                 画像より大きければ反射は 1 画素も残らないが、それは「敷かなかった」のではなく\
                 「全部はみ出した」である。--reflect-opacity 0 と --reflect-height 0 は敷かない\
                 指定なので必ず false。true のときに収めたければ --canvas を広げるか、\
                 --reflect-height / --reflect-gap を小さくする——**商品は反射のために動かさない**\
                 ので、kiri が勝手に縮めることはない",
            ),
        },
    ]
}
