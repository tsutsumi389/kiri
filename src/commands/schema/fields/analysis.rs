//! 背景・主体・モデルの見立て（`background.*` / `subject.*` / `segment.*`）。

use crate::cutout::{background, subject};
use crate::report::{FieldEntry, FieldGate, FieldThreshold};
use crate::warning::WarningCode;

/// `info` と `cutout` が返す見立ての値。
pub(super) fn entries() -> Vec<FieldEntry> {
    let both = || vec!["info", "cutout"];
    vec![
        FieldEntry {
            path: "background.uniformity",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![FieldThreshold {
                code: WarningCode::LowUniformity,
                operator: "lt",
                threshold: background::MIN_UNIFORMITY,
            }],
            gates: None,
            summary: "外周サンプルのうち、推定背景色から ΔE≤5 に収まる割合",
            notes: Some(
                "下回れば単色背景ではない。bbox で救えるかどうかは subject.confidence が言う",
            ),
        },
        FieldEntry {
            path: "background.perimeter_delta_e.p50",
            appears_in: both(),
            unit: "delta_e",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "外周が推定背景色からどれだけ離れているかの中位値",
            notes: Some(
                "背景を 1 色で表したときのばらつき。**主体検出のしきい値はここから導く**——\
                 info の NOT_SEPARABLE は subject.delta_e をこれと比べる。切り抜き後の \
                 mask.separability が比べる相手は background.residual.p50 のほうである\
                 （model が flat なら両者は同じ値になる）",
            ),
        },
        FieldEntry {
            path: "background.model",
            appears_in: both(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に効いた背景のモデル（flat / field）",
            notes: Some(
                "--background-model の既定は auto で、background.uniformity が下限を切ったときだけ \
                 field になる。auto の cutout が field を選んだときだけ BACKGROUND_FIELD_USED が \
                 1 行出る（--background-model で明示したときと info では出ない）——**直すものが\
                 あるという意味ではない**（既定で正しく動いた報告で、hint も付かない）。\
                 field を求めても、外周の帯のうち背景として使えた割合が下限を切れば flat へ落ち、\
                 そのときは BACKGROUND_FIELD_SKIPPED が出る（info でも出る）。\
                 info が返す値は「この画像なら cutout がどちらを使うか」の予告である",
            ),
        },
        FieldEntry {
            path: "background.field_range",
            appears_in: both(),
            unit: "delta_e",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "照明場が大域の 1 色からどれだけ離れているかの [最小, 最大] ΔE",
            notes: Some(
                "**場が何を吸ったか**を 1 行で言う。model が flat なら [0, 0]。大きいほど\
                 「単色では表せない照明が乗っていた」ことを意味するが、それ自体は欠陥ではない\
                 ——吸えていれば residual が小さくなる",
            ),
        },
        FieldEntry {
            path: "background.residual.p50",
            appears_in: both(),
            unit: "delta_e",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "外周が**場**からどれだけ離れているかの中位値",
            notes: Some(
                "perimeter_delta_e.p50（1 色に対する分布）との差がそのまま「場が吸った量」である。\
                 residual が小さいのに perimeter_delta_e が大きい画像は、単色でないのではなく\
                 **単色に照明が乗っている**ので、照明場モデルで救える。芯の許容量と \
                 NOT_SEPARABLE の判定はこちらから導く（model が flat なら定義から \
                 perimeter_delta_e と同じ値になる）。**主体検出だけは 1 色に対する分布から導く**\
                 ——--background-model を変えても subject の判定は動かない",
            ),
        },
        FieldEntry {
            path: "background.texture.p50",
            appears_in: both(),
            unit: "gradient",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "外周の帯で測った 1px あたりの輝度変化量の中位値",
            notes: Some(
                "settings.edge_threshold に達していれば、その背景は輪郭の堤防を張れない素材で、\
                 cutout はしきい値を自動で引き上げる（EDGE_THRESHOLD_RAISED）",
            ),
        },
        FieldEntry {
            path: "subject.area_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: Some(FieldGate {
                confidence: "high",
                operator: "gte",
                threshold: subject::MIN_AREA_RATIO,
            }),
            summary: "背景色から遠い画素の最大の塊が、画像に占める割合",
            notes: None,
        },
        FieldEntry {
            path: "subject.capture_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: Some(FieldGate {
                confidence: "high",
                operator: "gte",
                threshold: subject::MIN_CAPTURE_RATIO,
            }),
            summary: "しきい値を超えた画素のうち、最大の塊が占める割合",
            notes: Some("まとまっていれば商品、散っていれば背景の粗さである"),
        },
        FieldEntry {
            path: "subject.leftover_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: Some(FieldGate {
                confidence: "high",
                operator: "lt",
                threshold: subject::MAX_LEFTOVER_RATIO,
            }),
            summary: "提案した矩形の外に残った、背景とは言えない画素の最大の塊の割合",
            notes: Some("大きければ、その矩形は主体を取りこぼしている"),
        },
        FieldEntry {
            path: "subject.confidence",
            appears_in: both(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "主体の推定をどれだけ信用できるか（high / low）",
            notes: Some(
                "high のときだけ subject.normalized_bbox を根拠に動いてよい。low で bbox を\
                 渡すと、商品ですらない領域へ切り抜きを誘導する",
            ),
        },
        FieldEntry {
            path: "subject.normalized_bbox",
            appears_in: both(),
            unit: "normalized_bbox",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "主体の外接矩形を 0.0-1.0 で表したもの [x1, y1, x2, y2]",
            notes: Some("--bbox <値> --normalized へそのまま渡せる並びになっている"),
        },
        FieldEntry {
            path: "subject.candidates",
            appears_in: both(),
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "主体の候補。背景色から遠い画素の塊のうち画像の 1% 以上を、面積の大きい順に最大 8 個",
            notes: Some(
                "先頭は主体そのもの（subject.bbox と同じ矩形）。要素は bbox / normalized_bbox / \
                 area_ratio / delta_e / touches_edge で、confidence は持たない——どれが商品か、\
                 どれを残すかは利用者が決める。選んだ候補の normalized_bbox を --bbox <値> \
                 --normalized へ渡せば、その 1 つだけを切り抜ける。5% 以上の候補が 2 つ以上あり、\
                 合わせて閾値を越えた画素の 70% 以上を占めれば info が MULTIPLE_SUBJECTS を出す",
            ),
        },
        FieldEntry {
            path: "subject.level_rotation",
            appears_in: both(),
            unit: "deg",
            nullable: true,
            null_means: Some(
                "どの角度でも最小外接矩形の面積が変わらない形（円など）で、傾きを測れなかった。\
                 0（傾いていない）ではない",
            ),
            warns: vec![],
            gates: None,
            summary: "主体の最小外接矩形が軸に揃う回転角(度、時計回りが正、範囲は (-45, 45])",
            notes: Some(
                "cutout --rotate <値> や kiri rotate --angle <値> へそのまま渡せる。傾きそのもの\
                 （符号を反転して渡す値）ではないので、符号を考え直さないこと。**自動では\
                 適用しない**——傾きを直すかどうかは bbox と同じく構図の判断である。\
                 subject.confidence が high のときだけ根拠にしてよいのも bbox と同じ。\
                 **分解能は 0.1〜0.5 度**（主体は縮小版で測る）。小数第 4 位まで出るが、\
                 0.5 度を下回る差を有意と読まないこと——0 になるまで回し直すループは組めない",
            ),
        },
        FieldEntry {
            path: "subject.level_fill_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: true,
            null_means: Some(
                "level_rotation が null のときは同じく null。角度と同じ凸包から出る値なので、\
                 片方だけが埋まることは無い",
            ),
            warns: vec![],
            // **`gates` が語るのは `confidence` の条件だけ**（doc がそう定めて
            // いる）なので、ここには載せない。0.85 が決めるのは
            // 「`--rotate auto` が角度を採るか」であって信頼度ではなく、
            // 混ぜると受け手は「これを満たせば high になる」と読む。
            // しきい値は `notes` が綴り、機械可読な形では
            // `ROTATE_AUTO_SKIPPED` の `data.min_fill_ratio` が配る
            gates: None,
            summary: "主体の凸包が最小外接矩形をどれだけ埋めているか（1.0 で矩形そのもの）",
            notes: Some(
                "**level_rotation をどれだけ信用してよいかを言う値である。** 1.0 に近いほど、\
                 最小外接矩形がその形を実際に describe している。長方形は 1.0、角丸で 0.98、\
                 取っ手つきで 0.88 あたり、**円は π/4≈0.785 が上限**。cutout --rotate auto は\
                 これが 0.85 未満なら回さず、ROTATE_AUTO_SKIPPED の data.reason が \
                 not_rectangular を言う（data.level_fill_ratio と data.min_fill_ratio に\
                 測った値としきい値が入る）。**level_rotation を自分で読んで kiri rotate へ\
                 渡す経路でも、同じ値で同じ判断をすること**——円に取っ手が 1 本生えた形では\
                 最小外接矩形の位置が輪郭の量子化で決まり、水平に置いたフライパン（真値 0 度）に \
                 -21.7 度が high で返る",
            ),
        },
        FieldEntry {
            path: "subject.border",
            appears_in: both(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "主体の統計を測った外周の帯の幅",
            notes: Some(
                "既定では --border と同じ値。--border が短辺の 3% を超えたときだけ、ここが\
                 頭打ちになって食い違う。**--border は背景色の推定範囲を決める値であって、\
                 主体の較正のための値ではない**——帯を画像の半分まで広げると外周 ΔE の分布\
                 （主体を拾うしきい値そのもの）が商品自身に汚染され、救えない画像が high と\
                 名乗り始める。area_ratio / capture_ratio / leftover_ratio / delta_e と\
                 level_rotation はこの帯で測った値で、background.rgb（--border の帯で測る）\
                 とは別の背景色を基準にすることがある",
            ),
        },
        FieldEntry {
            path: "subject.source",
            appears_in: both(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "この矩形が何から出たか（colour / segment）",
            notes: Some(
                "既定は colour（背景色から遠い画素の最大の塊）。info --segment でモデルが走った\
                 ときだけ segment になる。**判定（area_ratio / capture_ratio / leftover_ratio と \
                 confidence）はどちらでも同じもの**を通るので、2 つの high は同じ意味を持つ。\
                 cutout の subject は --segment を渡しても colour のまま——あちらは\
                 「切り抜きとは別に、色で見たらどこが商品か」を言う参考値である",
            ),
        },
        FieldEntry {
            path: "segment.model",
            appears_in: both(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に走ったモデルの名前（isnet）",
            notes: Some(
                "**モデルが走ったときだけ segment ブロックごと現れる。** 走ったかどうかは \
                 settings.segment_ran が真偽で言う（--segment auto は色で解けると判断すれば\
                 走らない）。この build に segment 機能が無ければ --segment off 以外は \
                 SEGMENT_UNAVAILABLE で断られる",
            ),
        },
        FieldEntry {
            path: "segment.input_size",
            appears_in: both(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "モデルが受け取った正方形の一辺",
            notes: Some(
                "**利用者は選べない。** ISNet の ONNX は 1024 を graph に焼き込んでいるので、\
                 別の寸法を渡すとグラフの解析そのものが通らない。kiri model list の \
                 input_size が同じ値を返す",
            ),
        },
        FieldEntry {
            path: "segment.elapsed_ms",
            appears_in: both(),
            unit: "ms",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "モデルの読み込みから確率マップまでの時間",
            notes: Some(
                "結果全体の elapsed_ms の内数である。1024x1024 は M4 Pro で 1.3 秒前後\
                 （読み込み 0.1 秒 + 推論 1.2 秒）で、既定の切り抜きとは桁が違う",
            ),
        },
        FieldEntry {
            path: "segment.fg_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "モデルが確定前景として置いた画素の割合",
            notes: Some(
                "確率が 0.9 以上の領域を、長辺 1000px 換算で 8px 収縮したもの。**輪郭の\
                 位置はモデルが決めない**——確定領域のあいだの帯は今までどおり色と\
                 連結性とマッティングが決める。利用者の空間的な指示と重なれば\
                 指示のほうが勝つので、constraints.fg_ratio とは一致しないことがある",
            ),
        },
        FieldEntry {
            path: "segment.bg_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "モデルが確定背景として置いた画素の割合",
            notes: Some(
                "確率が 0.03 以下で外周から届く領域を、長辺 1000px 換算で 2px 収縮したもの。\
                 確定前景（8px）より狭くしか削らない",
            ),
        },
        FieldEntry {
            path: "segment.uncertain_ratio",
            appears_in: both(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![FieldThreshold {
                code: WarningCode::SegmentUncertain,
                operator: "gt",
                threshold: crate::segment::SEG_UNCERTAIN_WARN,
            }],
            gates: None,
            summary: "モデルがどちらとも言わなかった帯の割合",
            notes: Some(
                "3 つの比率の和は 1 になる。大きいほどモデルが対象を掴めておらず、結果は \
                 --segment off に近づく。しきい値を超えたら、同じモデルを回し直すより \
                 --trimap で直接教えるほうが早い",
            ),
        },
        FieldEntry {
            path: "segment.filled_ratio",
            appears_in: vec!["cutout"],
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "モデルの外形の内側に食い込んだ窪みを埋め戻した面の割合（0 なら埋め戻していない）",
            notes: Some(
                "モデルが外形は捉えたが内側を言い切れない商品（segment.uncertain_ratio が大きい）では、\
                 不明の帯を色が決めるので、色の近い場所でフィルが狭い口から商品の内側へ食い込む。\
                 その窪み（切り抜きでは背景になった・口が長辺の 4% より狭い・モデルの外形の内側）を\
                 確定前景として足し、同じ設定で切り直している。足した面は constraints の fg にも\
                 数えられる。致命的な警告が新しく出る切り直しは採らない（そのとき 0）。値は確率マップの\
                 格子で数えた窪みの割合で、利用者の指示が上から戻した画素も含む。モデルが背景と\
                 言い切った穴（囲まれていても）と、画像の端に沿った帯は埋めない。\
                 **mask.contour_roughness は埋め戻しで増えることがある**——あの値は細かいギザギザを\
                 測る量で、えぐれを見ていない。info の segment ブロックには無い（切り抜かないので）",
            ),
        },
        FieldEntry {
            path: "segment.model_path",
            appears_in: both(),
            unit: "path",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に読んだ ONNX のパス",
            notes: Some(
                "--model-path を渡していなければ $KIRI_MODEL_DIR > $XDG_CACHE_HOME/kiri/models > \
                 OS 既定のキャッシュの順に探した結果である。置き場所と取得手順は \
                 kiri model list が返す",
            ),
        },
    ]
}
