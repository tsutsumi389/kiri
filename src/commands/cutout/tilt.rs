//! 傾きの補正（`--rotate`）。

use crate::cli::RotateArg;
use crate::commands::output::round4;
use crate::cutout::subject::TILT_SHAPE_MIN_FILL;
use crate::cutout::{LowReason, SubjectHint};
use crate::error::Result;
use crate::report::RotateReport;
use crate::transform::rotate::{self, RotateSpec};
use crate::warning::{Warning, WarningCode};

/// `--rotate` の指定を実際に回す角度へ畳む。`auto` のときだけ主体を見る。
///
/// **測った角度を渡すだけで、新しい幾何は 1 行も無い。** `level_rotation` は
/// 「`--rotate` にそのまま渡せる値」として返る契約（符号を反転して渡す値では
/// ない）なので、ここで符号を触ると往復が閉じなくなる。
///
/// # 適用しない 4 つの場合
///
/// どれも **0 度のまま**にして `ROTATE_AUTO_SKIPPED` で報せる。勝手に近い値を
/// 当てにいかないのは、傾き直しが**構図の判断**だからである——測れていない
/// ものを回すと、仕上がりを目で見るまで誰も気づけない形で絵が傾く。
///
/// `reason` を機械可読な 4 値にしてあるのは、**どの条件で落ちたかで次の一手が
/// 変わる**ためである。`low_confidence` なら `--bbox` で主体を教えれば済むが、
/// `not_measurable`（丸いもの）は何を渡しても測れないので角度を自分で決める
/// しかない。`message` の日本語を正規表現で抜かせない、というこの repo の
/// 約束もそのまま効く。
///
/// # 形の門（`not_rectangular`）
///
/// 4 つ目は**角度が出ているのに採らない**唯一の枝である。最小面積外接矩形が
/// 「物の向き」を意味するのは、その物が実際に矩形に近いときだけで、円に取っ手が
/// 1 本生えた形では最小の位置が輪郭の量子化で決まる（水平に置いたフライパンでも
/// `-21.7` 度が `high` で出る）。`subject.level_fill_ratio` が
/// `TILT_SHAPE_MIN_FILL` を下回ったらここで止める。
///
/// **`data` には測った値としきい値の両方を載せる。** 片方だけでは受け手が
/// 「あと少しだったのか、全く違うのか」を分けられず、次の一手——`--bbox` で
/// 主体を取り直すのか、角度を自分で決めるのか——を選べない。
pub(super) fn resolve_rotate(
    arg: RotateArg,
    subject: Option<&SubjectHint>,
) -> (f64, Option<Warning>) {
    // 数値を渡した実行はここで抜ける。**主体を 1 度も見ない**——見てしまうと、
    // auto を頼んでいない実行の挙動が主体の測り方に繋がってしまう
    if let RotateArg::Degrees(d) = arg {
        return (d, None);
    }

    // 適用しなかった枝はどれも 0 度で、同じ code に hint と `reason` を添えて報せる
    let skipped = |reason: &str, message: String, hint: &str| {
        Warning::new(WarningCode::RotateAutoSkipped, message)
            .with_hint(hint)
            .with_data("reason", reason)
    };

    let Some(subject) = subject else {
        return (
            0.0,
            Some(skipped(
                "no_subject",
                "主体が見つからないので --rotate auto を適用していません（0 度のまま）".to_string(),
                "背景しか写っていないか、前景が 1 画素も残っていません。\
                 --tolerance を上げるか --bbox で主体を教えてください",
            )),
        );
    };

    if !subject.confidence.is_high() {
        let low = match subject.low_reason() {
            Some(LowReason::AreaTooSmall) => "area_too_small",
            Some(LowReason::NotOneBlob) => "not_one_blob",
            // `low_reason` は Low のときしか None を返さない。届く道は無いが、
            // 将来 Confidence の段が増えたときに黙って別の理由へ化けないようにする
            Some(LowReason::LeftoverOutside) | None => "leftover_outside",
        };
        return (
            0.0,
            Some(
                skipped(
                    "low_confidence",
                    format!(
                        "主体の信頼度が high でないので --rotate auto を適用していません\
                         （0 度のまま、面積 {:.1}%, 捕捉率 {:.1}%）",
                        subject.area_ratio * 100.0,
                        subject.capture_ratio * 100.0
                    ),
                    "--bbox で主体の範囲を教えると信頼度が上がります。\
                     角度を自分で決めるなら --rotate <度> を渡してください",
                )
                .with_data("low_reason", low)
                .with_data("area_ratio", round4(subject.area_ratio))
                .with_data("capture_ratio", round4(subject.capture_ratio)),
            ),
        );
    }

    // 判定順は `level_rotation` が `Some` であることが前提なので、上の 3 つの後。
    // 角度と充填率は同じ凸包から一度に出るので片方だけ欠けることは無いが、
    // **対応が崩れた日に黙って回り始めないよう**、揃っていない場合は
    // 「測れない」＝回さない側へ倒す
    match (subject.level_rotation, subject.level_fill_ratio) {
        (Some(_), Some(fill)) if fill < TILT_SHAPE_MIN_FILL => (
            0.0,
            Some(
                skipped(
                    "not_rectangular",
                    format!(
                        "主体の形が矩形から遠く、測った傾きが向きを語らないので \
                         --rotate auto を適用していません（0 度のまま、充填率 {:.3} < {:.2}）",
                        fill, TILT_SHAPE_MIN_FILL
                    ),
                    "最小外接矩形が向きを語るのは、形が矩形に近いときだけです。\
                     円・取っ手つき・三角のような形では角度を自分で決めて \
                     --rotate <度> を渡してください",
                )
                .with_data("level_fill_ratio", round4(fill))
                .with_data("min_fill_ratio", TILT_SHAPE_MIN_FILL)
                .with_data("level_rotation", subject.level_rotation.map(round4)),
            ),
        ),
        (Some(deg), Some(_)) => (deg, None),
        _ => (
            0.0,
            Some(skipped(
                "not_measurable",
                "主体の傾きを測れないので --rotate auto を適用していません（0 度のまま）"
                    .to_string(),
                "円や辺の多い形はどの角度でも外接矩形の面積が変わらず、\
                 最小の位置が雑音で決まります。角度を自分で決めて --rotate <度> を渡してください",
            )),
        ),
    }
}

/// `--rotate` を適用する。回らなければ画像に触れない。
///
/// **`[0, 360)` へ正規化した後に 0 なら何もしない。** `--rotate 360` は
/// 恒等変換であり、そこで画素を舐め直すと 24MP の複製を無言で 1 つ積む。
/// 報告も出さない——`canvas` / `shadow` と同じく、**走った工程だけが
/// ブロックを持つ**規約である。
pub(super) fn apply_rotation(
    image: &mut image::RgbaImage,
    angle: f64,
) -> Result<Option<RotateReport>> {
    let plan = rotate::plan((image.width(), image.height()), &RotateSpec { angle })?;
    if plan.angle == 0.0 {
        return Ok(None);
    }
    *image = rotate::apply(image, &plan)?;
    Ok(Some(RotateReport {
        angle: round4(plan.angle),
        resampled: plan.resampled(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **主体そのものが無いときも 0 度のままにする。**
    ///
    /// 統合テスト（`cutout_rotate_auto_does_not_turn_what_it_cannot_trust`）は
    /// `low_confidence` と `not_measurable` を実画像で踏むが、`no_subject` は
    /// 「背景しか写っていない」という、切り抜きとしては別の失敗が先に立つ場面
    /// でしか起きない。**3 つ目の枝を誰も通らないまま残さない**ためにここで踏む
    #[test]
    fn auto_without_a_subject_turns_nothing_and_says_why() {
        let (angle, warning) = resolve_rotate(RotateArg::Auto, None);
        assert_eq!(angle, 0.0);
        let w = warning.expect("飛ばしたことを黙っている");
        assert_eq!(w.code, WarningCode::RotateAutoSkipped);
        assert_eq!(w.data["reason"], "no_subject");
    }

    /// 数値を渡した実行は主体を 1 度も見ない。**auto の門は素通りである。**
    #[test]
    fn a_numeric_rotation_passes_through_untouched() {
        for deg in [0.0, -3.5, 90.0, 360.0] {
            let (angle, warning) = resolve_rotate(RotateArg::Degrees(deg), None);
            assert_eq!(angle, deg);
            assert!(warning.is_none(), "{deg} で門の警告が出ている");
        }
    }
}
