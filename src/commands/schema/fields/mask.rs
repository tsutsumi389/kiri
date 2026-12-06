//! 切り抜いたマスクと素材の測り（`mask.*` / `quality.*` / `constraints.*` / `compliance.*`）。

use crate::cutout::{MAX_FOREGROUND_RATIO, MIN_FOREGROUND_RATIO, diagnostics};
use crate::report::{FieldEntry, FieldThreshold};
use crate::warning::WarningCode;

/// マスク・画質・空間の指示・規格適合の値。
pub(super) fn entries() -> Vec<FieldEntry> {
    let both = || vec!["info", "cutout"];
    vec![
        FieldEntry {
            path: "mask.foreground_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![
                FieldThreshold {
                    code: WarningCode::ForegroundTooSmall,
                    operator: "lt",
                    threshold: MIN_FOREGROUND_RATIO,
                },
                FieldThreshold {
                    code: WarningCode::ForegroundTooLarge,
                    operator: "gt",
                    threshold: MAX_FOREGROUND_RATIO,
                },
            ],
            gates: None,
            summary: "前景が画像全体に占める割合",
            notes: Some(
                "どれだけ残ったかしか言わず、その輪郭が妥当かは何も語らない。妥当さは \
                 mask.separability が言う",
            ),
        },
        FieldEntry {
            path: "mask.separability",
            appears_in: vec!["cutout"],
            unit: "delta_e",
            nullable: true,
            null_means: Some("測れる境界が無かった。0（色差が無い）ではない"),
            warns: vec![],
            gates: None,
            summary: "切り抜き境界の内側で測った、商品と**効いたモデルの背景**との色差の中位値",
            notes: Some(
                "background.residual.p50 を下回ると NOT_SEPARABLE が出る。固定のしきい値ではなく\
                 画像ごとの値と比べるので、ここには threshold を載せられない。**分子と分母は\
                 同じモデルで測る**——model が field ならここも場に対する色差で、比べる相手も\
                 場に対する分布である（model が flat ならどちらも 1 色に対する値になる）",
            ),
        },
        FieldEntry {
            path: "mask.halo_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: true,
            null_means: Some("測る境界が無かった。0（縁が残っていない）ではない"),
            warns: vec![FieldThreshold {
                code: WarningCode::HaloRemains,
                operator: "gt",
                threshold: diagnostics::HALO_WARN,
            }],
            gates: None,
            summary: "境界近傍で不透明なのに、元の色が局所背景と見分けがつかない画素の割合",
            notes: Some(
                "白い下地では見えず、黒や色付きの下地に載せて初めて輪郭の光として現れる。\
                 参照にする局所背景は背景モデルと矛盾しないものだけから採る——\
                 輪郭の色差が tolerance を下回る素材ではフィルが商品の外縁を食い、\
                 その跡を参照にすると残った商品が「背景色のまま」と数えられる。\
                 **警告が出たときは data.regions が場所を言う。** 同じ指標を格子セル\
                 （長辺 1000px 換算で 64px）ごとに測り直し、しきい値を越えたセルを束ねた\
                 区間を悪い順に最大 5 個、bbox（applied_bbox と同じ入力の画素）・\
                 normalized_bbox（--bbox <値> --normalized へそのまま渡せる）・score\
                 （その区間での同じ指標の値）で返す。警告が出なければ regions も出ない",
            ),
        },
        FieldEntry {
            path: "mask.edge_width",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: true,
            null_means: Some("遷移を 1 本も追えなかった。0（幅が無い）ではない"),
            warns: vec![],
            gates: None,
            summary: "境界法線方向にアルファが 0.9 から 0.1 へ落ちるまでの幅の中位値",
            notes: Some(
                "1〜3 なら鮮鋭。大きい値がそのまま欠陥ではなく、8px かけて溶ける素材では 6.5 が\
                 正解である。鮮鋭なはずの輪郭で 6 を超えたらぼやけていると読む",
            ),
        },
        FieldEntry {
            path: "mask.contour_roughness",
            appears_in: vec!["cutout"],
            unit: "px_at_1000",
            nullable: true,
            null_means: Some("測れる輪郭が無かった。0（完全に滑らか）ではない"),
            warns: vec![FieldThreshold {
                code: WarningCode::ContourRough,
                operator: "gt",
                threshold: diagnostics::CONTOUR_ROUGH_WARN,
            }],
            gates: None,
            summary: "二値輪郭が、それを滑らかにした参照輪郭からどれだけ離れているかの平均",
            notes: Some(
                "長辺 1000px へ縮めたときの px で報告する。納品先がその寸法だからで、20MP の \
                 1px は縮めると 0.18px になって見えない。参照は自分自身を σ = 2px（換算）で\
                 ぼかして 0.5 で再二値化したもので、距離は 1px 刻みのチャンファー。画素ごとの\
                 距離は平滑化が届く距離（箱ぼかし 3 回ぶんの 3r、換算 6px 相当）で頭打ちに\
                 してから平均するので、値の上限もそこで決まる。幅 3px 級の細部（ストラップ、\
                 ひも）は平滑化参照から消えるため、粗さとして数える側に入る。\
                 **この値は蛇行だけを見る。** 輪郭が滑らかなまま違う場所にある切り抜き\
                 （実写の照明勾配 + 既定値で、輪郭が真の位置から 59.7px ずれているのに \
                 0.19）はここには出ない。それを捕まえるのは BBOX_RECOMMENDED / \
                 RIM_CONTAMINATED / HALO_REMAINS で、両方を見ること。\
                 **警告が出たときは data.regions が場所を言う。** 同じ指標を格子セル\
                 （長辺 1000px 換算で 64px）ごとに測り直し、しきい値を越えたセルを束ねた\
                 区間を悪い順に最大 5 個、bbox（applied_bbox と同じ入力の画素）・\
                 normalized_bbox（--bbox <値> --normalized へそのまま渡せる）・score\
                 （その区間での同じ指標の値）で返す。警告が出なければ regions も出ない。\
                 **警告が出たときは data.parts が内訳も言う。** 輪郭画素を主輪郭と細部\
                 （面積が長辺 1000px 換算で 289px² に満たない島と、外周に届かない同じ\
                 大きさの穴の縁）に分け、outline（主輪郭だけの粗さ）・detail（細部だけの\
                 粗さ）・detail_share（輪郭画素のうち細部の割合）で返す。\
                 contour_roughness = outline × (1 − detail_share) + detail × detail_share。\
                 outline がしきい値以下なら、値を持ち上げているのは縁に散った粒であって、\
                 輪郭そのものは滑らかである。該当する画素が無い側は null、マスクが\
                 細かく砕けているか画像がごく小さくて分けられなければ parts ごと null。\
                 **細部は --cleanup では消えない**——島は半透明の画素で商品とつながって\
                 いて掃除からは商品の一部に見え、穴は掃除の対象ではない。だから内訳に \
                 hint は付かない",
            ),
        },
        FieldEntry {
            path: "mask.rim_contamination",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: true,
            null_means: Some(
                "帯が無かったか、帯の半分以上で判定できなかった。0（汚染が無い）ではない",
            ),
            warns: vec![FieldThreshold {
                code: WarningCode::RimContaminated,
                operator: "gt",
                threshold: diagnostics::RIM_CONTAMINATION_WARN,
            }],
            gates: None,
            summary: "境界の内側の帯で、元の色が局所前景より局所背景に近い画素の割合",
            notes: Some(
                "halo_ratio が見落とすものを見る。あちらは「局所背景と ΔE≤3」という絶対的な\
                 基準なので、繊維のばらつきが ΔE 5〜10 ある不織布では張り付いた繊維が数から\
                 漏れる。こちらは線形 RGB で、局所前景・局所背景それぞれの散らばり（σ）で\
                 正規化した距離を比べるので、背景のばらつきが大きくても「その色は背景\
                 テクスチャの範囲内か」を問える。分母は判定できた画素である——2 つの分布が\
                 散らばりの中で重なる画素（淡色商品 × 白背景）は判定しないので、帯の\
                 半分以上が判定できなければ値ではなく null を返す。マスクが背景を大きく\
                 飲み込んでいるときは局所前景そのものが背景になるので、値は正解より小さく\
                 出る（BBOX_RECOMMENDED や HALO_REMAINS が同時に出ていたらそちらを先に読む）。\
                 **警告が出たときは data.regions が場所を言う。** 同じ指標を格子セル\
                 （長辺 1000px 換算で 64px）ごとに測り直し、しきい値を越えたセルを束ねた\
                 区間を悪い順に最大 5 個、bbox（applied_bbox と同じ入力の画素）・\
                 normalized_bbox（--bbox <値> --normalized へそのまま渡せる）・score\
                 （その区間での同じ指標の値）で返す。警告が出なければ regions も出ない",
            ),
        },
        FieldEntry {
            path: "quality.measured_on",
            appears_in: both(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "素材の出来を測った商品の領域をどこから取ったか（mask / subject / image）",
            notes: Some(
                "cutout は最終マスクの前景（mask.* と同じマスク）、info は subject の矩形\
                 （confidence が high のとき）か画像全体（image）。kiri lint も同じ測り方で\
                 警告だけを出し（アルファがあれば alpha、無ければ image）、passed には入れない\
                 ——規格の合否と素材の出来は別物である。**quality.* は素材（入力の画素）\
                 そのものの出来で、切り方では動かない。** 直す手は kiri の外（撮り直し・\
                 元ファイル）にあるので、--fail-on default にも --optimize の門にも入らない。\
                 見たいときは --fail-on blurred_share>0.25 のように明示する",
            ),
        },
        FieldEntry {
            path: "quality.edge_count",
            appears_in: both(),
            unit: "count",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "立ち上がり幅を測ったエッジの本数",
            notes: Some(
                "段差が輝度 40 以上あるエッジだけを数える。0 なら edge_spread と blurred_share \
                 は null で、ぼけの警告は出ない（模様の無い白い商品が白い背景に載っていると\
                 ここが 0 になる。測れないことを合格と混ぜない）",
            ),
        },
        FieldEntry {
            path: "quality.edge_spread",
            appears_in: both(),
            unit: "px_at_1000",
            nullable: true,
            null_means: Some("測れるエッジが 1 本も無かった。0（鋭い）ではない"),
            warns: vec![],
            gates: None,
            summary: "商品の強いエッジの 10–90% の立ち上がり幅の中位値（cutout は前景の内側のエッジだけ）",
            notes: Some(
                "長辺 1000px へ縮めたときの px。鮮明な実写で 0.8 前後、σ 1px（長辺 1000px \
                 換算）のガウスぼかしで 2.5 前後になる。**分散や勾配の強さではなく幅を測る**\
                 ——模様の無い商品は鮮明でも勾配が小さい。全体の中位値なので、商品の一部だけが\
                 ぼけている（被写界深度）ときはここは小さいままで、blurred_share と \
                 SOURCE_BLURRY の data.regions が言う。**cutout と lint（アルファ）は輪郭そのものを\
                 数えない**——前景の縁から測った面で 4px 内側のエッジだけを数える。輪郭の外側の\
                 半分は背景で、背景だけがぼけた素材で輪郭が広がって見えるため。info の矩形と\
                 画像全体は輪郭も背景も数える",
            ),
        },
        FieldEntry {
            path: "quality.edge_spread_px",
            appears_in: both(),
            unit: "px",
            nullable: true,
            null_means: Some("測れるエッジが 1 本も無かった"),
            warns: vec![],
            gates: None,
            summary: "edge_spread と同じ中位値を素材の px で",
            notes: Some(
                "大きな素材は整数倍の箱で長辺 1500〜3000px へ縮めてから測るので、鮮明な\
                 素材でも 1.5 × 縮めた倍率 px ほどになる（24.5MP で 4〜5px）。撮り直しの\
                 判断には、どれだけ縮めれば気にならなくなるかが要るので両方を返す",
            ),
        },
        FieldEntry {
            path: "quality.blurred_share",
            appears_in: both(),
            unit: "ratio",
            nullable: true,
            null_means: Some(
                "エッジを 16 本以上持つセルが 4 つに満たなかった。0（ぼけていない）ではない",
            ),
            warns: vec![FieldThreshold {
                code: WarningCode::SourceBlurry,
                operator: "gt",
                threshold: crate::quality::BLURRED_SHARE_WARN,
            }],
            gates: None,
            summary: "商品の領域のセルのうち、ぼけているセルの割合",
            notes: Some(
                "セルは長辺 1000px 換算で 64px の格子（mask.* の data.regions と同じ）。\
                 エッジを 16 本以上持つセルだけを数え、そのうち半分を超えるエッジが\
                 「長辺 1000px 換算で 2px を超え、かつ測った面（素材を整数倍で縮めた面）で\
                 3.5px を超える」幅を持つ\
                 セルをぼけていると呼ぶ。後ろの条件は小さい素材を守る——縮めただけの鮮明な\
                 素材も、スマートフォンの写真を拡大縮小せずに切り出した素材（画素の単位で\
                 2.5〜3px ある）も、換算の幅は大きく出る。**SOURCE_BLURRY が出たときは \
                 data.regions が場所を言う**——ぼけているセルを束ねた区間を悪い順に最大 \
                 5 個、bbox・normalized_bbox・score（区間の中でぼけているエッジの割合）・\
                 edge_spread / edge_spread_px（区間の中の幅の中位値）で返す",
            ),
        },
        FieldEntry {
            path: "quality.effective_long_side",
            appears_in: both(),
            unit: "px",
            nullable: true,
            null_means: Some(
                "スペクトルを測るタイルが取れなかった（エッジが無いか、64px に満たない画像）",
            ),
            warns: vec![],
            gates: None,
            summary: "中身の細かさから見た実効の長辺。原寸のタイルのパワースペクトルが低域から \
                      25dB 落ちる周波数から推定する",
            notes: Some(
                "SOURCE_LOW_EFFECTIVE_RESOLUTION は effective_ratio が 0.75 を下回り、\
                 ここが 1500 を下回り、high_band_db が -40 を下回るときに出る（SOURCE_BLURRY が\
                 出ていれば出さない——ボケも高域を消すので、同じ原因を 2 つの code で言わない）。\
                 **スマートフォンの写真は画素数より小さく出る**（実写の原寸と切り出しで\
                 0.52〜0.62）ので、比だけでは拡大と分けられない。拡大の推定は甘い側に出る\
                 （2 倍に拡大した素材で 0.44〜0.59）",
            ),
        },
        FieldEntry {
            path: "quality.effective_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: true,
            null_means: Some("スペクトルを測るタイルが取れなかった"),
            warns: vec![],
            gates: None,
            summary: "effective_long_side / 実際の長辺",
            notes: Some(
                "SOURCE_LOW_EFFECTIVE_RESOLUTION は複合条件なので warns に載せない——ここが 0.75 を\
                 下回り、effective_long_side が 1500 を下回り、high_band_db が -40 を下回り、\
                 SOURCE_BLURRY が出ていないときに出る（high_band_db の notes）",
            ),
        },
        FieldEntry {
            path: "quality.high_band_db",
            appears_in: both(),
            unit: "db",
            nullable: true,
            null_means: Some("スペクトルを測るタイルが取れなかった"),
            warns: vec![],
            gates: None,
            summary: "スペクトルのナイキストの 3/4 より上の平均の強さ（低域に対する dB）。拡大の痕跡",
            notes: Some(
                "補間で拡大した素材は、元の画素のナイキストより上が空になるのでここが下がる\
                 （実写は -16〜-36、拡大した版は -43〜-49）。SOURCE_LOW_EFFECTIVE_RESOLUTION には\
                 ここが -40 を下回ることが要る——effective_ratio だけでは、画素の単位で柔らかい\
                 スマートフォンの写真（0.52〜0.62）と 2 倍の拡大（0.44〜0.59）を分けられない。\
                 拡大した後に JPEG で保存し直した素材は圧縮の雑音が高域を埋めるので、多くは\
                 見逃す",
            ),
        },
        FieldEntry {
            path: "quality.jpeg_blocking",
            appears_in: both(),
            unit: "factor",
            nullable: true,
            null_means: Some(
                "平らな所が無かった（どの位置も隣の段差が輝度 2 を超える）か、完全に平らな画像",
            ),
            warns: vec![],
            gates: None,
            summary: "JPEG の 8x8 格子の境の段差 / 格子の中の段差（平らな所だけ、画像全体で）",
            notes: Some(
                "格子の位置は横と縦で別々に、8 通りのずれから探す（EXIF の向きや切り詰めで\
                 ずれる）。JPEG でない画像は 1 前後、品質 90〜95 の JPEG で 1.4〜1.6、\
                 品質 75 で 1.9〜2.5。形式では分岐しない（PNG でも JPEG を経ていれば出る）。\
                 SOURCE_JPEG_BLOCKING は複合条件なので warns に載せない——ここが 1.75 を\
                 超え、かつ jpeg_blocking_step が 1.0 以上あるときに出る",
            ),
        },
        FieldEntry {
            path: "quality.jpeg_blocking_step",
            appears_in: both(),
            unit: "luma",
            nullable: true,
            null_means: Some("jpeg_blocking が測れなかった"),
            warns: vec![],
            gates: None,
            summary: "格子の境の段差の平均 − 格子の中の段差の平均（輝度 0〜255）",
            notes: Some(
                "比だけでは、完全に平らな合成画像で輝度 0.2 の段差が 10 倍に見える。見えるのは\
                 段差そのものなので、SOURCE_JPEG_BLOCKING にはこれが 1.0 以上あることも要る\
                 （実写の JPEG 品質 75 で 1.2〜2.2、品質 90〜95 で 0.7〜1.1）",
            ),
        },
        FieldEntry {
            path: "quality.output_scale",
            appears_in: vec!["cutout"],
            unit: "factor",
            nullable: true,
            null_means: Some("キャンバスを使わなかった（キーごと現れない）"),
            warns: vec![],
            gates: None,
            summary: "キャンバスへ置いた中身の、実効解像度に対する倍率（canvas.scale / effective_ratio）",
            notes: Some(
                "--canvas か --profile でキャンバスへ置いたときだけ出る。canvas.scale は画素の\
                 倍率で、拡大済みの素材を縮めて置いても、中身はここが言う倍率で引き伸ばされて\
                 いる。OUTPUT_UPSCALED は複合条件なので warns に載せない——ここが 1.5 を\
                 超え、canvas.scale が 1 以下（CANVAS_UPSCALED が出ていない）で、素材が拡大済み\
                 （SOURCE_LOW_EFFECTIVE_RESOLUTION と同じ条件）のときだけ出る。加工していない\
                 実写はここが 1.5 を超えても出ない（中身が画素数ほど細かくないのは写真の性質で、\
                 それより細かい素材は無い）",
            ),
        },
        FieldEntry {
            path: "constraints.sources",
            appears_in: vec!["cutout"],
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "画素を 1 つ以上塗った入口の名前（trimap / alpha_trimap / fg_mask / bg_mask / \
                      fg_polygon / bg_polygon / fg_seed）",
            notes: Some(
                "渡した入口のうち 1 画素以上塗ったものだけが並ぶ。渡したのにここへ無ければ、\
                 その指示は空だった（空のマスク、画像の外だけを指す多角形）——そのときは \
                 CONSTRAINT_EMPTY が data.source にその名前を載せて出る。--bbox はここに\
                 入らない（settings と applied_bbox が言う）",
            ),
        },
        FieldEntry {
            path: "constraints.fg_pixels",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "確定前景として指示された画素数",
            notes: Some(
                "比率（constraints.fg_ratio）は小数第 4 位までなので、20MP の数百画素は 0.0 に\
                 落ちる。sources に名前があるのに比率が 0.0 のときは、こちらを読む",
            ),
        },
        FieldEntry {
            path: "constraints.bg_pixels",
            appears_in: vec!["cutout"],
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "確定背景として指示された画素数",
            notes: Some("constraints.fg_pixels と同じ理由で持つ"),
        },
        FieldEntry {
            path: "constraints.fg_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "確定前景として指示された画素が、画像に占める割合",
            notes: Some(
                "空間的な指示（--trimap / --alpha-trimap / --fg-mask / --bg-mask / --fg-polygon / \
                 --bg-polygon / --fg-seed）を渡したときだけ現れる。渡していなければ constraints ごと無い。\
                 --bbox はここに入らない（settings と applied_bbox が言う）",
            ),
        },
        FieldEntry {
            path: "constraints.bg_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "確定背景として指示された画素が、画像に占める割合",
            notes: Some(
                "指示があったときだけ現れる。確定背景はフィルの種にもなるので、商品に囲まれて\
                 外周から届かない背景もここで消える",
            ),
        },
        FieldEntry {
            path: "constraints.unknown_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "どちらも指示されていない画素の割合。色と連結性で決まる領域",
            notes: Some(
                "指示があったときだけ現れる。トライマップの不明帯（輝度 64-191）はここに入る。\
                 3 つの比率の和は 1 になる",
            ),
        },
        FieldEntry {
            path: "compliance.fail_on",
            appears_in: vec!["cutout"],
            unit: "text",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "利用者が書いた --fail-on の文字列そのまま",
            notes: Some(
                "**何を頼んだかが結果だけで分かる。** 書式は default / <指標><演算子><値> / \
                 真偽の指標（裸のトークン）をカンマで並べたもので、綴りは \
                 kiri cutout --help の --fail-on が配る。解かずにそのまま返すので、\
                 空白の入れ方も書いたとおりである",
            ),
        },
        FieldEntry {
            path: "compliance.passed",
            appears_in: vec!["cutout"],
            unit: "bool",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--fail-on の条件をすべて満たしたか",
            notes: Some(
                "--fail-on を渡したときだけブロックごと現れる。false なら終了コードは 5 で、\
                 **結果 JSON は通常どおり全部返る**（処理は成功していて成果物もある）。\
                 checks[] に fail も unmeasurable も 1 つも無いことが true の条件で、\
                 **測れなかった指標は合格にしない**——separability の null は「前景が無い」、\
                 halo_ratio の null は「測る境界が無い」で、どちらも黙って通してよい状態ではない",
            ),
        },
        FieldEntry {
            path: "compliance.code",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: true,
            null_means: Some("合格した（passed が true）"),
            warns: vec![],
            gates: None,
            summary: "不合格のときだけ名乗る code。QUALITY_GATE_FAILED になる",
            notes: Some(
                "**exit 5 は errors[] を返さない**（成果物があるので結果 JSON を通常どおり\
                 返す）ので、errors[] が配る語彙と結果を突き合わせられる場所がここ以外に無い。\
                 exit 5 を見てここを引けば、他の失敗とまったく同じ形で分岐できる。\
                 どの条件で落ちたかは checks[].code のほうが言う——**別の値である**",
            ),
        },
        FieldEntry {
            path: "compliance.checks",
            appears_in: vec!["cutout"],
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "評価した条件の内訳。{name, status, operator, threshold, actual, code}",
            notes: Some(
                "**見たものを全部載せる**（pass も）。落ちたものだけだと「見た上で通った」と\
                 「そもそも見ていない」が区別できない。name は mask.* か quality.* のキーそのままで、\
                 actual はその値と同じ数である。operator の綴りは fields[].warns[].operator と\
                 同じ（lt / lte / gt / gte）。真偽の指標は裸のトークンで書くので（touches_edge）、\
                 operator も threshold も null になる。固定のしきい値を持たない条件\
                 （NOT_SEPARABLE は画像ごとの background.residual.p50 と比べ、外周接触の 2 つは\
                 複合条件）でも同じく null。**並びは決定的**で、指定の順には依らない。\
                 **name は一意ではない。** default は指標ではなく code ごとに 1 行出すので、\
                 foreground_ratio が 2 行、touches_edge が 2 行並ぶ——name で畳むと片方が黙って\
                 消える。**一意なのは code のほう**である。\
                 **default の status は actual から出ていない。** 合否は実際に出た警告\
                 （生値で判定）から取り、actual は報告値（小数第 4 位で丸めた mask.* の値）\
                 なので、4 桁目で両者がずれうる（生の halo_ratio が 0.10003 なら \
                 status=fail / threshold=0.1 / actual=0.1 という行が出る）。明示のしきい値には\
                 このずれが無い。加えて外周接触の 2 つは片方しか警告が出ないので、\
                 actual=true なのに status=pass の行（もう片方の code）が並びうる",
            ),
        },
        FieldEntry {
            path: "compliance.checks[].status",
            appears_in: vec!["cutout"],
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "pass / fail / unmeasurable のいずれか",
            notes: Some(
                "unmeasurable は「測れなかった」で、**合格ではない**。fail（しきい値に触れた）\
                 とは別の事実なので名前を分けてある——次の一手が違う（前者は素材か指示を、\
                 後者はしきい値か設定を見る）",
            ),
        },
    ]
}

/// `mask.touches_edge`。**`set.*` と `results[].*` の後ろに置く**——並びは
/// `kiri schema` の出力の並びそのものなので、分けたときに動かさない。
pub(super) fn touches_edge() -> Vec<FieldEntry> {
    vec![FieldEntry {
        path: "mask.touches_edge",
        appears_in: vec!["cutout"],
        unit: "bool",
        nullable: false,
        null_means: None,
        warns: vec![],
        gates: None,
        summary: "前景が画像の外周に接しているか",
        notes: Some(
            "true でも商品の見切れとは限らない。背景側が前景として残ったまま端に達した\
                 場合も true になる。bbox 未指定で背景が不均一、主体が high なら \
                 BBOX_RECOMMENDED（bbox 一つで解ける）、それ以外は SUBJECT_TOUCHES_EDGE\
                 （撮り直すしかない）に分かれる",
        ),
    }]
}
