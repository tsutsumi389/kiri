//! 警告に付ける次の一手（hint）と、`--edge-repair` の報告。
//!
//! 同じ原因には同じ文面を返す。どの警告にどの手を勧めるかを 1 箇所で決める。

use crate::commands::output::round4;
use crate::cutout::edge_repair::{self};
use crate::report::{EdgeRepairMetrics, EdgeRepairReport};
use crate::warning::{Warning, WarningCode};

/// 縁の警告の hint を、渡された指定から見た次の一手へ差し替える。
///
/// **最良の経路は `--optimize` → `--edge-repair auto` である**（実写の不織布の
/// 上のリモコン、24.5MP: 既定は halo 0.13 / 粗さ 1.24、`--optimize` で
/// 0.024 / 0.25、さらに `--edge-repair auto` で 0.007 / 0.094 になり品質の警告が
/// 消える。合わせて 1.9 秒）。「--tolerance を上げる」とだけ言うと、エージェントは
/// 値を勘で振る——照明場の上では効く範囲が 42〜48 のように狭く、外すと崩れる。
///
/// - `HALO_REMAINS`（と、それに連れて出た `RIM_CONTAMINATED`）: 探索していなければ
///   `--optimize` を勧める。探索しても残ったなら、数値ではなく面の指示を勧める
///   （既に渡していれば、渡せとは言わず直せと言う）
/// - `CONTOUR_ROUGH` / 単独の `RIM_CONTAMINATED`: `--edge-repair auto` を勧める。
///   **`edge_repair::GATES` の警告が出ているあいだは勧めない**——付けても門で
///   1 画素も直らず、実行できない助言になる。既に付けていて残ったときも言わない
///   （その先は schema の `remedy` が言う `--trimap`）
/// - **`--edge-repair auto` を付けたのに門で見送られたときは、どの警告が止めたかを
///   言う。** `edge_repair.gated_by` に code は出るが、`repaired: 0` を読まなければ
///   「付けたのに何も変わらない」としか見えない。**名指す code は `gated_by`
///   そのものを受け取る**——ここで `warnings` から数え直すと、解き直した後の
///   測り直しで初めて門の警告が出た実行を「見送った」と言ってしまう
/// - **解き直した結果が門の警告を新たに出して戻されたとき**（`reverted_by`）は、
///   そう言って面の指示を勧める。帯の中を色では解けなかったので、もう一度
///   `--edge-repair auto` を付けても同じ結果になる
///
/// 同じ原因には同じ文面を返す。別の言い方をすると、手が 2 つあると読まれる。
pub(super) fn guide_hints(
    warnings: &mut [Warning],
    optimized: bool,
    tolerance_fixed: bool,
    constrained: bool,
    repair: Repair,
) {
    let halo_remains = warnings.iter().any(|w| w.code == WarningCode::HaloRemains);
    let gated = warnings
        .iter()
        .any(|w| edge_repair::GATES.contains(&w.code));
    let halo_hint = match (optimized, tolerance_fixed) {
        (false, false) => {
            "--optimize を付けると tolerance を探索します（効く範囲は素材ごとに狭く、手で上げると外しやすい）"
        }
        (false, true) => "--tolerance の指定を外して --optimize を付けると、効く値を探索します",
        (true, true) => "--tolerance の指定を外すと、探索が効く値を選びます",
        (true, false) if constrained => {
            "探索しても縁が残りました。data.regions の区間で、渡した面の指示（--trimap / --bg-polygon など）を直してください"
        }
        (true, false) => {
            "探索しても縁が残りました。data.regions の区間を --bg-polygon で指すか、--trimap を渡してください"
        }
    };
    let repair_hint = match repair {
        Repair::Off if !gated => Some(
            "--edge-repair auto を付けると、data.regions の区間だけ境界を解き直します".to_string(),
        ),
        Repair::Gated(gate) => Some(format!(
            "境界の解き直しは {gate} が出ているため見送りました。先に {gate} を消してください\
             （直し方はその警告の hint、無ければ schema の remedy）",
            gate = gate.as_str(),
        )),
        Repair::Reverted(raised) => Some(format!(
            "境界の解き直しは {raised} を新たに出したため 1 回目へ戻しました\
             （edge_repair.reverted_by）。data.regions の区間を --trimap か --fg-polygon で指してください",
            raised = raised.as_str(),
        )),
        Repair::Off | Repair::Ran => None,
    };
    for warning in warnings.iter_mut() {
        match warning.code {
            WarningCode::HaloRemains => warning.hint = Some(halo_hint.to_string()),
            WarningCode::RimContaminated if halo_remains => {
                warning.hint = Some(halo_hint.to_string());
            }
            WarningCode::ContourRough | WarningCode::RimContaminated => {
                warning.hint = repair_hint.clone();
            }
            _ => {}
        }
    }
}

/// `--edge-repair` がこの実行で何をしたか。`guide_hints` が次の一手を選ぶのに使う。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Repair {
    /// 付けていない
    Off,
    /// 付けたが、この警告が出ていたので見送った（`edge_repair.gated_by`）
    Gated(WarningCode),
    /// 付けて解き直したが、結果がこの警告を新たに出したので 1 回目へ戻した
    /// （`edge_repair.reverted_by`）
    Reverted(WarningCode),
    /// 付けて、解き直した（または直す区間が無かった）
    Ran,
}

/// 解き直しの結果を JSON のブロックへ落とす。丸めは `mask.*` と同じ。
pub(super) fn edge_repair_report(outcome: &edge_repair::Outcome) -> EdgeRepairReport {
    let metrics = |d: &crate::cutout::Diagnostics| EdgeRepairMetrics {
        halo_ratio: d.halo_ratio.map(round4),
        contour_roughness: d.contour_roughness.map(round4),
        rim_contamination: d.rim_contamination.map(round4),
    };
    EdgeRepairReport {
        repaired: outcome.windows.len(),
        windows: outcome
            .windows
            .iter()
            .map(|&(x1, y1, x2, y2)| [x1, y1, x2, y2])
            .collect(),
        gated_by: outcome.gated_by,
        reverted_by: outcome.reverted_by,
        before: metrics(&outcome.before),
        after: metrics(&outcome.after),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hints_of(
        codes: &[WarningCode],
        optimized: bool,
        tolerance_fixed: bool,
        repair: Repair,
    ) -> Vec<Option<String>> {
        hints_given(codes, optimized, tolerance_fixed, false, repair)
    }

    fn hints_given(
        codes: &[WarningCode],
        optimized: bool,
        tolerance_fixed: bool,
        constrained: bool,
        repair: Repair,
    ) -> Vec<Option<String>> {
        let mut warnings: Vec<Warning> = codes.iter().map(|&c| Warning::new(c, "")).collect();
        guide_hints(
            &mut warnings,
            optimized,
            tolerance_fixed,
            constrained,
            repair,
        );
        warnings.into_iter().map(|w| w.hint).collect()
    }

    /// 縁が残ったら、値を勘で振らせずに `--optimize` へ送る。連れて出た
    /// `RIM_CONTAMINATED` は同じ文面で、門が閉じている `CONTOUR_ROUGH` は黙る
    #[test]
    fn halo_hint_sends_to_optimize_and_keeps_gated_repair_silent() {
        let hints = hints_of(
            &[
                WarningCode::HaloRemains,
                WarningCode::ContourRough,
                WarningCode::RimContaminated,
            ],
            false,
            false,
            Repair::Off,
        );
        assert!(hints[0].as_deref().unwrap().starts_with("--optimize"));
        assert_eq!(hints[1], None);
        assert_eq!(hints[2], hints[0]);
    }

    /// 明示した `--tolerance` は探索より強いので、外せと言う
    #[test]
    fn halo_hint_says_to_drop_explicit_tolerance() {
        for optimized in [false, true] {
            let hints = hints_of(&[WarningCode::HaloRemains], optimized, true, Repair::Off);
            assert!(
                hints[0]
                    .as_deref()
                    .unwrap()
                    .contains("--tolerance の指定を外")
            );
        }
    }

    /// 探索しても残ったなら、数値ではなく面の指示へ送る
    #[test]
    fn halo_hint_after_optimize_sends_to_spatial_constraints() {
        let hints = hints_of(&[WarningCode::HaloRemains], true, false, Repair::Off);
        let hint = hints[0].as_deref().unwrap();
        assert!(hint.contains("--bg-polygon") && hint.contains("--trimap"));
        assert!(!hint.contains("--optimize を付ける"));
    }

    /// 面の指示を既に渡した実行に「渡せ」とは言わない
    #[test]
    fn halo_hint_does_not_ask_for_constraints_already_given() {
        let hints = hints_given(&[WarningCode::HaloRemains], true, false, true, Repair::Off);
        let hint = hints[0].as_deref().unwrap();
        assert!(hint.contains("直してください") && !hint.contains("渡してください"));
    }

    /// 付けた `--edge-repair auto` が門で見送られたら、止めた警告を名指す。
    /// 名指すのは渡された `edge_repair.gated_by` で、`warnings` の並びからは数え直さない
    #[test]
    fn gated_repair_names_the_warning_that_stopped_it() {
        let hints = hints_of(
            &[
                WarningCode::SubjectTouchesEdge,
                WarningCode::HaloRemains,
                WarningCode::ContourRough,
                WarningCode::RimContaminated,
            ],
            true,
            false,
            Repair::Gated(WarningCode::SubjectTouchesEdge),
        );
        let rough = hints[2].as_deref().unwrap();
        assert!(rough.contains("SUBJECT_TOUCHES_EDGE") && rough.contains("見送りました"));
        assert!(!rough.contains("HALO_REMAINS"));
        // 縁の残りに連れて出た汚染は、縁の残りと同じ文面のまま
        assert_eq!(hints[3], hints[1]);
    }

    /// 解き直した後の測り直しで初めて門の警告が出ても、「見送った」とは言わない
    #[test]
    fn a_gate_that_appears_after_the_repair_is_not_blamed() {
        let hints = hints_of(
            &[WarningCode::NotSeparable, WarningCode::ContourRough],
            true,
            false,
            Repair::Ran,
        );
        assert_eq!(hints[1], None);
    }

    /// 解き直しが戻されたら、戻した理由の警告を名指して面の指示を勧める
    #[test]
    fn a_reverted_repair_says_so_and_sends_to_the_constraints() {
        let codes = [WarningCode::ContourRough, WarningCode::RimContaminated];
        let hints = hints_of(
            &codes,
            true,
            false,
            Repair::Reverted(WarningCode::HaloRemains),
        );
        let rough = hints[0].as_deref().unwrap();
        assert!(rough.contains("HALO_REMAINS") && rough.contains("戻しました"));
        assert!(rough.contains("--trimap") && !rough.contains("見送りました"));
        assert_eq!(hints[0], hints[1]);
    }

    /// 門が開いていれば `--edge-repair auto` を勧め、既に付けていれば黙る
    #[test]
    fn repair_hint_only_when_it_can_run() {
        let codes = [WarningCode::ContourRough, WarningCode::RimContaminated];
        let off = hints_of(&codes, true, false, Repair::Off);
        assert!(off[0].as_deref().unwrap().starts_with("--edge-repair auto"));
        assert_eq!(off[0], off[1]);
        let auto = hints_of(&codes, true, false, Repair::Ran);
        assert_eq!(auto, vec![None, None]);
        let touching = [WarningCode::SubjectTouchesEdge, WarningCode::ContourRough];
        let waiting = hints_of(&touching, true, false, Repair::Off);
        assert_eq!(waiting[1], None);
        for &gate in edge_repair::GATES {
            let gated = hints_of(&[gate, WarningCode::ContourRough], true, false, Repair::Off);
            assert_eq!(gated[1], None, "{gate:?}");
        }
    }
}
