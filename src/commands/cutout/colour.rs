//! セットの色合わせ（`set.match_color`）と、色の正規化の報告。
//!
//! `run_in_set` が受け取る頼みごと（[`ColourTask`]）と、基準から持ち出す署名
//! （[`ColourProbe`]）、切り抜かずに測る見立て（[`colour_proxy`]）をここに置く。

use crate::cli::CutoutArgs;
use crate::color::lab::{delta_e76_f32, linear_to_lab, srgb_linear_lut};
use crate::color::match_color;
use crate::color::normalize;
use crate::commands::output::round4;
use crate::cutout::CutoutResult;
use crate::image_io::load;
use crate::report::{
    ColorReport, ColorShiftReport, MatchColorEstimate, MatchColorReport, MatchColorTone,
};
use crate::warning::{Warning, WarningCode};

use super::placement::snap;

/// セットの色合わせで、この項目に頼むこと（`batch` の `set.match_color`）。
///
/// **`CutoutArgs` に載せない。** 基準の署名は他の項目を切り抜いた結果で、引数では
/// ない。`run` を通る実行（`kiri cutout` と、色を揃えない batch）は `None` を渡すので、
/// 色合わせのコードを 1 行も通らない。
#[derive(Clone, Copy)]
pub enum ColourTask<'a> {
    /// 基準として測る。画素は動かさない
    Reference { input: &'a str },
    /// 基準と比べる。`apply` なら、当ててよいときだけ基準へ寄せる
    Against {
        reference: &'a ColourProbe,
        input: &'a str,
        apply: bool,
    },
}

/// 基準の項目から持ち出すもの（8KB）。
#[derive(Debug, Clone)]
pub struct ColourProbe {
    signature: match_color::Signature,
    /// 推定した背景の色。不透明な外周から測れなかったなら `None`
    background: Option<[u8; 3]>,
}

/// 見立てを記録（`kiri batch --state`）へ書く形。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProbeRecord {
    signature: match_color::SignatureRecord,
    background: Option<[u8; 3]>,
}

impl ColourProbe {
    pub fn to_record(&self) -> ProbeRecord {
        ProbeRecord {
            signature: self.signature.to_record(),
            background: self.background,
        }
    }

    /// 記録から戻す。壊れた記録なら `None`（呼び出し側は測り直す）
    pub fn from_record(record: &ProbeRecord) -> Option<ColourProbe> {
        Some(ColourProbe {
            signature: match_color::Signature::from_record(&record.signature)?,
            background: record.background,
        })
    }

    pub fn signature(&self) -> &match_color::Signature {
        &self.signature
    }

    pub fn background(&self) -> Option<[u8; 3]> {
        self.background
    }
}

/// 色の基準を自動で選ぶための、**切り抜かずに**測る見立て（`set.color_reference: "auto"`）。
///
/// 切り抜きの全工程を回すと、基準を選ぶためだけに全点を 2 度切り抜くことになる。
/// ここは読み込み（と、頼まれていれば色の正規化）の後、外周から推定した背景色との
/// 色差が大きい画素を主体の外接矩形の中だけで拾い、それを商品と見なして署名を取る。
/// **選ぶことにしか使わない。** 選んだ基準の署名は、本番の切り抜きの後で測り直す。
///
/// 読めない画像や、商品の画素が足りない画像では `None`（選ぶ候補から外れる）。
pub fn colour_proxy(args: &CutoutArgs) -> Option<ColourProbe> {
    let mut loaded = load::load_with(&args.input, &args.color.to_load_options()).ok()?;
    if args.white_balance.is_auto() || args.exposure.is_auto() {
        let analysis = crate::cutout::analyse_background(
            &loaded.image,
            args.border,
            args.background_model,
            None,
            None,
        );
        normalize::normalise(
            &mut loaded.image,
            &analysis.field,
            args.white_balance,
            args.exposure,
        );
    }
    let analysis = crate::cutout::analyse_background(
        &loaded.image,
        args.border,
        args.background_model,
        None,
        None,
    );
    let (w, h) = loaded.image.dimensions();
    let [x1, y1, x2, y2] = analysis
        .subject
        .as_ref()
        .map_or([0.0, 0.0, 1.0, 1.0], |s| s.normalized_bbox);
    let px = |v: f64, n: u32| ((v * f64::from(n)).round().max(0.0) as u32).min(n);
    let (x1, y1, x2, y2) = (px(x1, w), px(y1, h), px(x2, w), px(y2, h));
    // 切り抜きの許容量か、背景のばらつき（外周の、背景モデルに対する中央値）の
    // 4 倍の大きいほう。照明場の上では場に対する色差で測る。**90% 点は使わない**
    // ——外周に机の縁や小物が写った実写では 50 を超え、商品まで背景に数える
    let threshold = args.tolerance.max(analysis.residual.p50 * 4.0) as f32;
    let lut = srgb_linear_lut();
    let lab_of =
        |p: [u8; 3]| linear_to_lab([lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize]]);
    let flat = lab_of(analysis.estimate.rgb);
    let field = &analysis.field;
    let width = w as usize;
    {
        use rayon::prelude::*;
        loaded
            .image
            .as_mut()
            .par_chunks_mut(width * 4)
            .enumerate()
            .for_each(|(y, row)| {
                let y = y as u32;
                for (x, p) in row.chunks_exact_mut(4).enumerate() {
                    let x = x as u32;
                    let inside = x >= x1 && x < x2 && y >= y1 && y < y2;
                    if !inside {
                        p[3] = 0;
                        continue;
                    }
                    let background = field.lab_at(x, y).unwrap_or(flat);
                    if delta_e76_f32(lab_of([p[0], p[1], p[2]]), background) <= threshold {
                        p[3] = 0;
                    }
                }
            });
    }
    let estimate = &analysis.estimate;
    let signature = match_color::measure(&loaded.image)?;
    Some(ColourProbe {
        signature,
        background: estimate.from_opaque.then_some(estimate.rgb),
    })
}

/// 色合わせがこの項目にしたこと。
pub(super) struct Matched {
    pub(super) report: MatchColorReport,
    pub(super) warnings: Vec<Warning>,
    /// 基準として測れたときの署名
    pub(super) probe: Option<ColourProbe>,
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// セットの色合わせを 1 項目に掛ける。
///
/// `source` は切り抜きが見た画素（ICC 変換と色の正規化が済んだ後）、`result.image` は
/// 切り抜いた結果。当てるときは `result.image` をその場で書き換える。
pub(super) fn match_colour(
    task: ColourTask<'_>,
    source: &image::RgbaImage,
    result: &mut CutoutResult,
) -> Matched {
    let background = result
        .background
        .from_opaque
        .then_some(result.background.rgb);
    let signature = match_color::measure(&result.image);
    let (reference_input, role) = match task {
        ColourTask::Reference { input } => (input, "reference"),
        ColourTask::Against { input, .. } => (input, "item"),
    };
    let mut report = MatchColorReport {
        role,
        reference: reference_input.to_string(),
        status: "not_measured",
        reason: None,
        delta_e_before: None,
        delta_e_after: None,
        gain: [1.0; 3],
        gamma: 1.0,
        exposure_stops: 0.0,
        estimate: None,
        clipped_ratio: 0.0,
        source_clipped_ratio: signature.as_ref().map(|s| round4(s.blown_ratio())),
        shift: None,
    };
    let mut warnings = Vec::new();
    let mut probe = None;

    match (task, signature) {
        (ColourTask::Reference { .. }, Some(signature)) => {
            report.status = "reference";
            report.delta_e_before = Some(0.0);
            report.delta_e_after = Some(0.0);
            probe = Some(ColourProbe {
                signature,
                background,
            });
        }
        // 基準を測れなかったことは batch が実行全体の警告として言う
        (ColourTask::Reference { .. }, None) => {}
        (ColourTask::Against { apply, .. }, None) => {
            if apply {
                report.status = "skipped";
                report.reason = Some(match_color::Decision::NoMaterial.as_str());
                warnings.push(skipped_warning(
                    match_color::Decision::NoMaterial.as_str(),
                    reference_input,
                    None,
                ));
            }
        }
        (
            ColourTask::Against {
                reference, apply, ..
            },
            Some(signature),
        ) => {
            let pair = match (background, reference.background) {
                (Some(item), Some(reference)) => Some((item, reference)),
                _ => None,
            };
            let background_gain = pair.and_then(|(i, r)| match_color::background_gain(i, r));
            let diagonal = match_color::fit(&signature, &reference.signature, background_gain);
            // 階調の写像は対角ゲインの代わりに採ることがある（`match_color::choose`）。
            // 以降の数・判断・当てる写像は、選ばれた 1 つから出す
            let tone = match_color::fit_tone(
                &signature,
                &reference.signature,
                pair.and_then(|(i, r)| match_color::backgrounds(i, r)),
            );
            let (fit, chosen) = match_color::choose(&diagonal, tone.as_ref());
            report.delta_e_before = Some(round2(fit.delta_e_before));
            report.delta_e_after = report.delta_e_before;
            report.estimate = Some(MatchColorEstimate {
                gain: fit.gain.map(round4),
                gamma: round4(fit.gamma),
                exposure_stops: snap(round4(fit.exposure_stops)),
                cast: round4(fit.cast),
                residual_before: round2(fit.residual_before),
                residual: round2(fit.residual),
                background_disagreement: fit.background_disagreement.map(round4),
                tone: tone.as_ref().map(|t| MatchColorTone {
                    gamma: round4(t.gamma),
                    gain: t.gain.map(round4),
                    residual: round2(t.residual),
                    background_disagreement: t.background_disagreement.map(round4),
                    chosen: fit.gamma != 1.0,
                }),
            });
            let mut decision = chosen;
            if decision == match_color::Decision::NoMaterial {
                // **比べられなかったものを「差が 0」と言わない。** 共通の帯が足りない
                // ときの色差は測れた値ではないので、数も見積もりも出さない
                // （`--fail-on match_color_delta_e` は unmeasurable になる）
                report.delta_e_before = None;
                report.delta_e_after = None;
                report.estimate = None;
            }
            let mut clip = None;
            // 当てた後の色差。**当てる前に、丸めと飽和を通った値で測る**
            let mut after = fit.delta_e_after;
            if decision == match_color::Decision::Apply && apply {
                let would = match_color::clip_ratio(&result.image, fit.curve());
                if match_color::is_identity(fit.curve()) {
                    decision = match_color::Decision::NoChange;
                } else if match_color::would_clip(would, reference.signature.blown_ratio()) {
                    report.status = "skipped";
                    report.reason = Some("would_clip");
                    warnings.push(
                        skipped_warning("would_clip", reference_input, Some(&fit))
                            .with_data("clipped_ratio", round4(would.new))
                            .with_data("blown_ratio", round4(would.blown_after)),
                    );
                } else {
                    after = match_color::measure_gained(&result.image, fit.curve())
                        .map(|after| match_color::fit(&after, &reference.signature, None))
                        .map_or(fit.delta_e_after, |after| after.delta_e_before);
                    // 見積もりでは近づくはずが、実際の画素では遠ざかる。当てない
                    if round2(after) > round2(fit.delta_e_before) {
                        decision = match_color::Decision::PoorFit;
                    }
                    clip = Some(would);
                }
            }
            if report.reason.is_none() {
                match decision {
                    match_color::Decision::NoMaterial if !apply => {}
                    _ if !apply => report.status = "measured",
                    match_color::Decision::NoChange => report.status = "no_change",
                    match_color::Decision::Apply => {
                        match_color::apply(&mut result.image, fit.curve());
                        report.status = "applied";
                        report.gain = fit.gain.map(round4);
                        report.gamma = round4(fit.gamma);
                        report.exposure_stops = snap(round4(fit.exposure_stops));
                        report.clipped_ratio = round4(clip.map_or(0.0, |c| c.new));
                        report.delta_e_after = Some(round2(after));
                    }
                    refused => {
                        report.status = "skipped";
                        report.reason = Some(refused.as_str());
                        warnings.push(skipped_warning(
                            refused.as_str(),
                            reference_input,
                            Some(&fit),
                        ));
                    }
                }
            }
            if let Some(delta_e) = report.delta_e_after {
                if delta_e > match_color::MISMATCH_DELTA_E {
                    warnings.push(mismatch_warning(delta_e, reference_input, apply));
                }
            }
        }
    }
    report.shift = match_color::shift(source, &result.image).map(|s| ColorShiftReport {
        mean: round2(s.mean),
        p95: round2(s.p95),
        max: round2(s.max),
    });
    Matched {
        report,
        warnings,
        probe,
    }
}

/// 基準へ寄せなかったことを、理由と数つきで言う。
fn skipped_warning(
    reason: &'static str,
    reference: &str,
    fit: Option<&match_color::Fit>,
) -> Warning {
    let (what, hint) = match reason {
        "gain_out_of_range" => (
            "基準との差が撮影条件の違いとして大きすぎる",
            "別の色の商品か、照明が大きく違う写真です。色違いならセット（spec）を分けてください。\
             同じ商品なら set.color_reference で基準を選び直すか、撮り直してください",
        ),
        "background_disagrees" => (
            "商品の色の差が背景の動きと食い違う",
            "撮影条件（露出・白点）の違いなら背景も同じ倍率で動きます。色違いの商品か、\
             見えている面が違う構図です。別商品ならセットを分けてください。背景が白い紙なら \
             white_balance / exposure の auto が背景を物差しに 1 枚ずつ正します",
        ),
        "background_unusable" => (
            "背景が白く飛んでいて（または暗すぎて）、撮影条件の違いだと裏づけられない",
            "商品の画素だけからは、濃淡違いの別商品と露出の差を区別できません。\
             背景を飛ばさずに撮った素材なら寄せられます",
        ),
        "would_clip" => (
            "寄せると、基準では飛んでいない面まで白へ飛ぶ",
            "set.color_reference で、この項目より明るくない項目を基準にしてください",
        ),
        "poor_fit" => (
            "1 つのゲインでは基準との差を説明できない",
            "見えている面か照明が違います。set.color_reference で基準を選び直してください",
        ),
        _ => (
            "商品の中まで不透明な画素が足りず、色を測れない",
            "切り抜きの結果（mask.foreground_ratio）を確かめてください",
        ),
    };
    let mut warning = Warning::new(
        WarningCode::MatchColorSkipped,
        format!("{what}ので、色を基準へ寄せていません"),
    )
    .with_hint(hint)
    .with_data("reason", reason)
    .with_data("reference", reference);
    if let Some(fit) = fit {
        warning = warning
            .with_data("delta_e", round2(fit.delta_e_before))
            .with_data("exposure_stops", snap(round4(fit.exposure_stops)))
            .with_data("cast", round4(fit.cast));
        if let Some(d) = fit.background_disagreement {
            warning = warning.with_data("background_disagreement", round4(d));
        }
    }
    warning
}

/// 基準から離れたままであることを言う。
fn mismatch_warning(delta_e: f64, reference: &str, apply: bool) -> Warning {
    Warning::new(
        WarningCode::SetColorMismatch,
        format!("商品の色が基準の項目から ΔE {delta_e:.2} 離れています"),
    )
    .with_hint(if apply {
        "寄せなかった理由は、同じ項目の MATCH_COLOR_SKIPPED の data.reason が言います"
    } else {
        "set.match_color を apply にすると、撮影条件の違いだと裏づけられた項目を基準へ寄せます"
    })
    .with_data("delta_e", delta_e)
    .with_data("threshold", match_color::MISMATCH_DELTA_E)
    .with_data("reference", reference)
}

/// 正規化の結果を JSON のブロックへ落とす。
///
/// **丸めはここで行わない。** `Normalisation` が保持している数がすでに公開する
/// 桁になっている——同じ数が警告の `data` にも出るので、丸めを 2 箇所に置くと
/// 片方だけ桁を変えた日に 2 つの数が食い違う（`warning.rs` の `with_data` の doc）。
pub(super) fn color_report(n: &normalize::Normalisation) -> ColorReport {
    ColorReport {
        white_balance: n.white_balance.as_str(),
        exposure: n.exposure.as_str(),
        status: n.status,
        source: n.source,
        white_point: n.white_point,
        white_point_shift: n.white_point_shift,
        gain: n.gain,
        exposure_stops: n.exposure_stops,
        clipped_ratio: n.clipped_ratio,
    }
}
