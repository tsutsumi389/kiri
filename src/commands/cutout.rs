//! `kiri cutout` — 背景を透過して商品を切り抜く。
//!
//! bbox は任意。未指定なら全自動で判定する。単色背景に限定したことで自動判定が
//! 成立するため、AI エージェントは「全件の座標を出す」のではなく「結果の JSON を
//! 見て、失敗した数枚だけを救済する」役割を担える。

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};

use crate::batch::SetPlacement;
use crate::cli::{CutoutArgs, OutputOpts, Polygon, RotateArg};
use crate::color::lab::{delta_e76_f32, linear_to_lab, srgb_linear_lut};
use crate::color::match_color;
use crate::color::normalize;
use crate::commands::output::{self, round4};
use crate::commands::segment;
use crate::cutout::background::UNIFORM_DELTA_E;
use crate::cutout::constraints::{
    ALPHA_BACKGROUND, ALPHA_FOREGROUND, MASK_THRESHOLD, TRIMAP_BACKGROUND, TRIMAP_FOREGROUND,
};
use crate::cutout::edge_repair::{self, Bands, EdgeRepairMode};
use crate::cutout::mask::FOREGROUND_THRESHOLD;
use crate::cutout::optimize;
use crate::cutout::subject::TILT_SHAPE_MIN_FILL;
use crate::cutout::{
    BackgroundSeen, Constraint, ConstraintSource, Constraints, CutoutOptions, CutoutResult,
    FG_SEED_RADIUS, LowReason, Matting, SubjectHint, cutout_seen,
};
use crate::error::{Error, ErrorCode, Result};
use crate::image_io::{IccPolicy, LoadOptions, OutputFormat, SaveOptions, load, save};
use crate::preview::{PreviewSpec, contact_sheet};
use crate::profile;
use crate::report::{
    CanvasReport, ColorReport, ColorShiftReport, ConstraintsReport, CutoutReport, Dimensions,
    EdgeRepairMetrics, EdgeRepairReport, MaskReport, MatchColorEstimate, MatchColorReport,
    MatchColorTone, OptimizeCandidate, OptimizeReport, OptimizeScore, ProfileRef, ReflectReport,
    RotateReport, SCHEMA_VERSION, SegmentReport, SettingsReport, ShadowReport,
};
use crate::transform::canvas::{CanvasSpec, apply as canvas_apply, composite, plan as canvas_plan};
use crate::transform::reflect::{self, ReflectMode, ReflectSpec};
use crate::transform::rotate::{self, RotateSpec};
use crate::transform::shadow::{self, ShadowMode, ShadowSpec};
use crate::warning::{Warning, WarningCode};

pub fn run(args: &CutoutArgs) -> Result<CutoutReport> {
    run_in_set(args, None).map(|(report, _)| report)
}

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

impl ColourProbe {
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

/// `run` に、セットの色合わせを足したもの。基準として測れたら署名を返す。
pub fn run_in_set(
    args: &CutoutArgs,
    task: Option<ColourTask<'_>>,
) -> Result<(CutoutReport, Option<ColourProbe>)> {
    let started = Instant::now();
    // **profile はここで当てる。** 設定が確定する場所が 1 つしかないのが
    // 要点で、CLI と spec のどちらから来た指定も同じ 1 行を通る。`parse()` や
    // `to_cutout_args` の側で当てると、上書きの事実（`PROFILE_OVERRIDDEN`）を
    // 結果 JSON の `warnings[]` へ運ぶ道が無くなる——警告を運ぶためだけに
    // `CutoutArgs` へ袋を足すことになり、「引数ではないもの」が 2 つ目になる
    let mut profile_warnings = Vec::new();
    let profiled = apply_profile(args, &mut profile_warnings);
    // **profile を渡さない実行では複製すら起きない。** `apply_profile` が
    // `None` を返すので、以降は受け取った `args` をそのまま読む
    let args: &CutoutArgs = profiled.as_ref().unwrap_or(args);

    let format = output::resolve_format(&args.out)?;
    let overwrite_warning = output::ensure_writable(&args.out)?;
    let manifest_warning = output::ensure_manifest_writable(
        args.out.manifest.as_deref(),
        args.out.force,
        args.out.dry_run,
    )?;
    let preview_format = check_side_outputs(args)?;
    // **切り抜きより前に解く。** テンプレートの構文も {role} の有無も最終画像の
    // 寸法を 1 つも見ないのに、書き出しの直前で解くと --optimize 込みで数秒〜
    // 十数秒を回し切ってから綴り違いに気づくことになる
    let output_plan = output::OutputPlan {
        format,
        naming: output::plan_naming(&args.out)?,
    };

    let mut loaded = load::load_with(&args.input, &args.color.to_load_options())?;
    let (w, h) = (loaded.width(), loaded.height());

    let bbox = args
        .bbox
        .map(|b| resolve_bbox(b, args.normalized, w, h))
        .transpose()?;
    let fg_seeds = args
        .fg_seed
        .iter()
        .map(|p| resolve_point(*p, args.normalized, w, h))
        .collect::<Result<Vec<_>>>()?;
    let (user_constraints, constraint_warnings) = resolve_constraints(args, &fg_seeds, w, h)?;

    // **色の正規化は画素を動かす前段である。** ここより下のすべて
    // （segment 推論・背景の見立て・subject・`--optimize` の探索・切り抜き・
    // 診断）は**正された画素で測り直される**。持ち回す見立てを正規化前のもので
    // 使い回してはならないので、`segment::decide` より前に置く——`decision.seen`
    // も正規化後の画像から作られる。
    //
    // **推定に使う見立ては正規化前の画像から 1 度だけ測る。** bbox と空間的な
    // 指示はもう解けているので、それを材料に入れた場を作れる（正規化した後の
    // 画像で測り直すと、当てたゲインぶんだけ白点が動いて意味を失う）。
    //
    // **off の実行ではこの見立てを 1 度も測らない。** 測れば費用が増え、乱れれば
    // 正規化しない実行の数値まで動く。既定（両方 off）ではこの経路を 1 行も通らない
    let colour = (args.white_balance.is_auto() || args.exposure.is_auto()).then(|| {
        let analysis = crate::cutout::analyse_background(
            &loaded.image,
            args.border,
            args.background_model,
            bbox,
            user_constraints.as_ref(),
        );
        normalize::normalise(
            &mut loaded.image,
            &analysis.field,
            args.white_balance,
            args.exposure,
        )
    });

    // **モデルは提案、利用者は決定。** 先にモデルの提案を敷いてから、利用者の
    // 指示を上から重ねる（`Constraints::overlay`）。重なった画素は利用者の
    // ものになり、`CONSTRAINT_CONFLICT` にはしない
    let mut decision = segment::decide(&loaded.image, &args.segment, args.border, None)?;
    let mut segment_report = None;
    // 判断そのものから出た警告（`--segment off` に添えた `--model-path` など）
    let mut segment_warnings = std::mem::take(&mut decision.warnings);
    // モデルの外形。**モデルの領域の上で切った結果にだけ使う**（窪みの埋め戻し）。
    // `--auto` がモデルへ昇格して採った実行では、そこで埋まる
    let mut silhouette = None;
    // モデルの領域を敷いた実行で、利用者が渡した指示だけを別に持っておく。
    // 窪みを確定前景として足した後に、もう 1 度上から重ねるためである
    // （利用者が背景と言った画素を、埋め戻しが商品へ戻してはならない）
    let (constraints, mut user_marks) = match decision.run.as_ref() {
        Some(run) => {
            let (mut from_model, stats) = crate::segment::to_constraints(&run.probability, w, h);
            segment_report = Some(segment::report(run, &stats));
            segment_warnings.extend(segment::uncertain_warning(&stats));
            silhouette = crate::segment::silhouette(&run.probability);
            if let Some(user) = user_constraints.as_ref() {
                from_model.overlay(user);
            }
            (Some(from_model), user_constraints)
        }
        None => (user_constraints, None),
    };

    let mut opts = CutoutOptions {
        tolerance: args.tolerance,
        border: args.border,
        bbox,
        fg_seeds,
        constraints,
        cleanup: args.cleanup,
        feather: args.feather,
        despill: !args.no_despill,
        edge_threshold: args.edge_threshold,
        step_tolerance: args.step_tolerance,
        shadow_tolerance: args.shadow_tolerance,
        seal: args.seal,
        refine: !args.no_refine,
        matting: args.matting,
        smooth_contour: args.smooth_contour,
        reclassify: !args.no_reclassify,
        background_model: args.background_model,
    };
    // **探索は 1 つの `CutoutResult` を返す。** 選ばれた候補は原寸で回し切った
    // ものなので、以降（キャンバス配置・書き出し・preview）はもう 1 回走らせずに
    // そのまま流す。`opts` も選ばれた候補で置き換える——`settings` と
    // `applied_bbox` は効いた値を出す規約であり、渡した値では嘘になる。
    // 影を敷くときだけ `result.image` を取り出して使い回すので mut で持つ。
    //
    // **`auto` の門が測った見立てをそのまま渡す。** 門を通らなかった実行では
    // `None` で、切り抜き側が自分で測る
    let seen = decision.seen.as_ref();
    //
    // **`--auto` は既定の 1 回を先に回し、警告が出たときだけ探索へ昇格する。**
    // 警告の無い結果はそのまま流れるので、成果物は `--auto` 無しと 1 バイトも
    // 違わない。昇格するときは 1 回目を**探索の前に手放す**——抱えたままだと
    // 24.5MP では切り抜いた画像（98MB）が探索の山にそのまま重なる
    let first = (!args.optimize).then(|| cutout_seen(&loaded.image, &opts, seen));
    // 昇格した先の結果を 1 回目と比べる物差し。**画像は抱えず、数だけ残す**
    let first_score = first.as_ref().map(optimize::score);
    let plain = first.filter(|first| {
        // `--auto` が無ければ、何が出ていてもこの結果をそのまま使う。
        // **3 軸とも明示されていれば昇格しない**——候補はいま切った 1 つ
        // だけなので、同じ切り抜きをもう 1 度回して「全候補を試したが
        // 駄目だった」と言うことになる
        !args.auto || optimize::settled(first) || args.fixed.all()
    });
    // `--auto` がモデルへ昇格したか。`settings.segment_ran` が言う
    let mut promoted = false;
    // 昇格して採った実行の、既定の 1 回のスコア。窪みの埋め戻しの下限になる
    let mut promoted_over = None;
    let (result, optimize, optimize_warning) = if let Some(result) = plain {
        (result, None, None)
    } else {
        // 表を渡し切る（借りない）。借りると候補ごとに原寸の `Constraints`
        // （24.5MP で 24MB）を複製することになる。`found.options` が
        // 「効いた設定」として返ってくるので、下の `opts` はそれで置き換わる
        //
        // 探索が動かす 3 軸の、探索前の値。`--auto` が 1 回目へ戻るときに使う
        let given = (opts.tolerance, opts.bbox, opts.background_model);
        let found = optimize::optimize(&loaded.image, opts, &args.fixed, seen)?;
        let mut report = optimize_report(&found, w, h);
        // 代入で置き換える（シャドーイングではない）。**束縛を増やすと、
        // 探索前の指示の表が関数の終わりまで生き残る**——24.5MP では
        // 選ばれた候補のものと合わせて 24.5MB を 2 本抱えることになる
        opts = found.options;
        // **`--auto` は、既定の 1 回を上回らない探索の結果を採らない**
        // （`optimize::search_beats_first`）。致命の警告どうしの順位は当てに
        // ならず、選ばれた候補が 1 回目より壊れていることがある（R3 は商品が
        // 丸ごと消え、実写のキーボードはキーの半分が消える）。`--auto` は
        // 付けないより悪い結果を返してはならないので、既定の 1 回へ戻る。
        // 自分で `--optimize` を渡した実行は選ばれた候補をそのまま受け取る——
        // あちらは「探索の答えをくれ」という指定である。
        //
        // **1 回目は抱えておかず、切り直す。** 抱えると 24.5MP では 98MB が
        // 探索の山に重なる。切り直しは決定的で、払うのは失敗した経路だけである。
        // この枝へ来るのは昇格した `--auto`（`first_score` が `Some`）か
        // `--optimize`（`None`）で、両者は併記できない
        match first_score {
            Some(before) if !optimize::search_beats_first(&before, &found.trials[found.chosen]) => {
                drop(found.result);
                (opts.tolerance, opts.bbox, opts.background_model) = given;
                // **返す 1 回目に致命の警告が残るなら、色の手がかりは尽きている。**
                // 残る手は色ではない手がかり（モデル）で、
                // `OPTIMIZE_NO_CLEAN_CANDIDATE` の hint が「--segment isnet を
                // 試してください」と言ってきた一手をここで済ませる。
                // **モデルの結果も 1 回目より良いときしか採らない**
                //
                // 探索の勝者の警告ではなく**返す結果の致命**で決める——勝者が
                // 崩れただけ（code は無い）の実行でも、返す 1 回目が外周に
                // 接していれば、モデルが要ることは変わらない。致命の無い 1 回目
                // では走らせない——色で切れてはいるので、1.5 秒を払う理由が無い
                let rescue = if before.fatal == 0 {
                    Rescue::Untried
                } else if decision.ran() {
                    Rescue::AlreadyLaid
                } else if may_promote(decision.mode, args.segment_fixed) {
                    promote_to_segment(&loaded.image, args, &mut opts, seen, &before)
                } else {
                    Rescue::Untried
                };
                // モデルを読んだ（読もうとした）なら、「--segment off なので
                // 読んでいません」はもう嘘になる
                if matches!(
                    rescue,
                    Rescue::Adopted(_) | Rescue::NotBetter | Rescue::Failed(_)
                ) {
                    segment_warnings.retain(|w| w.code != WarningCode::ModelPathIgnored);
                }
                let (rescued, returned) = match rescue {
                    Rescue::Adopted(adopted) => {
                        let adopted = *adopted;
                        promoted = true;
                        promoted_over = Some(before);
                        segment_report = Some(adopted.report);
                        segment_warnings.extend(adopted.warnings);
                        silhouette = adopted.silhouette;
                        user_marks = adopted.user_marks;
                        (Some(adopted.result), Returned::Segment)
                    }
                    Rescue::NotBetter => (None, Returned::Default(Model::NotBetter)),
                    Rescue::AlreadyLaid => (None, Returned::Default(Model::AlreadyLaid)),
                    Rescue::Failed(code) => (None, Returned::Default(Model::Failed(code))),
                    Rescue::Untried => (None, Returned::Default(Model::Untried)),
                };
                // 昇格で得た結果が無ければ、既定の 1 回を切り直す
                let result = rescued.unwrap_or_else(|| cutout_seen(&loaded.image, &opts, seen));
                report.adopted = false;
                report.returned = returned.as_str();
                let warning = found.warning.map(|w| not_adopted_warning(w, returned));
                (result, Some(report), warning)
            }
            _ => (found.result, Some(report), found.warning),
        }
    };
    // **モデルの領域の上で切った結果に、窪みがあれば埋め戻す**（`fill_bites`）。
    // 探索の候補ごとには掛けない——解き直しと同じ理由で、選ばれた 1 つだけを直す
    let mut filled_ratio = 0.0;
    let mut result = match silhouette
        .as_ref()
        .and_then(|outline| outline.bites(&result.mask))
    {
        None => result,
        Some(bites) => {
            let (filled, adopted) = fill_bites(
                &loaded.image,
                &mut opts,
                result,
                &bites,
                user_marks.as_ref(),
                seen,
                promoted_over.as_ref(),
            );
            if adopted {
                filled_ratio = round4(bites.ratio);
            }
            filled
        }
    };
    // `cutout` の報告では常に出す（0 なら埋め戻していない）。`info` は切り抜かない
    // ので、あちらの `segment` ブロックにはキーごと無い
    if let Some(report) = segment_report.as_mut() {
        report.filled_ratio = Some(filled_ratio);
    }
    // 利用者の指示だけの表はもう要らない（24.5MP で 24MB）
    drop(user_marks);
    let bbox = opts.bbox;

    // **解き直しは探索の後ろに 1 度だけ掛ける。** 探索の候補ごとに掛けると、
    // 候補の順位が解き直した後の指標で決まり、`--edge-repair` の有無で
    // `--optimize` の選ぶ設定まで変わる。選ばれた 1 つの結果だけを直す
    //
    // **`--auto` はここを必ず通る。** 区間が無ければ（警告が無い、門に当たった）
    // `repair` は 1 回目をそのまま返すので、きれいな画像の画素は動かない
    let edge_repair = if args.auto || args.edge_repair == EdgeRepairMode::Auto {
        let (repaired, outcome) =
            edge_repair::repair(&loaded.image, &opts, result, seen, &Bands::default());
        result = repaired;
        Some(edge_repair_report(&outcome))
    } else {
        None
    };

    // **hint は「いま渡された指定」から見た次の一手を言う。** 切り抜きの層は
    // `--optimize` も `--edge-repair` も知らないので、ここで差し替える
    guide_hints(
        &mut result.warnings,
        // 指定ではなく**探索が走ったか**で言う。`--auto` が昇格した実行に
        // 「--optimize を付けると」と返すと、もう済んだ手を勧めることになる。
        // **`--auto` で探索が走らなかった実行も同じ側に置く**——警告が残って
        // いるのに走らないのは 3 軸とも明示したときだけで、そこへ `--optimize` を
        // 勧めると clap が断る併記になる。言うべきは「明示を外せ」である
        optimize.is_some() || args.auto,
        args.fixed.tolerance,
        opts.constraints.is_some(),
        match &edge_repair {
            None => Repair::Off,
            Some(report) => match (report.gated_by, report.reverted_by) {
                (Some(gate), _) => Repair::Gated(gate),
                (None, Some(raised)) => Repair::Reverted(raised),
                (None, None) => Repair::Ran,
            },
        },
    );

    // **素材の出来は、元画像を手放す前に測る**（原寸の走査と、スペクトルのタイルの
    // 切り出し）。商品の領域は最終マスクの前景で、解き直し（`--edge-repair`）と
    // 窪みの埋め戻しが済んだ後のもの——`mask.*` と同じマスクである。
    //
    // **切り抜きの前に走査だけ済ませて結果を抱えておく分け方はしない。** 画像全体の
    // エッジ（24.5MP で 1.5MB）が切り抜きの山に重なり、ピーク RSS が 2〜3MB 上がった
    // （`quality::Survey` の doc）。ここは切り抜いた後で、大きな確保は元の山の内側に
    // 収まる。色の正規化を当てた実行では、正した後の画素で測る
    crate::memory::trim();
    let mut quality =
        crate::quality::measure(&loaded.image, crate::quality::Area::Mask(&result.mask));
    // 結果は書き出しまで生きる。エッジごとの集計は区間へ束ねて手放す
    quality.settle();

    // **セットの色合わせは、元画像を手放す前・回す前に掛ける。** 測るのは最終マスクの
    // 前景（解き直しと埋め戻しが済んだ後）で、動いた量は読み込んだ画素と比べる。
    // 影と反射は合わせた後の商品から作られる。`task` が無い実行はここを通らない
    let matched = task.map(|task| match_colour(task, &loaded.image, &mut result));

    // **元画像はここで手放す。** この先で元の画素を読むのは `--preview` の
    // 並べた図だけで、配置・影・書き出しはどれも切り抜いた結果のほうを使う。
    // 抱えたままだと、24.5MP では 98MB が書き出しの山（切り抜いた画像と
    // エンコードの作業域）にそのまま重なる。寸法は冒頭の `(w, h)` に取ってある
    if args.preview.is_none() {
        loaded.image = image::RgbaImage::default();
    }

    // **`--rotate auto` はここで畳む。** 新しい幾何は 1 行も書かない——
    // `subject.level_rotation` は「`--rotate` にそのまま渡せる値」として
    // 返っているので、測ったものをそのまま下の `apply_rotation` へ渡す。
    // 解決を切り抜きの後に置くのは、`--optimize` が走った実行では
    // **選ばれた候補の見立て**で決めたいからである（`result` は探索後のもの）
    let (rotate_angle, rotate_auto_warning) = resolve_rotate(args.rotate, result.subject.as_ref());

    // **指定がどう解釈されたかを最初に言う。** 以降に並ぶ警告はすべて
    // 「その設定で切り抜いた結果」についてのもので、どの設定が効いたのかを
    // 知らずに読むと、数値の読み方そのものが変わる（指示についての警告を
    // 結果の警告より先に出しているのと同じ理由で、profile はそれより更に前
    // ——指示の値そのものを決めた側である）
    let mut warnings = profile_warnings;
    warnings.extend(loaded.warnings());
    // **色の正規化の警告は読み込みの警告の続きに置く。** どちらも「以降の
    // 数値をどの色の上で測ったか」を語るもので、`color_converted` と同じ層に
    // ある。結果の警告より前に置くのは、正規化が効いたかどうかを知らずに
    // `background` や `mask` を読むと、数値の読み方そのものが変わるためである
    // （profile の警告を最初に置いているのと同じ理由）
    warnings.extend(colour.iter().flat_map(|c| c.warnings.iter().cloned()));
    warnings.extend(overwrite_warning);
    warnings.extend(manifest_warning);
    // 指示についての警告は結果の警告より先に出す。渡したものがそのまま
    // 効いていないなら、その後の数値をどう読むかが変わる
    warnings.extend(constraint_warnings);
    // モデルが迷っていることも同じ理由で先に言う。確定領域が痩せていれば、
    // 以降の数値は `--segment off` のそれに近い
    warnings.extend(segment_warnings);
    // 探索が「どれも駄目だった」と言うのも結果の警告より先である。以降に並ぶ
    // 警告はすべて**選ばれた 1 つの候補**についてのもので、それが 20 通りの
    // 中で最良だったという事実を知らずに読むと、まだ手が残っていると読める
    // （`--auto` が既定の 1 回へ戻った実行では、以降は**その 1 回**の警告で
    // ある。この警告の `data.remaining` だけが探索の選んだ候補のものになる）
    warnings.extend(optimize_warning);
    // **`--rotate auto` が効かなかったことも指示についての警告である。**
    // 渡した指示がそのまま効いていない側の話なので、結果の警告より先に置く
    // ——`rotate` ブロックが無い理由を、結果の数値を読む前に知れる位置である。
    //
    // 指示の警告の中では最後に置く。判断に使う `subject` は
    // **`--optimize` が選んだ候補のもの**なので、探索の警告より後に並べると
    // 「20 通りの中で選ばれた 1 つの見立てで測れなかった」という順に読める
    warnings.extend(rotate_auto_warning);
    warnings.append(&mut result.warnings);
    // **素材の出来は切り抜きの警告の後に置く。** 切り方の警告は kiri の中で
    // 直せる手を持つが、こちらは素材そのものの話で、直す手は kiri の外にある
    warnings.extend(quality.warnings());
    // セットの色は素材の出来のさらに後。1 枚の中の話ではなく、基準との関係である
    let (match_color, probe) = match matched {
        Some(matched) => {
            warnings.extend(matched.warnings);
            (Some(matched.report), matched.probe)
        }
        None => (None, None),
    };

    // **切り抜いてから回す。** 逆順にすると、回転が四隅に作った透過の余白が
    // 画像の外周に乗り、背景推定がその余白を背景色の標本として数える
    // （`kiri rotate` の冒頭に書いてある注意を、ここでは順序そのもので封じる）。
    //
    // キャンバスと影より前に置くのは、キャンバスへ載せるのが**回した後の**
    // 外接矩形であり、影は最終的な姿に落ちるものだからである。
    //
    // **`mask` / `background` / `subject` の座標は回す前のまま**である。
    // どれも「切り抜きがどう決まったか」を語る値で、回転はその後の配置にすぎない
    let rotation = apply_rotation(&mut result.image, rotate_angle)?;

    // **キャンバスへ載せる中身の範囲は 1 度だけ測る。** profile の段を選ぶのに
    // も配置にも同じ矩形が要り、24.5MP の全画素走査を 2 度払う理由が無い。
    // キャンバスを使わない実行では 1 度も測らない——`content_bounds` が要る
    // のは配置か段の選択のどちらかがあるときだけである
    let wants_canvas =
        args.canvas.is_some() || args.profile.is_some_and(profile::Profile::decides_canvas);
    let content = wants_canvas
        .then(|| content_bounds(&result.image))
        .flatten();
    // **profile の canvas が決まるのはここである。** 切り抜きと回転が済んで
    // いないと商品の長辺が分からない（`resolve_canvas`）
    let canvas_size = resolve_canvas(args, content, &mut warnings);

    // 長辺 1000px 換算を実寸へ掛け戻す。**基準は最終画像の長辺**なので、
    // キャンバスがあればそちらが基準になり、無ければ回した後の寸法になる。
    // 元画像の長辺で換算すると、同じ指定が --canvas や --rotate の有無で
    // 違う見た目を指す
    // **反射も同じ長辺を基準にする。** 影と別の基準を持たせると、同じ
    // 「px@1000 で 150」が 2 つのノブで違う実寸を指すことになる
    let long_side = match canvas_size {
        Some((cw, ch)) => cw.max(ch),
        None => result.image.width().max(result.image.height()),
    };
    let shadow_spec = resolve_shadow(args, long_side);
    let reflect_spec = resolve_reflect(args, long_side);
    let layers = Layers {
        shadow: shadow_spec.as_ref(),
        reflect: reflect_spec.as_ref(),
    };

    // キャンバスを使わないときは切り抜き結果をそのまま書き出す。複製すると
    // 12MP で 48MB を余分に積み、batch の並列度ぶんだけ倍になる
    let (placed, canvas, shadow, reflect) = match canvas_size {
        Some((cw, ch)) => {
            let placement =
                place_on_canvas(&result.image, content, cw, ch, args, layers, &mut warnings)?;
            (
                Some(placement.image),
                Some(placement.report),
                placement.shadow,
                placement.reflect,
            )
        }
        // **切り抜き結果の画像そのものを合成へ渡す。** 24.5MP の RGBA は
        // 98MB あり、複製する理由が無い——影も反射も画素ごとにその場で書く。
        // 取り出した後の `result.image` は空になるが、この枝では下の
        // `unwrap_or` が必ず `placed` を採るので読まれない
        None if layers.any() => {
            let mut image = std::mem::take(&mut result.image);
            let (shadow, reflect) = compose_layers(&mut image, layers);
            (Some(image), None, shadow, reflect)
        }
        None => (None, None, None, None),
    };
    // **中身の倍率は配置が決まってから測る。** 画素の倍率（`canvas.scale`）を
    // 実効解像度で割り戻す。`CANVAS_UPSCALED` が出ていれば言わない（同じ拡大を
    // 2 つの code で言わない。`Quality::output_warning` の doc）
    let output_scale = canvas.as_ref().map(|c| quality.output_scale(c.scale));
    if let Some(c) = canvas.as_ref() {
        let upscaled = warnings
            .iter()
            .any(|w| w.code == WarningCode::CanvasUpscaled);
        if !upscaled {
            warnings.extend(quality.output_warning(c.scale));
        }
    }
    let final_image = placed.as_ref().unwrap_or(&result.image);

    // 付随出力は本出力の後に書かれるので、派生のパスと重なっていないかを
    // 書き始める前に見る（`check_side_outputs` は `--output` との重なりしか
    // 見られない——多派生のパスは最終画像の寸法が決まるまで綴れない）
    let reserved: Vec<output::Reserved> = [
        (args.preview.as_deref(), "--preview"),
        (args.debug_mask.as_deref(), "--debug-mask"),
        (args.out.manifest.as_deref(), "--manifest"),
    ]
    .into_iter()
    .filter_map(|(path, flag)| path.map(|path| output::Reserved { path, flag }))
    .collect();
    // **派生の寸法を照らせるのはここが最初である。** 形式と違って、派生が
    // 実際に何 px になるかは最終画像の縦横比が決まるまで 1 つに定まらない
    // （`derivation_size_warnings` の doc）。書き出しの前に出すので、文面は
    // 形式の警告と同じ「で書きます」のままでよい
    if let Some(profile) = args.profile {
        warnings.extend(derivation_size_warnings(
            profile,
            &args.out,
            final_image.dimensions(),
        ));
    }
    crate::memory::trim();
    let (mut output_reports, save_warnings) =
        output::write_images(final_image, &loaded, &args.out, &output_plan, &reserved)?;
    warnings.extend(save_warnings);
    // 入力の座標から出力の座標への写像。最終画像の寸法と配置はここで確定している。
    //
    // **目録を書く前に足す。** 目録の `outputs[]` は結果 JSON と「まったく同じ
    // 要素」だと 03-output.md が約束している。片方にだけ載せると、その 1 文が嘘になる
    if let Some(from) = placement_of(rotation.is_some(), canvas.as_ref(), content, (w, h)) {
        let derivations = output::specs(&args.out);
        for (report, spec) in output_reports.iter_mut().zip(&derivations) {
            if let Some((source, content)) =
                from.through(final_image.dimensions(), spec.resize().as_ref())
            {
                report.source_rect = Some(source);
                report.content_rect = Some(content);
            }
        }
    }

    // **マスクは本出力の後に書く。** 先に書くと、命名や衝突の検査で落ちる実行でも
    // マスクだけが残り、「どれで落ちてもファイルは 1 つも書かれない」という
    // README の宣言が cutout でだけ破れる。マスクは `result.mask` から後でも書ける
    let debug_mask = write_debug_mask(args.debug_mask.as_ref(), &result.mask)?;

    if !args.out.dry_run {
        if let Some(path) = args.out.manifest.as_deref() {
            output::write_manifest(
                path,
                vec![crate::report::ManifestItem {
                    input: args.input.display().to_string(),
                    outputs: output_reports.clone(),
                }],
            )?;
        }
    }

    let preview = write_preview(
        args,
        preview_format,
        &loaded.image,
        &result.mask,
        final_image,
        opts.constraints.as_ref(),
        &mut warnings,
    );

    let mask = MaskReport {
        foreground_ratio: round4(result.stats.foreground_ratio),
        bbox: result.stats.bbox.map(|(x1, y1, x2, y2)| [x1, y1, x2, y2]),
        touches_edge: result.stats.touches_edge,
        separability: result.separability.map(round4),
        halo_ratio: result.diagnostics.halo_ratio.map(round4),
        edge_width: result.diagnostics.edge_width.map(round4),
        contour_roughness: result.diagnostics.contour_roughness.map(round4),
        rim_contamination: result.diagnostics.rim_contamination.map(round4),
        debug_mask,
    };
    // **合否は最後に、報告する値そのものから出す。** `mask` を組み終えてから
    // 見るので、`compliance.checks[].actual` と `mask.*` は必ず同じ数になる。
    // 書式の検査はここではなく clap（CLI）と `to_cutout_args`（spec）で
    // 済んでいる——切り抜きを回し切ってから綴り違いに気づく形にしない
    let quality = quality.report(output_scale);
    let compliance = args.fail_on.as_ref().map(|f| {
        let colour = match_color.as_ref().and_then(|m| m.delta_e_after);
        f.evaluate_in_set(&mask, Some(&quality), colour, &warnings)
    });

    let report = CutoutReport {
        schema_version: SCHEMA_VERSION,
        input: args.input.display().to_string(),
        source: Dimensions {
            width: w,
            height: h,
        },
        outputs: output_reports,
        color_space: loaded.color_space.clone(),
        color_profile: loaded.color_profile.clone(),
        color_converted: loaded.color_converted,
        dry_run: args.out.dry_run,
        background: output::background_report(
            &result.background,
            result.background_model,
            result.field_range,
            &result.residual,
        ),
        // **`--segment` を渡しても、ここはいつもどおり色から測った矩形である。**
        // モデルから測った矩形が欲しければ `info --segment` を使う——`cutout`
        // の `subject` は「切り抜きとは別に、色で見たらどこが商品か」を言う
        // 参考値であり、モデルを使ったかどうかで意味を変えない
        subject: result
            .subject
            .as_ref()
            .map(|s| output::subject_report(s, output::SUBJECT_FROM_COLOUR)),
        settings: SettingsReport {
            tolerance: opts.tolerance,
            // 指定値ではなく実際に効いた値。背景のテクスチャで自動調整が
            // 入った場合、両者は食い違う
            edge_threshold: result.edge_threshold,
            step_tolerance: opts.step_tolerance,
            shadow_tolerance: opts.shadow_tolerance,
            seal: opts.seal,
            cleanup: opts.cleanup,
            feather: opts.feather,
            despill: opts.despill,
            refine: opts.refine,
            matting: match opts.matting {
                Matting::Projection => "projection",
                Matting::Guided => "guided",
                Matting::ClosedForm => "closed-form",
            },
            smooth_contour: opts.smooth_contour,
            // 実際に効いた値。指定値は長辺 1000px 換算なので、そのままでは
            // 「実寸で何 px 均したか」を語らない
            smooth_radius_px: result.smooth_radius_px,
            reclassify: opts.reclassify,
            // 実際に効いた値。`auto` は背景の均一度を見てどちらかを選ぶので、
            // 指定値からは読めない
            background_model: result.background_model.as_str(),
            // 実際に効いた値。指定値ではなく、輪郭の粗さで持ち上がった後の値
            band_min_radius: result.band_min_radius,
            // 指定値。**選ばれた候補ではない**——探索したかどうかそのものは
            // 利用者が決める。何が選ばれたかは上の 3 つと optimize ブロックが言う
            optimize: args.optimize,
            // 同じく指定値。探索が走ったかは optimize ブロックの有無が、
            // 解き直したかは edge_repair.repaired が言う
            auto: args.auto,
            // 指定値。実際に効いたずらし量とぼかしは `shadow` ブロックのほう
            shadow: args.shadow.as_str(),
            // 同じく指定値。実際に効いた高さと隙間は `reflect` ブロックのほう
            reflect: args.reflect.as_str(),
            // 同じく指定値。効いた角度は `rotate` ブロックのほう
            // （`auto` を渡した実行では "auto" がそのまま出る）
            rotate: args.rotate.rounded(),
            // 指定値。`auto` が走らせたかどうかは次の行が言う
            // **`--auto` が自分で走らせた実行では "off" と true が並ぶ**
            // （指定は off のまま、探索で解けなかったのでモデルへ昇格した。
            // 何を返したかは `optimize.returned` が言う）
            segment: decision.mode.as_str(),
            segment_ran: decision.ran() || promoted,
            // **指定値である。** profile が実際に何を決めたかは、同じ
            // settings の他の項目と canvas ブロックが効いた値として語る。
            // 条件そのもの（長辺・背景・占有率と出典）は載せない——同じ表が
            // 結果の数だけ複製されるので、表は kiri schema が 1 度だけ配る
            profile: args.profile.map(|p| ProfileRef {
                name: p.name,
                revision: p.revision,
            }),
        },
        color: colour.as_ref().map(color_report),
        match_color,
        applied_bbox: bbox.map(|(x1, y1, x2, y2)| [x1, y1, x2, y2]),
        constraints: opts.constraints.as_ref().map(constraints_report),
        segment: segment_report,
        optimize,
        edge_repair,
        // 回した実行だけがこのブロックを持つ。`canvas` / `shadow` と同じ規約で、
        // 「回さなかった」と「回せない（古い版）」を `null` で混ぜない
        rotate: rotation,
        mask,
        quality,
        compliance,
        canvas,
        shadow,
        reflect,
        preview,
        elapsed_ms: started.elapsed().as_millis(),
        warnings,
    };
    Ok((report, probe))
}

/// 色合わせがこの項目にしたこと。
struct Matched {
    report: MatchColorReport,
    warnings: Vec<Warning>,
    /// 基準として測れたときの署名
    probe: Option<ColourProbe>,
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// セットの色合わせを 1 項目に掛ける。
///
/// `source` は切り抜きが見た画素（ICC 変換と色の正規化が済んだ後）、`result.image` は
/// 切り抜いた結果。当てるときは `result.image` をその場で書き換える。
fn match_colour(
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
fn guide_hints(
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

/// `--auto` がモデルへ昇格してよいか。**モデルがまだ走っていない実行について問う。**
///
/// `--segment off` を**書いて**いれば昇格しない（書いたなら「使うな」という
/// 指定である）。既定値の off と、門が走らせなかった `auto` は昇格してよい。
///
/// この build が推論できるか・モデルが置いてあるかは、ここでは見ない。
/// 走らせてみて断られたら昇格しないだけで、答えは同じになる
fn may_promote(mode: crate::segment::SegmentMode, segment_fixed: bool) -> bool {
    !(mode.is_off() && segment_fixed)
}

/// `--auto` がモデルへ昇格した結果。
enum Rescue {
    /// モデルの領域で切った結果が 1 回目より良かった
    Adopted(Box<Promoted>),
    /// モデルは走ったが、1 回目より良くならなかった
    NotBetter,
    /// モデルは既に走っていて（`--segment isnet`、門を通った `auto`）、
    /// 1 回目がもうその領域の上で切られている
    AlreadyLaid,
    /// 走らせようとして失敗した（モデルが壊れている、`--model-path` の先が無い）
    Failed(ErrorCode),
    /// 走らせていない。条件を満たさない（1 回目に致命が無い・`--segment off` を
    /// 書いた）か、この build に機能が無いか、モデルが置いていない
    Untried,
}

struct Promoted {
    result: CutoutResult,
    report: SegmentReport,
    /// モデルの読み込みと、不明の帯の広さについての警告
    warnings: Vec<Warning>,
    /// モデルの外形。この後の窪みの埋め戻しが使う
    silhouette: Option<crate::segment::Silhouette>,
    /// 利用者が渡した指示だけの表（モデルの領域を重ねる前のもの）
    user_marks: Option<Constraints>,
}

/// 色のフィルがモデルの外形の内側へ食い込んだ窪みを、確定前景として足して
/// 切り直す。返すのは（結果, 埋め戻しを採ったか）。
///
/// **モデルが迷っている商品で起きる。** 実写のキーボードでは、モデルは外形を
/// 正しく捉えているのにキートップを前景と言い切れず、確定前景が画像の 0.8% しか
/// 無い。残りは色が決めるので、枠と机の色が近い場所でフィルが狭い口から
/// 数十 px 食い込む。正解に対しては、商品の欠けが 1.29% → 0.33%、いちばん深い
/// えぐれが 21 → 14px（長辺 1000px 換算）になる（確定背景が 0.1 以下・8px 収縮
/// だったころの値）。
///
/// **`mask.contour_roughness` は逆に悪化する**（同じ素材・同じころで 0.39 → 0.48）。
/// あの指標は細かいギザギザを測る量で、えぐれを見ていない。埋め戻した面の縁が
/// 輪郭に足されるぶんだけ増える。だから採否を品質の重み和では決めず、
/// **致命の警告が増えないこと**だけを門にする。
///
/// 採らなかったときは元の指示へ戻して切り直す（1 回目は抱えていない。
/// `--auto` が既定の 1 回へ戻るときと同じ理由）。**採らない実行は原寸の
/// 切り抜きを 2 回余計に払う。**
///
/// `floor` は `--auto` がモデルへ昇格した実行の、既定の 1 回のスコア。
/// 埋め戻した結果がそれを上回らなければ採らない（`--auto` は付けないより
/// 悪い結果を返さない）。
fn fill_bites(
    image: &image::RgbaImage,
    opts: &mut CutoutOptions,
    result: CutoutResult,
    bites: &crate::segment::Bites,
    user_marks: Option<&Constraints>,
    seen: Option<&BackgroundSeen>,
    floor: Option<&optimize::Score>,
) -> (CutoutResult, bool) {
    let Some(laid) = opts.constraints.as_mut() else {
        return (result, false);
    };
    let before = fatal_codes(&result);
    drop(result);
    let undo = bites.mark(laid);
    // 利用者は決定。埋め戻しより上に置く
    if let Some(user) = user_marks {
        laid.overlay(user);
    }
    let filled = cutout_seen(image, opts, seen);
    // **数ではなく code で比べる。** 1 つ消えて別の 1 つが出た切り直しは、
    // 数が同じでも別の壊れ方をしている
    let no_new_fatal = fatal_codes(&filled).iter().all(|c| before.contains(c));
    // `--auto` がモデルへ昇格した実行は、既定の 1 回より良いことが採った
    // 理由である。埋め戻した後もそれが成り立っていなければならない
    let above_floor =
        floor.is_none_or(|first| optimize::improves(&optimize::score(&filled), first));
    if no_new_fatal && above_floor {
        return (filled, true);
    }
    drop(filled);
    if let Some(laid) = opts.constraints.as_mut() {
        // 利用者の印は窪みの上へ同じ値を書き直しただけなので、窪みの画素を
        // 元へ戻せば表は埋め戻す前と同じになる
        bites.unmark(laid, &undo);
    }
    (cutout_seen(image, opts, seen), false)
}

/// 結果に出た致命の警告の code（`optimize::FATAL_CODES`）。
fn fatal_codes(result: &CutoutResult) -> Vec<WarningCode> {
    result
        .warnings
        .iter()
        .map(|w| w.code)
        .filter(|c| optimize::FATAL_CODES.contains(c))
        .collect()
}

/// `--auto` が探索の結果を採らなかったとき、代わりに何を返したか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Returned {
    /// モデルの領域で切った結果
    Segment,
    /// 既定の 1 回。モデルがどうなったかを添える
    Default(Model),
}

/// 既定の 1 回を返した実行で、モデルがどうなったか。次の一手がこれで変わる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Model {
    /// 試していない。「--segment isnet を試せ」が残る
    Untried,
    /// 既に走っていて、返した 1 回がその領域の上で切られている
    AlreadyLaid,
    /// 試したが良くならなかった
    NotBetter,
    /// 試そうとして失敗した
    Failed(ErrorCode),
}

impl Returned {
    /// `optimize.returned` と警告の `data.returned` に出す綴り
    fn as_str(self) -> &'static str {
        match self {
            Returned::Segment => "segment",
            Returned::Default(_) => "default",
        }
    }

    /// モデルの領域を見た上での結果か。true なら「--segment isnet を試せ」は
    /// 済んだ手である
    fn segment_tried(self) -> bool {
        matches!(
            self,
            Returned::Segment | Returned::Default(Model::AlreadyLaid | Model::NotBetter)
        )
    }
}

/// モデルの領域を敷いて、既定の設定で切り直す。**1 回目より良いときだけ採る。**
///
/// 採ったときは `opts.constraints` をモデルの領域（に利用者の指示を重ねたもの）へ
/// 置き換えて返す——以降の解き直しと `constraints` の報告は、切った結果と同じ
/// 指示を見なければならない。採らなかったときは元の指示へ戻す。
///
/// **探索はやり直さない。** モデルの領域つきの探索は、実写（暗い机の上の黒い
/// キーボード）で tolerance 60 を選んで商品の半分を消した。色の手がかりが
/// 尽きたからモデルへ来たのであって、その上で色の許容量を振る意味は薄い。
///
/// **失敗しても実行は落とさない。** モデルが置いていない・壊れているのは
/// `--auto` を付けた利用者の誤りではなく、付けない実行なら成功している。
/// ただし**「置いていない」と「壊れている」は分ける**——前者は昇格しないだけの
/// 普通の状態（`Untried`）、後者は黙っていると気づけない（`Failed`。警告の
/// `data.segment_error` に code を載せる）。`--model-path` を書いた実行は、
/// その先が無いことも後者に数える
fn promote_to_segment(
    image: &image::RgbaImage,
    args: &CutoutArgs,
    opts: &mut CutoutOptions,
    seen: Option<&BackgroundSeen>,
    first: &optimize::Score,
) -> Rescue {
    let model = crate::cli::SegmentOpts {
        segment: crate::segment::SegmentMode::Isnet,
        model_path: args.segment.model_path.clone(),
    };
    let decision = match segment::decide(image, &model, args.border, None) {
        Ok(decision) => decision,
        Err(e) => return failed_or_untried(e.code, model.model_path.is_some()),
    };
    let segment::Decision {
        run, mut warnings, ..
    } = decision;
    let Some(run) = run else {
        return Rescue::Untried;
    };
    let (mut from_model, stats) =
        crate::segment::to_constraints(&run.probability, image.width(), image.height());
    let report = segment::report(&run, &stats);
    warnings.extend(segment::uncertain_warning(&stats));
    let silhouette = crate::segment::silhouette(&run.probability);
    // 確率の表はもう要らない。原寸の切り抜きの山に重ねない
    drop(run);
    // モデルは提案、利用者は決定（`run` の同じ箇所を参照）
    let user = opts.constraints.take();
    if let Some(user) = user.as_ref() {
        from_model.overlay(user);
    }
    opts.constraints = Some(from_model);
    let result = cutout_seen(image, opts, seen);
    if !optimize::improves(&optimize::score(&result), first) {
        opts.constraints = user;
        return Rescue::NotBetter;
    }
    Rescue::Adopted(Box::new(Promoted {
        result,
        report,
        warnings,
        silhouette,
        user_marks: user,
    }))
}

/// モデルを走らせられなかった理由を、「無いだけ」と「失敗」に分ける。
fn failed_or_untried(code: ErrorCode, explicit_path: bool) -> Rescue {
    match code {
        // この build に機能が無い。`--auto` はどの build でも同じ綴りで通る
        ErrorCode::SegmentUnavailable => Rescue::Untried,
        // 既定の置き場所に無い。モデルを取っていない利用者の普通の状態である
        ErrorCode::ModelNotFound if !explicit_path => Rescue::Untried,
        code => Rescue::Failed(code),
    }
}

/// 探索の結果を採らなかったことを、探索の警告に書き足す。
///
/// **何を返したかで次の一手が変わる。** モデルを試していなければ
/// 「--segment isnet を試せ」が残り、試した後なら残るのは範囲を直接渡すことだけ。
/// モデルの結果を返した実行に「--segment isnet を試せ」と言うと、済んだ手を
/// 勧めることになる
fn not_adopted_warning(warning: Warning, returned: Returned) -> Warning {
    const SPATIAL: &str =
        "--trimap / --fg-polygon / --bg-polygon で範囲を直接渡すか、撮り直してください";
    let (tail, hint) = match returned {
        Returned::Segment => (
            "探索の結果は採らず、モデル（isnet）が示した範囲を既定の設定で切った結果を返しました"
                .to_string(),
            Some("範囲が違っていれば、--trimap / --fg-polygon / --bg-polygon で直接渡してください"),
        ),
        Returned::Default(Model::Untried) => (
            "探索の結果は採らず、既定の設定で切った結果を返しました".to_string(),
            None,
        ),
        Returned::Default(Model::AlreadyLaid) => (
            "探索の結果は採らず、既定の設定で切った結果を返しました（モデルの範囲は敷いたまま）"
                .to_string(),
            Some(SPATIAL),
        ),
        Returned::Default(Model::NotBetter) => (
            "モデル（isnet）でも良くならなかったので、探索の結果もモデルの結果も採らず、既定の設定で切った結果を返しました"
                .to_string(),
            Some(SPATIAL),
        ),
        Returned::Default(Model::Failed(code)) => (
            format!(
                "モデル（isnet）は走らせられなかった（{}）ので、探索の結果は採らず、既定の設定で切った結果を返しました",
                code.as_str()
            ),
            Some("--segment isnet を付けて回すと、モデルを走らせられない原因が error として返ります"),
        ),
    };
    let warning = Warning {
        message: format!("{}。{tail}", warning.message),
        hint: hint.map(str::to_string).or(warning.hint),
        ..warning
    }
    .with_data("adopted", false)
    .with_data("returned", returned.as_str())
    .with_data("segment_tried", returned.segment_tried());
    match returned {
        Returned::Default(Model::Failed(code)) => warning.with_data("segment_error", code.as_str()),
        _ => warning,
    }
}

/// `--edge-repair` がこの実行で何をしたか。`guide_hints` が次の一手を選ぶのに使う。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Repair {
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
fn edge_repair_report(outcome: &edge_repair::Outcome) -> EdgeRepairReport {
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

/// 入力の矩形が最終画像（派生のリサイズ前）のどこへ写ったか。
///
/// `source` は入力の画素（両端を含む）、`dest` は最終画像の連続座標
/// （`[左端, 上端, 右端, 下端)`。画素 `x` は `[x, x + 1)` を占める）。
/// 端を連続座標で持つのは、派生のリサイズが端を画素の境目から外すからで、
/// 丸めは最後の 1 回だけにする（2 度丸めると縮小で 1px ずつずれが積む）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
    source: [u32; 4],
    dest: [f64; 4],
}

/// 切り抜きから最終画像までの写像。**回した実行では作らない**——0 度以外の
/// 回転は矩形を矩形へ写さない（`OutputReport::source_rect`）。
///
/// キャンバスが無ければ最終画像は入力と同じ格子に乗っている（影と反射は
/// 画素を足すだけで、座標を動かさない）。キャンバスがあれば、`content`
/// （切り詰めた範囲）が `canvas.offset` から `canvas.content` の寸法で置かれる。
fn placement_of(
    rotated: bool,
    canvas: Option<&CanvasReport>,
    content: Option<(u32, u32, u32, u32)>,
    (w, h): (u32, u32),
) -> Option<Placed> {
    if rotated {
        return None;
    }
    match canvas {
        None => Some(Placed {
            source: [0, 0, w - 1, h - 1],
            dest: [0.0, 0.0, f64::from(w), f64::from(h)],
        }),
        Some(c) => {
            let (x1, y1, x2, y2) = content?;
            let (ox, oy) = (f64::from(c.offset[0]), f64::from(c.offset[1]));
            Some(Placed {
                source: [x1, y1, x2, y2],
                dest: [
                    ox,
                    oy,
                    ox + f64::from(c.content[0]),
                    oy + f64::from(c.content[1]),
                ],
            })
        }
    }
}

impl Placed {
    /// 派生のリサイズを通した後の `(source_rect, content_rect)`。
    ///
    /// **`cover` で切り取られた分は入力の側も縮める。** 出力からはみ出した
    /// 範囲を `content_rect` だけ詰めると、2 つの矩形の比が拡縮の倍率を
    /// 言わなくなる。何も写らなかった（全部切り取られた）なら `None`。
    fn through(
        &self,
        image: (u32, u32),
        resize: Option<&crate::transform::resize::ResizeSpec>,
    ) -> Option<([u32; 4], [u32; 4])> {
        let (scale, crop, out) = match resize {
            None => ((1.0, 1.0), (0.0, 0.0), image),
            Some(spec) => {
                let plan = crate::transform::resize::plan(image, spec).ok()?;
                let scale = (
                    f64::from(plan.scaled.0) / f64::from(image.0),
                    f64::from(plan.scaled.1) / f64::from(image.1),
                );
                let crop = plan
                    .crop
                    .map_or((0.0, 0.0), |(x, y, _, _)| (f64::from(x), f64::from(y)));
                (scale, crop, plan.output)
            }
        };
        let mut source = [0u32; 4];
        let mut content = [0u32; 4];
        // 軸ごとに独立に解く（`exact` は縦横で倍率が違う）
        for axis in 0..2 {
            let (s0, s1) = (
                f64::from(self.source[axis]),
                f64::from(self.source[axis + 2]) + 1.0,
            );
            let k = if axis == 0 { scale.0 } else { scale.1 };
            let off = if axis == 0 { crop.0 } else { crop.1 };
            let limit = f64::from(if axis == 0 { out.0 } else { out.1 });
            let d0 = self.dest[axis] * k - off;
            let d1 = self.dest[axis + 2] * k - off;
            let (c0, c1) = (d0.max(0.0), d1.min(limit));
            if c1 <= c0 || d1 <= d0 {
                return None;
            }
            // 出力で切り取った分だけ、入力の側も同じ比で詰める
            let t = |c: f64| s0 + (c - d0) / (d1 - d0) * (s1 - s0);
            let (from, to) = (t(c0), t(c1));
            source[axis] = snap(from).floor() as u32;
            source[axis + 2] = (snap(to).ceil() as u32).max(source[axis] + 1) - 1;
            content[axis] = snap(c0).floor() as u32;
            content[axis + 2] = (snap(c1).ceil() as u32).max(content[axis] + 1) - 1;
        }
        Some((source, content))
    }
}

/// 浮動小数の割り算が整数の端を 1e-9 だけ外したものを、整数へ戻す。
/// 戻さないと、外側へ丸める `floor` / `ceil` が 1px 余計に広げる
fn snap(v: f64) -> f64 {
    let r = v.round();
    if (v - r).abs() < 1e-6 { r } else { v }
}

/// 正規化の結果を JSON のブロックへ落とす。
///
/// **丸めはここで行わない。** `Normalisation` が保持している数がすでに公開する
/// 桁になっている——同じ数が警告の `data` にも出るので、丸めを 2 箇所に置くと
/// 片方だけ桁を変えた日に 2 つの数が食い違う（`warning.rs` の `with_data` の doc）。
fn color_report(n: &normalize::Normalisation) -> ColorReport {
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
fn apply_profile(args: &CutoutArgs, warnings: &mut Vec<Warning>) -> Option<CutoutArgs> {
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
    // 「指定したのに効かない」を作らないという `cli.rs` 全体の姿勢に合う。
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
fn resolve_canvas(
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
fn derivation_size_warnings(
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

/// 探索の記録を結果 JSON へ落とす。
///
/// **矩形は原寸の画素で出す。** 探索段は縮小版で回っているが、その座標を
/// そのまま出しても `--bbox` へ写せない。候補は「どこから来た矩形か」を
/// 持っているので、原寸へ解き直せばよい。
fn optimize_report(found: &crate::cutout::Optimized, width: u32, height: u32) -> OptimizeReport {
    let source = (width, height);
    let entry = |(i, trial): (usize, &optimize::Trial)| OptimizeCandidate {
        tolerance: trial.candidate.tolerance,
        bbox: trial.candidate.bbox.map(|b| {
            let (x1, y1, x2, y2) = b.resolve(source, source);
            [x1, y1, x2, y2]
        }),
        background_model: trial.candidate.background_model.as_str(),
        stage: trial.stage.as_str(),
        foreground_ratio: round4(trial.foreground_ratio),
        touches_edge: trial.touches_edge,
        separability: trial.separability.map(round4),
        halo_ratio: trial.diagnostics.halo_ratio.map(round4),
        contour_roughness: trial.diagnostics.contour_roughness.map(round4),
        rim_contamination: trial.diagnostics.rim_contamination.map(round4),
        warnings: trial
            .warnings
            .iter()
            .map(|c| c.as_str().to_string())
            .collect(),
        collapsed: trial.collapsed,
        score: OptimizeScore {
            fatal: trial.score.fatal,
            unmeasured: trial.score.unmeasured,
            quality: round4(trial.score.quality),
            separability: round4(trial.score.separability),
        },
        chosen: i == found.chosen,
    };
    let candidates: Vec<OptimizeCandidate> = found.trials.iter().enumerate().map(entry).collect();
    OptimizeReport {
        searched_at: found.searched_at,
        chosen: candidates[found.chosen].clone(),
        candidates,
        // 探索は選んだ候補を返す。採らないと決めるのは `--auto` の側である
        adopted: true,
        returned: "search",
        elapsed_ms: found.elapsed_ms,
    }
}

/// 長辺 1000px 換算の指定を、最終画像の実寸へ掛け戻す。
///
/// `--shadow off` なら `None`。合成しない実行で仕様を組み立てても使い道が無く、
/// 「影の設定は解釈された」という事実だけが下流に残ると、どこかで誤って
/// 効いてしまう余地を作る。
fn resolve_shadow(args: &CutoutArgs, long_side: u32) -> Option<ShadowSpec> {
    if args.shadow != ShadowMode::Synth {
        return None;
    }
    let scale = f64::from(long_side) / 1000.0;
    Some(ShadowSpec {
        offset: (
            (args.shadow_offset[0] * scale).round() as i32,
            (args.shadow_offset[1] * scale).round() as i32,
        ),
        sigma: args.shadow_blur * scale,
        color: args.shadow_color,
        opacity: args.shadow_opacity,
    })
}

/// 効いた影を結果 JSON へ落とす。
fn shadow_report(spec: &ShadowSpec, bounds: &crate::transform::ShadowBounds) -> ShadowReport {
    let [r, g, b] = spec.color;
    ShadowReport {
        offset: [spec.offset.0, spec.offset.1],
        // **要求した σ ではなく、箱型の幅が実現する σ を出す。** 幅は奇数の
        // 整数しか取れず、σ が小さいと 3 回とも幅 1（恒等）に落ちる。要求値を
        // 返すと「ぼかしたと報告しているのに縁が 0→255 の段差」になる
        blur: round4(shadow::effective_sigma(spec.sigma)),
        opacity: round4(spec.opacity),
        color: format!("#{r:02X}{g:02X}{b:02X}"),
        bounds: bounds.rect,
        clipped: bounds.clipped,
    }
}

/// 長辺 1000px 換算の指定を、最終画像の実寸へ掛け戻す（反射の版）。
///
/// `--reflect off` なら `None`。`resolve_shadow` とまったく同じ約束で、
/// 合成しない実行で仕様を組み立てても使い道が無い。
fn resolve_reflect(args: &CutoutArgs, long_side: u32) -> Option<ReflectSpec> {
    if args.reflect != ReflectMode::On {
        return None;
    }
    let scale = f64::from(long_side) / 1000.0;
    Some(ReflectSpec {
        // 行数なので整数へ丸める。`as u32` は負値と桁外れを飽和で受けるが、
        // どちらも `cli::reflect_height_px` / `reflect_gap_px` が先に断る
        height: (args.reflect_height * scale).round() as u32,
        gap: (args.reflect_gap * scale).round() as u32,
        opacity: args.reflect_opacity,
    })
}

/// 効いた反射を結果 JSON へ落とす。
///
/// **`shadow_report` と違って要求値を組み替える必要が無い。** あちらは箱型の
/// 幅が実現する σ を出し直すが、こちらの高さと隙間は行数そのもので、
/// 指定した px がそのまま効く（写せる行が足りなかったことは `bounds` の
/// 高さが言う）。
fn reflect_report(spec: &ReflectSpec, bounds: &crate::transform::ReflectBounds) -> ReflectReport {
    ReflectReport {
        height: spec.height,
        gap: spec.gap,
        opacity: round4(spec.opacity),
        bounds: bounds.rect,
        clipped: bounds.clipped,
    }
}

/// 商品の下に敷く層の仕様。
///
/// **2 つを 1 つにまとめてあるのは、必ず一緒に扱われるからである。** 合成順
/// （`compose_layers`）も `--canvas --flatten` の塗り順の組み替えも、「どちらかが
/// on か」でしか分岐しない。別々に持ち回ると `place_on_canvas` の引数が 8 つになり、
/// 呼び出し側で 2 つの `Option` を取り違える余地も残る。
#[derive(Clone, Copy)]
struct Layers<'a> {
    shadow: Option<&'a ShadowSpec>,
    reflect: Option<&'a ReflectSpec>,
}

impl Layers<'_> {
    /// 敷く層が 1 つでもあるか。
    ///
    /// `--flatten` の塗り順を組み替えるかどうかがこれで決まる（`place_on_canvas`）。
    fn any(self) -> bool {
        self.shadow.is_some() || self.reflect.is_some()
    }
}

/// 商品の下へ反射と影を敷く。**層の順は「下地 → 影 → 反射 → 商品」。**
///
/// # 影を 2 つに割ってあるのはこの順序のためである
///
/// `over` は結合的だが、**層が重なる順は呼んだ順で決まる。** `shadow::synth`
/// を先に呼ぶと画像はもう「商品 over 影」になっており、その上へ反射を敷けば
/// 反射が影の下に入る。しかもアルファが混ざっているので、そこから鏡像を取ると
/// **影を写した反射**になる（影は商品の下へずれているので、反射の中で影が
/// 二重に伸びる）。
///
/// だから影は測る側（`shadow::alpha`）と敷く側（`shadow::compose`）に割り、
///
/// 1. 商品だけから影のアルファを測る（この時点の画像は商品のみ）
/// 2. 商品だけから反射を作って下へ敷く
/// 3. 測っておいた影をその下へ落とす
///
/// の順に呼ぶ。**影だけの実行は `shadow::synth` を呼ぶのとバイト一致する**
/// ——同じ 2 つの関数を同じ順で通るだけである。
fn compose_layers(
    image: &mut image::RgbaImage,
    layers: Layers<'_>,
) -> (Option<ShadowReport>, Option<ReflectReport>) {
    // **商品だけから測る。** 反射を敷いた後では材料が別物になる
    let measured = layers.shadow.map(|spec| (spec, shadow::alpha(image, spec)));

    let reflect = layers.reflect.map(|spec| {
        // 値で受けてその場に書く形（`synth` の doc）を崩さないために入れ替える。
        // 24.5MP の RGBA は 98MB あり、複製する理由が無い
        let (with_reflection, bounds) = reflect::synth(std::mem::take(image), spec);
        *image = with_reflection;
        reflect_report(spec, &bounds)
    });

    let shadow = measured.map(|(spec, (alpha, bounds))| {
        shadow::compose(image, &alpha, spec.color);
        shadow_report(spec, &bounds)
    });

    (shadow, reflect)
}

/// キャンバス配置の成果。
struct Placement {
    image: image::RgbaImage,
    report: CanvasReport,
    shadow: Option<ShadowReport>,
    reflect: Option<ReflectReport>,
}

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
fn resolve_rotate(arg: RotateArg, subject: Option<&SubjectHint>) -> (f64, Option<Warning>) {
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
fn apply_rotation(image: &mut image::RgbaImage, angle: f64) -> Result<Option<RotateReport>> {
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

/// キャンバスへ載せる中身の範囲。アルファが 0 でない画素の外接矩形。
///
/// フェザリングされた薄い縁まで含める（前景判定の 128 で切ると輪郭の階調が
/// 落ちてギザギザに戻る）。
///
/// # マスクではなく画素のアルファを見る
///
/// **`--rotate` を通った画像はマスクと同じ格子に乗っていない。** `mask` は
/// 回す前のもので、回した後の座標とは対応しない。
///
/// **回さない実行も同じ関数を通す。** 2 つの定義を持つと、同じ画像が
/// `--rotate 0` と `--rotate 90` で違う切り詰め方をされる。しかも両者は
/// 一致しない——`apply_alpha` は元画像が既に持っていた透過と小さいほうを
/// 採るので、**透過つき PNG を入力にするとマスクは立っているのに画素は
/// 透明**という画素が出る。そこはキャンバスの上で見えない余白であり、
/// 中身として数える理由が無い。
///
/// 費用はマスクから測るのと変わらない（どちらも全画素を 1 度舐める）。
///
/// `kiri lint` もアルファの外接矩形をこれで測る（`lint::alpha_bbox`）。
pub(crate) fn content_bounds(image: &image::RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (mut min, mut max) = ((u32::MAX, u32::MAX), (0u32, 0u32));
    let mut found = false;
    for (x, y, pixel) in image.enumerate_pixels() {
        if pixel.0[3] == 0 {
            continue;
        }
        found = true;
        min = (min.0.min(x), min.1.min(y));
        max = (max.0.max(x), max.1.max(y));
    }
    found.then_some((min.0, min.1, max.0, max.1))
}

/// 下地へ落としたときに**背景と見分けが付く**範囲。
///
/// `content_bounds` はアルファが 1 でも中身として数える（フェザーを切ると
/// 輪郭がギザギザに戻る、という理由がそちらに書いてある）。ところが
/// **アルファ 1 の画素を下地へ落とせば下地の色そのもの**で、書き出した
/// ファイルからは背景と区別できない。占有率を数えるときはここで測った範囲を
/// 使う——なぜそうしなければならないかは `visible_fill_correction` に書いた。
///
/// 判定は「落とした色と下地の ΔE76 が `UNIFORM_DELTA_E` を超えるか」。
/// **新しいしきい値を置かない**——これは `kiri lint` が主体を見立てるのに
/// 使っているしきい値の下限そのもので（`detect_subject` は
/// `max(外周 ΔE p90, UNIFORM_DELTA_E)` を採る）、同じ問いに 2 つ目の数を
/// 置けば書く側と見る側がまた離れる。下地を塗ったキャンバスでは外周が
/// 1 色なので p90 はほぼ 0 で、両者は同じ数になる。
///
/// 色の判定だけで測ると、ここで出る矩形は**アルファ 13〜16 で切った矩形と
/// 一致する**（合成シーン 5 枚で確認。`visible_fill_correction` の表を参照）。
/// それでもアルファのしきい値で書かないのは、見えるかどうかが商品の色に
/// 依るためである——白に近い商品はアルファ 60 でも見えない。
///
/// # 前景の芯は見えなくても数える
///
/// **床を張らないと、胴体が背景と同じ色の商品で矩形が点まで縮む。**
/// 400x400 の白地に 250,250,250 の矩形（白から ΔE 1.7）を置き、中央に
/// 20px の黒い点だけを入れた画像を `--profile amazon --tolerance 1` へ
/// 通すと、見える画素はその点だけなので占有率が 1.0 で止まり、
/// `content` が 1376x1376 ではなく **1600x1600**（余白ゼロ）になる。
///
/// そこで `FOREGROUND_THRESHOLD` 以上のアルファを持つ画素は、下地の上で
/// 見えなくても数える。**補正が受け持つのは芯の外にあるフェザーだけ**で、
/// 芯そのものを「見えない」と言い出す権限は無い——`Mask::stats` の `bbox` が
/// 同じしきい値で「商品はここにある」と答えている。
///
/// # 合成は書き出しとまったく同じ整数式で行う
///
/// `save::flatten_onto` と同じ `(fg*a + bg*(255-a) + 127) / 255` を使う。
/// 予測しているのは**書き出したファイルの画素**なので、そこと別の式で
/// 丸めると縁 1 画素ぶん答えが動きうる。キャンバスへ下地を塗る経路
/// （`canvas::over`）は切り捨てなので 1 だけ違うが、ΔE 5 の境目がそれで
/// 動くことはない。
///
/// # 外側から内へ舐める
///
/// 見える範囲は切り詰めた矩形にほぼ等しい（縁は片側 5〜6px）ので、4 回の
/// 走査はどれも数行・数列で止まる。実写 24.5MP（crop は 4025x1240 = 4.99MP）を
/// `--profile amazon` へ通した実測で、**同じ矩形を返しながら 5.42s から
/// 5.32s へ縮む**（全画素を舐める形 / 外側から舐める形。3 回の中央値）。
/// ΔE も `srgb_linear_lut` から組んで `powf` を通さない。
///
/// この形にすると補正そのものの費用は書き出しの揺れに埋もれる。同じ素材を
/// `--canvas 1600` で PNG へ書いた実測が 5.39s（補正なし）と 5.36s
/// （`--flatten`、補正あり）で、**差は取れない**（不透明な PNG のほうが
/// エンコードが軽いぶんも混ざる）。
fn visible_bounds(image: &image::RgbaImage, background: [u8; 3]) -> Option<(u32, u32, u32, u32)> {
    let lut = srgb_linear_lut();
    let linear = |v: u8| lut[usize::from(v)];
    let background_lab = linear_to_lab(background.map(linear));
    let tolerance = UNIFORM_DELTA_E as f32;

    let visible = |x: u32, y: u32| -> bool {
        let p = image.get_pixel(x, y).0;
        if p[3] >= FOREGROUND_THRESHOLD {
            return true;
        }
        let a = u32::from(p[3]);
        let mixed = [0usize, 1, 2].map(|c| {
            let v = (u32::from(p[c]) * a + u32::from(background[c]) * (255 - a) + 127) / 255;
            linear(v as u8)
        });
        delta_e76_f32(linear_to_lab(mixed), background_lab) > tolerance
    };

    let (w, h) = (image.width(), image.height());
    // 上端と下端を決めてから、その行の範囲だけで左右を決める。見える画素は
    // すべて `y1..=y2` の中にあるので、全画素を舐めた結果と同じ矩形になる
    let y1 = (0..h).find(|&y| (0..w).any(|x| visible(x, y)))?;
    let y2 = (y1..h).rev().find(|&y| (0..w).any(|x| visible(x, y)))?;
    let x1 = (0..w).find(|&x| (y1..=y2).any(|y| visible(x, y)))?;
    let x2 = (x1..w).rev().find(|&x| (y1..=y2).any(|y| visible(x, y)))?;
    Some((x1, y1, x2, y2))
}

/// 書き出したファイルが不透明になるか。**`kiri lint` がどちらの物差しで
/// 占有率を測るかがこれで決まる。**
///
/// lint はアルファが残っていればアルファの外接矩形で測り、残っていなければ
/// 色で見立てた主体で測る（`lint::measure_pixels` がそう分岐している）。
/// **書く側はその分岐に合わせる**——透過を残す実行では `content_bounds` が
/// lint の測るものとぴたり同じなので、補正すると逆に外れる。
///
/// JPEG は `--flatten` を書かなくても `save` が潰す（透過を扱えない形式へ
/// 出すときは否応なく塗る、という規約が `save::write` にある）。潰す色は
/// どちらの道でも `--background` なので、ここは形式も一緒に見る。
///
/// **派生（`--derive`）が形式を変える実行は見ていない。** 配置は 1 つしか
/// 無いのに派生ごとに透過の有無が変わりうるので、1 つの配置で両方へ
/// 合わせることは原理的にできない。ここは本出力の形式で決める。
fn writes_opaque(out: &OutputOpts) -> bool {
    out.flatten
        || out
            .format
            .or_else(|| OutputFormat::from_path(&out.output))
            .is_some_and(|f| !f.supports_alpha())
}

/// 見えない縁のぶんだけ占有率を上へ寄せる係数。補正が要らないなら `None`。
///
/// # 防いでいる失敗
///
/// **補正しないと、`--profile amazon` で書いたものが同じ amazon の `kiri lint` で
/// `fill_ratio` に落ちる。** `FILL_RATIO_MARGIN` の doc が「最も高くつく
/// 失敗」と呼んでいるものそのもので、**商品を拡大して配置したときだけ**
/// 起きる。
///
/// 原因は物差しの食い違いである。`content_bounds` が数える矩形には、
/// フェザーと境界帯のアルファが 1 から立ち上がる**見えない縁**が
/// 片側 5〜6px 含まれる。lint はそれを見られない（落とせば下地の色である）
/// ので、書いた側が狙った占有率より痩せた矩形を測る。痩せる幅は
/// **切り抜きの縁の厚み × 倍率 ÷ キャンバスの 1 辺**なので、拡大するほど
/// 効く。合成シーン（`tests/common` の `edge_scene`、濃色商品・くっきりした
/// 輪郭）を補正なしで `--profile amazon`（1600px / 占有率 0.86）へ通した実測:
///
/// | 素材の 1 辺 | 倍率 | 見えない縁(幅/高さの合計 px) | 書いたものの占有率 | kiri lint |
/// |---|---|---|---|---|
/// | 2023 | 0.99 | 11 / 10 | 0.860 | 0.876 pass |
/// | 1349 | 1.49 | 7 / 7 | 0.859 | 0.876 pass |
/// | 1011 | 1.97 | 11 / 11 | 0.849 | 0.873 pass |
/// | 506 | 3.90 | 15 / 7 | 0.842 | 0.864 pass |
/// | 300 | 6.37 | 11 / 12 | 0.820 | **0.837 fail** |
///
/// 「見えない縁」は `content_bounds` の矩形と `visible_bounds` の矩形の差で、
/// **素材の大きさに依らず 10px 前後である**（フェザー半径も境界帯も px で
/// 決まる）。だから小さい素材ほど相対的に太く、拡大率もそこで上がる。
/// `kiri lint` の列が書いたものより大きいのは、`detect_subject` が求めた
/// 矩形を 1% 外へ広げるぶん（`BBOX_MARGIN`）が乗るからで、その +0.02 と
/// `FILL_RATIO_MARGIN` の 0.01 が倍率 4 までは不足を飲む。
///
/// # なぜ余裕を広げるのでも lint を直すのでもないか
///
/// - **`FILL_RATIO_MARGIN` を広げる**: 不足は倍率に比例して増える（上の表で
///   倍率 6.4 で 0.040、倍率 10 なら 0.06 を超える）ので、**どんな定数でも
///   足りない倍率が必ずある**。しかも倍率 6 を飲む定数は、拡大しない実行の
///   商品まで一律に大きくする。
/// - **lint の閾値を下げる**: `UNIFORM_DELTA_E` は `cutout` が「背景と同じ色」
///   と言うのに使っている数そのもので、下げれば切り抜き自体が変わる。lint
///   だけに 2 つ目の数を置くのは `lint.rs` の冒頭が禁じている。そもそも
///   **アルファ 3 の画素を白へ落としたものは白であり、lint の測りは正しい。**
///
/// 誤っているのは書く側である。`--fill-ratio` のヘルプは「商品がキャンバスの
/// 何割を占めるか」と言っており、見えない縁は商品ではない。
///
/// # 採った形
///
/// **切り詰めはそのまま**（`content_bounds` のまま）で、`canvas::plan` へ渡す
/// 占有率だけを `content / visible` 倍する。`canvas.rs` には 1 行も触れない
/// ——セット統一を 1 つの数へ畳んだのと同じ作法である。倍率を決めるのは
/// content の狭いほうの軸なので、**悪いほうの軸の比を採る**（緩いほうを
/// 採ると、倍率を決める軸で足りない）。
///
/// # 残る限界
///
/// 補正後の占有率が 1.0 を超えると `min(1.0)` で止まるので、そこでは
/// 見える範囲が要求に届かない。占有率 0.98 を 300px の素材へ要求すると
/// 0.98 × 1.04 = 1.016 で止まり、見える占有率は 0.964 になる。**それでも
/// 補正前（0.945）より要求に近い**ので、この枝は黙って通す——縁はどこかに
/// 置かれなければならず、キャンバスの外へは置けない。
fn visible_fill_correction(trimmed: &image::RgbaImage, out: &OutputOpts) -> Option<f64> {
    if !writes_opaque(out) {
        return None;
    }
    let (x1, y1, x2, y2) = visible_bounds(trimmed, out.background)?;
    let widest = (
        f64::from(trimmed.width()) / f64::from(x2 - x1 + 1),
        f64::from(trimmed.height()) / f64::from(y2 - y1 + 1),
    );
    let factor = widest.0.max(widest.1);
    (factor > 1.0).then_some(factor)
}

/// 切り抜いた商品を余白ごと切り詰め、指定サイズのキャンバス中央へ配置する。
///
/// `bounds` は切り詰める範囲（`content_bounds` が決める）。**画像とマスクを
/// 一緒に受けない**のは、`--rotate` を通った画像がマスクと同じ格子に乗って
/// いないためである。
fn place_on_canvas(
    image: &image::RgbaImage,
    bounds: Option<(u32, u32, u32, u32)>,
    width: u32,
    height: u32,
    args: &CutoutArgs,
    layers: Layers<'_>,
    warnings: &mut Vec<Warning>,
) -> Result<Placement> {
    let (x1, y1, x2, y2) = bounds.ok_or_else(|| {
        Error::new(
            ErrorCode::NoForeground,
            "前景が検出されなかったためキャンバスに配置できません",
        )
        .with_hint("--tolerance を下げるか --bbox で対象範囲を指定してください")
    })?;

    let trimmed = image::imageops::crop_imm(image, x1, y1, x2 - x1 + 1, y2 - y1 + 1).to_image();

    // **影か反射があるときだけ塗る順序を組み替える。** 下地 → 影 → 反射 →
    // 商品でなければ、下に敷いた層が下地に隠れる。組み替えを両方 off の実行にも
    // 通すと、半透明の縁で 1 ずつ丸めが変わる（下地の上へ合成するか、後から
    // 下地へ落とすかの違い）
    let flatten_here = args.out.flatten && !layers.any();
    // **セット統一はここで 1 つの数に畳む。** `canvas.rs` には 1 行も触れない
    // ——狙った倍率は渡す `fill_ratio` のほうを組み替えれば出る
    // （`SetPlacement::fill_ratio` の doc に式がある）。`set` を渡さない実行では
    // `requested` が `None` で、`args.fill_ratio` をそのまま読む
    let content = (trimmed.width(), trimmed.height());
    let requested = args.set.map(|set| set.fill_ratio(content, (width, height)));
    // `plan()` は `(0, 1]` の外を `INVALID_FILL_RATIO` で断る。**断らせずに
    // 上限で止める**のは、1.0 を超えるのが誤りではなく物理だからである
    // （正方キャンバスで横長の商品に高さを与えれば横がはみ出す）。止めたことは
    // 下で `SET_SCALE_CLAMPED` が目標との差つきで言う
    let fill_ratio = match requested {
        Some(wanted) => wanted.min(1.0),
        None => args.fill_ratio,
    };
    // **見えない縁は占有率に数えない。** 要求された占有率は「見える商品が
    // キャンバスの何割を占めるか」なので、`content_bounds` が拾った縁のぶんを
    // ここで上へ寄せる（理由と実測は `visible_fill_correction`）。透過を残す
    // 実行では `None` が返り、渡す数は 1 ビットも変わらない
    let planned_ratio = match visible_fill_correction(&trimmed, &args.out) {
        Some(factor) => (fill_ratio * factor).min(1.0),
        None => fill_ratio,
    };
    let spec = CanvasSpec {
        width,
        height,
        fill_ratio: planned_ratio,
        // --flatten が指定されていれば下地を塗る。既定は透明のまま
        background: flatten_here.then_some(args.out.background),
    };
    let plan = canvas_plan(content, &spec)?;
    let mut placed = canvas_apply(&trimmed, &spec)?;

    // **止めたことは配置が決まってから言う。** 目標との差を語るには実際に
    // 得た高さが要り、それは `plan` が決めるまで綴れない。`CANVAS_UPSCALED`
    // より先に置くのは、こちらが**指示がそのまま効かなかった**側の話だから
    // である（結果についての警告より先、という `run()` の並べ方に揃える）
    if let (Some(set), Some(wanted)) = (args.set, requested) {
        if wanted > 1.0 {
            warnings.push(set_clamped(set, wanted, height, plan.content.1));
        }
    }

    let (shadow, reflect) = compose_layers(&mut placed, layers);
    if layers.any() && args.out.flatten {
        // 透明のまま置いた影・反射・商品を、改めて下地の上へ載せる。
        // 書き出し側の --flatten に任せると、影や反射のアルファが 0 の画素まで
        // 別の丸めを通り、合成なしの出力とビット一致しなくなる
        let [r, g, b] = args.out.background;
        let mut base = image::RgbaImage::from_pixel(width, height, image::Rgba([r, g, b, 255]));
        composite(&mut base, &placed, (0, 0));
        placed = base;
    }

    if plan.scale > 1.0 {
        warnings.push(
            Warning::new(
                WarningCode::CanvasUpscaled,
                format!(
                    "商品を {:.2} 倍に拡大して配置しました。元素材以上の解像度にはなりません",
                    plan.scale
                ),
            )
            .with_data("scale", round4(plan.scale)),
        );
    }

    Ok(Placement {
        image: placed,
        report: CanvasReport {
            width,
            height,
            // **効いた値を返す。** canvas ブロックは走った配置を語るもので、
            // `set` を使った実行では要求した `--fill-ratio` は読まれていない。
            // `set` を使わない実行では要求値と同じ数になる。
            //
            // **`visible_fill_correction` を掛ける前の数である。** ここが返す
            // のは「**見える商品**がキャンバスの何割を占めるか」で、補正後の
            // `planned_ratio` は見えない縁まで含めた矩形の割り当てにすぎない。
            // 補正後を返すと、`align: "bbox"` の `set` で `f_i = T` が
            // 成り立たなくなり、`set.fill_ratio` とこの数が食い違う
            // （`commands::batch` がその一致を規約として書いている）。
            // そのため `content` を `width` で割った数はこれより大きくなりうる
            // ——`content` は**置いた矩形**で、縁まで含んでいる
            fill_ratio,
            content: [plan.content.0, plan.content.1],
            offset: [plan.offset.0, plan.offset.1],
            scale: round4(plan.scale),
        },
        shadow,
        reflect,
    })
}

/// セット統一の占有率を上限で止めたことを報せる。
///
/// # これは「1 点だけ外れた異常」ではない
///
/// 「揃えた結果 1 点だけが極端に外れる」稀な事態ではなく、
/// **横長の商品では常態である。** 正方キャンバスで `align: "height"` なら
/// `f_i = T * max(1, cw/ch)` なので、`T = 0.85` では縦横比 1.18:1 を超える
/// 横長で必ず当たる。式の誤りではなく物理で、高さ `0.85*CH` を与えれば横幅は
/// `0.85*CH*(cw/ch)` を要求し、それがキャンバスの幅を越える。
///
/// だからこそ**黙って「高さが揃った」ことにしない。** `data` には要求した
/// `f_i` と使った 1.0 に加えて、**実際に得た高さと目標の差**を入れる。
/// 受け手の次の一手はそこでしか決まらない——数 px なら見過ごせるが、
/// 目標の半分しか無いならキャンバスを横長にするか `align` を変えるしかない。
fn set_clamped(set: SetPlacement, wanted: f64, canvas_height: u32, got: u32) -> Warning {
    let target = (set.target * f64::from(canvas_height)).round() as i64;
    let shortfall = target - i64::from(got);
    Warning::new(
        WarningCode::SetScaleClamped,
        format!(
            "セット統一が求めた占有率 {wanted:.3} は 1.0 を超えるので 1.0 で止めました\
             （高さは目標 {target}px に対して {got}px で、{shortfall}px 足りません）"
        ),
    )
    .with_hint(
        "正方のキャンバスに横長の商品を高さで揃えると、横がキャンバスからはみ出します。\
         canvas を横長にするか、set.fill_ratio を下げるか、set.align を bbox にしてください",
    )
    .with_data("align", set.align.as_str())
    .with_data("requested_fill_ratio", round4(wanted))
    .with_data("used_fill_ratio", 1.0)
    .with_data("target_height", target)
    .with_data("height", got)
    .with_data("height_shortfall", shortfall)
}

/// 重い処理に入る前に、付随出力（プレビュー・デバッグマスク）のパスを検証する。
///
/// 付随出力は本出力を書いた後に書かれるため、パスが衝突していると成果物を
/// 上書きしてしまう。しかも結果 JSON は上書き前の寸法とサイズを報告するので、
/// エージェントには検知できない。機械可読なレポートが嘘をつくのは致命的なので、
/// 必ず事前に弾く。
///
/// プレビューの出力形式もここで確定させる。拡張子が解釈できないまま処理を
/// 進めて最後に落ちるより、着手前に断るほうが無駄がない。
///
/// **`--manifest` もここで見る。** 目録は成果物と並ぶものなので、プレビューや
/// マスクで踏み潰してよいものではない。
///
/// `--output` との重なりを見るのは、派生の指定が無いとき——つまり `--output`
/// がそのまま書き出し先になるとき——だけである。多派生では実際のパスが最終画像の
/// 寸法が決まるまで綴れないので、その検査は `output::write_images` が担う
fn check_side_outputs(args: &CutoutArgs) -> Result<Option<OutputFormat>> {
    let against_output = !output::has_derivations(&args.out);
    let conflict = |path: &PathBuf, flag: &str| -> Result<()> {
        if against_output && path == &args.out.output {
            return Err(Error::new(
                ErrorCode::SideOutputConflict,
                format!("{flag} と --output に同じパスは指定できません"),
            )
            .with_hint("付随出力は本出力の後に書かれるため、成果物を壊します"));
        }
        output::ensure_path_writable(path, args.out.force)
    };

    // 付随出力どうしの重なりも断る。3 つのうち 2 つが同じパスなら、後に書いた
    // ほうだけが残り、結果 JSON は 2 つとも書いたと報告する
    let side: Vec<(&PathBuf, &str)> = [
        (args.debug_mask.as_ref(), "--debug-mask"),
        (args.preview.as_ref(), "--preview"),
        (args.out.manifest.as_ref(), "--manifest"),
    ]
    .into_iter()
    .filter_map(|(path, flag)| path.map(|p| (p, flag)))
    .collect();
    for (i, (path, flag)) in side.iter().enumerate() {
        for (other, other_flag) in &side[..i] {
            if path == other {
                return Err(Error::new(
                    ErrorCode::SideOutputConflict,
                    format!("{other_flag} と {flag} に同じパスは指定できません"),
                ));
            }
        }
    }

    if let Some(mask) = args.debug_mask.as_ref() {
        conflict(mask, "--debug-mask")?;
    }
    // マニフェストの上書き検査は本出力と同じ規約（dry-run では警告）なので、
    // `ensure_manifest_writable` が別に持つ。ここでは衝突だけを見る
    let Some(preview) = args.preview.as_ref() else {
        return Ok(None);
    };
    conflict(preview, "--preview")?;

    // 本出力と同じ規約で拡張子から決める。--output は解釈できない拡張子を
    // エラーにするので、こちらだけ黙って PNG にすると契約が不揃いになる
    let format = OutputFormat::from_path(preview).ok_or_else(|| {
        Error::new(
            ErrorCode::UnknownOutputFormat,
            format!("{} の拡張子から出力形式を判別できません", preview.display()),
        )
        .with_hint("--preview には avif / png / jpeg / webp のいずれかの拡張子を指定してください")
    })?;
    Ok(Some(format))
}

/// 検証用のコンタクトシートを書き出す。
///
/// 結果パネルにはキャンバス配置まで済んだ最終画像を使う。AI に見せるのは
/// 「実際に書き出されたもの」でなければ、判断が実物とずれるため。
///
/// 書き出しに失敗しても処理全体は失敗させない。プレビューは検証用の付随物で
/// あり、これを理由にエラーを返すと「成果物は書けているのにエラー」となって、
/// エージェントは再実行し、今度は OUTPUT_EXISTS で二重に詰まる。
fn write_preview(
    args: &CutoutArgs,
    format: Option<OutputFormat>,
    original: &image::RgbaImage,
    mask: &crate::cutout::Mask,
    final_image: &image::RgbaImage,
    constraints: Option<&Constraints>,
    warnings: &mut Vec<Warning>,
) -> Option<String> {
    let path = args.preview.as_ref()?;
    let format = format?;

    let spec = PreviewSpec {
        panel: args.preview_size,
        grid: !args.no_preview_grid,
    };
    let opts = SaveOptions {
        format,
        quality: 85.0,
        effort: 6,
        background: [255, 255, 255],
        flatten: false,
        // preview は成果物ではない。名乗りを付けずバイト列を動かさない
        icc: IccPolicy::None,
    };

    let written = contact_sheet(original, mask, final_image, constraints, &spec)
        .and_then(|sheet| save(path, &sheet, &opts));

    match written {
        Ok(_) => Some(path.display().to_string()),
        Err(e) => {
            warnings.push(
                Warning::new(
                    WarningCode::PreviewFailed,
                    format!(
                        "プレビューを {} に書けませんでした: {}",
                        path.display(),
                        e.message
                    ),
                )
                // 成果物そのものは書けている。エージェントが同じ引数で再実行して
                // OUTPUT_EXISTS に二重で詰まらないよう、原因の code も渡す
                .with_data("path", path.display().to_string())
                .with_data("error_code", e.code.as_str()),
            );
            None
        }
    }
}

fn write_debug_mask(path: Option<&PathBuf>, mask: &crate::cutout::Mask) -> Result<Option<String>> {
    let Some(path) = path else {
        return Ok(None);
    };
    mask.to_image().save(path).map_err(|e| {
        Error::new(
            ErrorCode::DebugMaskWriteFailed,
            format!("{} に書けません: {e}", path.display()),
        )
    })?;
    Ok(Some(path.display().to_string()))
}

/// 空間的な指示（トライマップ・マスク画像・多角形・種）を 1 つの表現へ畳む。
///
/// **入口が何であれ、内部は画素ごとの `Constraint` 1 つにする。** ここが
/// ファイルとポリゴンを知る唯一の層で、`cutout/` は畳まれた結果しか受け取らない
/// （`--bbox` の `resolve_bbox` と同じ分担）。
///
/// 入口が 1 つも渡されていなければ `None` を返す。12MP で 12MB の表を、
/// 1 画素も強制しないまま下流へ配る理由が無い。
///
/// **「渡していない」と「渡したが空だった」は別である。** 後者では表を返し、
/// `constraints` ブロックを比率 0・`sources` 空配列で出したうえ、入口ごとに
/// `CONSTRAINT_EMPTY` を添える。ブロックごと消すと、エージェントには
/// 「指示を渡し忘れた」のか「指示が空だった」のかが区別できない。
fn resolve_constraints(
    args: &CutoutArgs,
    fg_seeds: &[(u32, u32)],
    width: u32,
    height: u32,
) -> Result<(Option<Constraints>, Vec<Warning>)> {
    let nothing_given = args.trimap.is_none()
        && args.alpha_trimap.is_none()
        && args.fg_mask.is_none()
        && args.bg_mask.is_none()
        && args.fg_polygon.is_empty()
        && args.bg_polygon.is_empty()
        && fg_seeds.is_empty();
    if nothing_given {
        return Ok((None, Vec::new()));
    }

    let mut constraints = Constraints::new(width, height);
    let mut warnings = Vec::new();
    // 入口ごとに「何画素塗ったか」を覚える。0 なら渡したのに空だったので、
    // `sources` には載せず `CONSTRAINT_EMPTY` で報せる
    let mut empty: Vec<(&str, ConstraintSource)> = Vec::new();
    let mut note = |c: &mut Constraints, marked: u64, flag: &'static str, source| {
        if marked > 0 {
            c.note(source);
        } else {
            empty.push((flag, source));
        }
    };

    if let Some(path) = args.trimap.as_ref() {
        let (image, warning) = load_constraint_image(path, "--trimap", width, height)?;
        warnings.extend(warning);
        let marked = constraints.mark_by_luma(&image, |luma| {
            if luma >= TRIMAP_FOREGROUND {
                Some(Constraint::ForcedFg)
            } else if luma <= TRIMAP_BACKGROUND {
                Some(Constraint::ForcedBg)
            } else {
                None
            }
        });
        note(
            &mut constraints,
            marked,
            "--trimap",
            ConstraintSource::Trimap,
        );
    }

    // **アルファで読む入口。** 輝度で読む `--trimap` と分けてあるのは、同じ
    // ファイルが 2 通りに読まれるのを避けるためである（`ConstraintSource`）
    if let Some(path) = args.alpha_trimap.as_ref() {
        let (image, warning) = load_constraint_image(path, "--alpha-trimap", width, height)?;
        warnings.extend(warning);
        // **全画素が不透明なら断る。** そのまま読むと画像全体が確定前景になり、
        // 「指示したのに何も変わらない」ではなく「何も切り抜かれない」が起きる。
        // アルファを持たない JPEG を渡した場合がまさにこれで、黙って進めない
        if image.pixels().all(|p| p.0[3] >= ALPHA_FOREGROUND) {
            return Err(Error::new(
                ErrorCode::ConstraintAllOpaque,
                format!(
                    "--alpha-trimap {} は全画素が不透明（アルファ {ALPHA_FOREGROUND} 以上）です",
                    path.display()
                ),
            )
            .with_hint(
                "切り抜き済みの PNG を渡してください。輝度で塗ったグレー画像なら --trimap です",
            ));
        }
        let marked = constraints.mark_by_alpha(&image, |alpha| {
            if alpha >= ALPHA_FOREGROUND {
                Some(Constraint::ForcedFg)
            } else if alpha <= ALPHA_BACKGROUND {
                Some(Constraint::ForcedBg)
            } else {
                None
            }
        });
        note(
            &mut constraints,
            marked,
            "--alpha-trimap",
            ConstraintSource::AlphaTrimap,
        );
    }

    for (path, flag, kind, source) in [
        (
            args.fg_mask.as_ref(),
            "--fg-mask",
            Constraint::ForcedFg,
            ConstraintSource::FgMask,
        ),
        (
            args.bg_mask.as_ref(),
            "--bg-mask",
            Constraint::ForcedBg,
            ConstraintSource::BgMask,
        ),
    ] {
        let Some(path) = path else { continue };
        let (image, warning) = load_constraint_image(path, flag, width, height)?;
        warnings.extend(warning);
        let marked =
            constraints.mark_by_luma(&image, |luma| (luma >= MASK_THRESHOLD).then_some(kind));
        note(&mut constraints, marked, flag, source);
    }

    for (polygons, flag, kind, source) in [
        (
            &args.fg_polygon,
            "--fg-polygon",
            Constraint::ForcedFg,
            ConstraintSource::FgPolygon,
        ),
        (
            &args.bg_polygon,
            "--bg-polygon",
            Constraint::ForcedBg,
            ConstraintSource::BgPolygon,
        ),
    ] {
        if polygons.is_empty() {
            continue;
        }
        // 入口ごとに合算する。3 枚渡して 1 枚だけ画像の外だった場合は、
        // その入口は効いている
        let mut marked = 0u64;
        for polygon in polygons {
            let points = resolve_polygon(polygon, args.normalized, width, height, flag)?;
            marked += constraints.fill_polygon(&points, kind);
        }
        note(&mut constraints, marked, flag, source);
    }

    // **`--fg-seed` も指示の 1 つとして数える。** 守る画素の集合は floodfill 側の
    // 保護円と同じ（`disc_pixels` を共有している）ので挙動は変わらないが、
    // これを入れておかないと「種だけを渡した実行」で constraints が現れず、
    // エージェントは自分の指示が画像のどこを占めたのかを知る手段を持たない
    if !fg_seeds.is_empty() {
        let mut marked = 0u64;
        for &(x, y) in fg_seeds {
            marked += constraints.mark_disc(x, y, FG_SEED_RADIUS, Constraint::ForcedFg);
        }
        note(
            &mut constraints,
            marked,
            "--fg-seed",
            ConstraintSource::FgSeed,
        );
    }

    for (flag, source) in empty {
        warnings.push(
            Warning::new(
                WarningCode::ConstraintEmpty,
                format!("{flag} は 1 画素も塗りませんでした"),
            )
            .with_hint("指した領域が画像の外にあるか、マスクが空です")
            .with_data("source", source.as_str()),
        );
    }

    if let Some(conflict) = constraints.conflict() {
        let (x1, y1, x2, y2) = conflict.bbox;
        return Err(Error::new(
            ErrorCode::ConstraintConflict,
            format!(
                "確定前景と確定背景が {} 画素で重なっています（重なりの範囲 {x1},{y1} - {x2},{y2}）",
                conflict.count
            ),
        )
        .with_hint("fg と bg の指定が重なっています。片方を削ってください"));
    }
    Ok((Some(constraints), warnings))
}

/// 指示として渡された画像を読む。
///
/// **ICC 変換も EXIF も適用しない。マスクは生の画素である。** 向きを直せば
/// 「EXIF 適用後の入力画像と同じ寸法」という約束のほうが崩れるし、色を
/// 変換すれば輝度のしきい値が黙って動く。
///
/// 寸法が違えば拡縮せずに断る。伸ばして合わせると、指示した境界が実際の
/// 商品の輪郭から半画素ずつずれたまま、結果だけがそれらしく返る。
///
/// **EXIF Orientation を持つ画像は警告する。** 180 度（3）や鏡像（2/4）は
/// 寸法が変わらないので `MASK_SIZE_MISMATCH` を素通りし、指示が上下逆さまの
/// まま効く。結果の数値からは「切り抜きが下手」としか読めない失敗なので、
/// 黙って進めない。
fn load_constraint_image(
    path: &Path,
    flag: &str,
    width: u32,
    height: u32,
) -> Result<(image::RgbaImage, Option<Warning>)> {
    let loaded = load::load_with(
        path,
        &LoadOptions {
            convert_color: false,
            apply_orientation: false,
        },
    )
    // 読めなかった理由（code）はそのまま残し、どの指示のどのファイルかだけを足す。
    // 入力画像の失敗と見分けがつかないと、エージェントは入力のほうを疑い始める
    .map_err(|e| Error {
        code: e.code,
        message: format!("{flag} {}: {}", path.display(), e.message),
        hint: e.hint,
    })?;

    if loaded.width() != width || loaded.height() != height {
        return Err(Error::new(
            ErrorCode::MaskSizeMismatch,
            format!(
                "{flag} {} は {}x{} で、入力画像 {width}x{height} と寸法が違います",
                path.display(),
                loaded.width(),
                loaded.height()
            ),
        )
        .with_hint(
            "kiri info が返す width/height（EXIF 適用後）に合わせてください。自動では拡縮しません",
        ));
    }

    let warning = (loaded.exif_orientation != 1).then(|| {
        Warning::new(
            WarningCode::MaskOrientationIgnored,
            format!(
                "{flag} {} は EXIF Orientation {} を持ちますが、マスクは生の画素として読みます",
                path.display(),
                loaded.exif_orientation
            ),
        )
        .with_hint("向きを適用済みのマスクを渡してください")
        .with_data("path", path.display().to_string())
        .with_data("orientation", loaded.exif_orientation)
    });
    Ok((loaded.image, warning))
}

/// 画素座標を `--normalized` で渡す取り違えとみなす絶対値の下限。
///
/// **0.0-1.0 の外を一律に断ってはいけない。** 「bbox の外側を帯で囲む」という
/// 最も素直な指示は、帯の外周が必ず画像の縁に接するか、その外へ出る
/// （`-0.05` や `1.05` になる）。1px の丸めで指示が消えるくらいなら、
/// 範囲外はそのまま受けて充填の側で切り詰めるほうがよい。
///
/// 一方で `900` のような値は、画素座標を渡した取り違え以外にありえない。
/// 2.0 は「画像 1 枚ぶんはみ出す」までを許す線で、帯の余白としては広すぎる
/// ほどだが、桁違いの取り違えとは明らかに離れている。
const NORMALIZED_LIMIT: f64 = 2.0;

/// 多角形の頂点を画素座標に落とす。
///
/// 画像の外へ出る点は捨てない（充填の側で画像内へ切り詰める）。**頂点 1 つが
/// 1px はみ出しただけで面ごと無視するのは筋が悪い。** `--fg-seed` の
/// 「範囲外は無視」と違う扱いにしているのは、点と面で失う量が違うためである。
fn resolve_polygon(
    polygon: &Polygon,
    normalized: bool,
    width: u32,
    height: u32,
    flag: &str,
) -> Result<Vec<[f64; 2]>> {
    if !normalized {
        return Ok(polygon.points().to_vec());
    }
    // 画素座標を --normalized で渡す取り違えを検出する（resolve_bbox と同じ関門）。
    // ただし範囲外そのものは許す（上の NORMALIZED_LIMIT を参照）
    if polygon
        .points()
        .iter()
        .any(|p| p[0].abs() > NORMALIZED_LIMIT || p[1].abs() > NORMALIZED_LIMIT)
    {
        return Err(Error::new(
            ErrorCode::InvalidPolygon,
            format!(
                "--normalized 指定時、{flag} の各値は絶対値 {NORMALIZED_LIMIT:.1} 以内である必要があります"
            ),
        )
        .with_hint("画素座標で指定する場合は --normalized を外してください"));
    }
    Ok(polygon
        .points()
        .iter()
        .map(|p| [p[0] * f64::from(width), p[1] * f64::from(height)])
        .collect())
}

/// 効いた指示を結果 JSON へ落とす。
fn constraints_report(constraints: &Constraints) -> ConstraintsReport {
    let (fg, bg, unknown) = constraints.ratios();
    let (fg_pixels, bg_pixels) = constraints.counts();
    ConstraintsReport {
        sources: constraints
            .sources()
            .iter()
            .map(|s| s.as_str().to_string())
            .collect(),
        fg_ratio: round4(fg),
        bg_ratio: round4(bg),
        unknown_ratio: round4(unknown),
        fg_pixels,
        bg_pixels,
    }
}

/// 指定された bbox を画素座標に落とす。
///
/// ビジョンモデルは 0.0-1.0 の正規化座標を返すことが多いため、`--normalized` で
/// 両方を受け付ける。画像外へはみ出した分は切り詰める。
pub fn resolve_bbox(
    bbox: [f64; 4],
    normalized: bool,
    width: u32,
    height: u32,
) -> Result<(u32, u32, u32, u32)> {
    let scaled = if normalized {
        if bbox.iter().any(|v| *v > 1.0) {
            return Err(Error::new(
                ErrorCode::InvalidBbox,
                "--normalized 指定時、bbox の各値は 0.0-1.0 である必要があります",
            )
            .with_hint("画素座標で指定する場合は --normalized を外してください"));
        }
        [
            bbox[0] * f64::from(width),
            bbox[1] * f64::from(height),
            bbox[2] * f64::from(width),
            bbox[3] * f64::from(height),
        ]
    } else {
        bbox
    };

    if scaled[0] >= f64::from(width) || scaled[1] >= f64::from(height) {
        return Err(Error::new(
            ErrorCode::InvalidBbox,
            format!(
                "bbox の始点 ({:.0},{:.0}) が画像 {width}x{height} の外です",
                scaled[0], scaled[1]
            ),
        ));
    }

    // 丸めの規約は `cutout::bbox_to_pixels` が 1 箇所で持つ。`--optimize` は
    // 同じ矩形を寸法ごとに解き直すので、そこと式が分かれてはいけない
    Ok(crate::cutout::bbox_to_pixels(scaled, width, height))
}

fn resolve_point(point: [f64; 2], normalized: bool, width: u32, height: u32) -> Result<(u32, u32)> {
    let (x, y) = if normalized {
        if point[0] > 1.0 || point[1] > 1.0 {
            return Err(Error::new(
                ErrorCode::InvalidSeed,
                "--normalized 指定時、座標は 0.0-1.0 である必要があります",
            ));
        }
        (point[0] * f64::from(width), point[1] * f64::from(height))
    } else {
        (point[0], point[1])
    };

    if x >= f64::from(width) || y >= f64::from(height) {
        return Err(Error::new(
            ErrorCode::InvalidSeed,
            format!("座標 ({x:.0},{y:.0}) が画像 {width}x{height} の外です"),
        ));
    }
    Ok((x.floor() as u32, y.floor() as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--auto` がモデルへ昇格してよいのは、`--segment off` を書いていないとき。
    ///
    /// 既定値の off と、門が走らせなかった `auto` は昇格してよい（モデルが既に
    /// 走った実行は、ここへ来る前に `Rescue::AlreadyLaid` へ分かれる）。
    #[test]
    fn only_a_written_segment_off_keeps_auto_from_the_model() {
        use crate::segment::SegmentMode;
        assert!(may_promote(SegmentMode::Off, false));
        assert!(!may_promote(SegmentMode::Off, true));
        assert!(may_promote(SegmentMode::Auto, true));
        assert!(may_promote(SegmentMode::Auto, false));
    }

    /// 「置いていない」は昇格しないだけ、「壊れている」は失敗として残す。
    #[test]
    fn a_missing_model_is_not_a_failure_but_a_broken_one_is() {
        assert!(matches!(
            failed_or_untried(ErrorCode::SegmentUnavailable, false),
            Rescue::Untried
        ));
        assert!(matches!(
            failed_or_untried(ErrorCode::ModelNotFound, false),
            Rescue::Untried
        ));
        // `--model-path` を書いたのに、その先が無い
        assert!(matches!(
            failed_or_untried(ErrorCode::ModelNotFound, true),
            Rescue::Failed(ErrorCode::ModelNotFound)
        ));
        assert!(matches!(
            failed_or_untried(ErrorCode::ModelUnreadable, false),
            Rescue::Failed(ErrorCode::ModelUnreadable)
        ));
    }

    /// 済んだ手を勧めない。モデルの領域を見た後の実行に「--segment isnet を
    /// 試せ」とは言わず、試していない実行にだけ言う。
    #[test]
    fn the_warning_names_what_was_returned_and_the_next_step() {
        let base = || {
            Warning::new(WarningCode::OptimizeNoCleanCandidate, "残りました")
                .with_hint("撮り直すか、--segment isnet を試してください")
        };
        let said = |returned: Returned| {
            let w = not_adopted_warning(base(), returned);
            let data = serde_json::to_value(&w).unwrap()["data"].clone();
            (w.hint.unwrap(), data)
        };

        let (hint, data) = said(Returned::Default(Model::Untried));
        assert!(hint.contains("--segment isnet"));
        assert_eq!(data["returned"], "default");
        assert_eq!(data["segment_tried"], false);
        assert_eq!(data["adopted"], false);
        assert!(data.get("segment_error").is_none());

        for tried in [
            Returned::Segment,
            Returned::Default(Model::AlreadyLaid),
            Returned::Default(Model::NotBetter),
        ] {
            let (hint, data) = said(tried);
            assert!(!hint.contains("--segment isnet"), "{tried:?}: {hint}");
            assert_eq!(data["segment_tried"], true, "{tried:?}");
            assert_eq!(data["returned"], tried.as_str(), "{tried:?}");
        }

        let (hint, data) = said(Returned::Default(Model::Failed(ErrorCode::ModelUnreadable)));
        assert!(hint.contains("--segment isnet"), "{hint}");
        assert_eq!(data["segment_tried"], false);
        assert_eq!(data["segment_error"], "MODEL_UNREADABLE");
    }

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

    /// 中央に不透明な正方形、その外側に薄いアルファの縁を持つ画像。
    ///
    /// 縁のアルファは `alpha` で与える。既定の切り抜きが残す縁と同じ形
    /// （1 から立ち上がる階調）を、厚みだけ決めて再現する。
    fn rimmed(side: u32, core: u32, alpha: u8) -> image::RgbaImage {
        let lo = (side - core) / 2;
        image::RgbaImage::from_fn(side, side, |x, y| {
            let inside = (lo..lo + core).contains(&x) && (lo..lo + core).contains(&y);
            image::Rgba([0, 0, 0, if inside { 255 } else { alpha }])
        })
    }

    fn opts(output: &str, flatten: bool) -> OutputOpts {
        OutputOpts {
            output: PathBuf::from(output),
            format: None,
            quality: 75.0,
            effort: 6,
            max_bytes: None,
            background: [255, 255, 255],
            flatten,
            derive: Vec::new(),
            sizes: Vec::new(),
            formats: Vec::new(),
            naming: None,
            manifest: None,
            force: false,
            dry_run: true,
        }
    }

    /// **下地へ落とせば下地の色になる縁は、見える範囲に数えない。**
    ///
    /// `content_bounds` はフェザーを切らないためにアルファ 1 まで数えるので、
    /// 同じ画像で 2 つの矩形が出る。その差が `visible_fill_correction` が
    /// 直している不足そのものである。
    #[test]
    fn a_rim_that_vanishes_into_the_background_is_not_visible() {
        let img = rimmed(20, 10, 3);
        assert_eq!(content_bounds(&img), Some((0, 0, 19, 19)), "縁ごと数える");
        assert_eq!(
            visible_bounds(&img, [255, 255, 255]),
            Some((5, 5, 14, 14)),
            "白へ落とした縁が見えることになっている"
        );
    }

    /// 縁が濃ければ見える。**アルファのしきい値を固定してはいない。**
    ///
    /// 黒をアルファ 60 で白へ落とせば ΔE76 は 5 を超えるので、同じ 1 画素でも
    /// 縁の濃さで答えが変わる。ここが固定値なら、淡い商品の縁を「見える」と
    /// 数えて占有率を過大に補正する。
    #[test]
    fn a_rim_dark_enough_to_show_is_counted() {
        let img = rimmed(20, 10, 60);
        assert_eq!(visible_bounds(&img, [255, 255, 255]), Some((0, 0, 19, 19)));
    }

    /// **同じ画像でも、落とす下地が変われば答えが変わる。**
    ///
    /// 黒い縁をアルファ 45 で白へ落とすと 210 になって見えるが、暗い灰色
    /// (40,40,40) へ落とすと 33 で、ΔE76 は 3.4 しかない。芯（アルファ 255 の
    /// 黒）は同じ下地に対して ΔE 16 なので見える側に残る。**見えるかどうかは
    /// アルファではなく下地との色差で決まる**ことがここに出る。
    #[test]
    fn what_counts_as_visible_depends_on_the_background_it_falls_onto() {
        let img = rimmed(20, 10, 45);
        assert_eq!(
            visible_bounds(&img, [255, 255, 255]),
            Some((0, 0, 19, 19)),
            "白の上では縁も見える"
        );
        assert_eq!(
            visible_bounds(&img, [40, 40, 40]),
            Some((5, 5, 14, 14)),
            "暗い下地の上の黒い縁が見えることになっている"
        );
    }

    /// 見える画素が 1 つも無ければ `None`。**`content_bounds` と同じ規約**で、
    /// 呼び出し側は補正を諦める（占有率は補正前の数で決まる）。
    #[test]
    fn an_image_with_nothing_visible_has_no_visible_bounds() {
        let faint = image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 2]));
        assert!(visible_bounds(&faint, [255, 255, 255]).is_none());
        assert!(visible_fill_correction(&faint, &opts("a.jpg", false)).is_none());
    }

    /// **透過を残す実行では補正しない。** lint はそこでアルファの外接矩形で
    /// 測る（`lint::measure_pixels` の分岐）ので、`content_bounds` が測った
    /// ものとぴたり同じである。補正すると逆に外れる。
    #[test]
    fn a_transparent_output_is_not_corrected() {
        let img = rimmed(20, 10, 3);
        assert!(
            visible_fill_correction(&img, &opts("out.png", false)).is_none(),
            "PNG に補正を掛けている"
        );
        assert!(
            visible_fill_correction(&img, &opts("out.avif", false)).is_none(),
            "AVIF に補正を掛けている"
        );
    }

    /// **JPEG は `--flatten` を書かなくても補正する。** 透過を扱えない形式へ
    /// 出すときは `save` が否応なく潰すので、書き出したファイルは不透明に
    /// なり、lint は色で測る。
    #[test]
    fn an_opaque_format_is_corrected_without_an_explicit_flatten() {
        let img = rimmed(20, 10, 3);
        assert!(writes_opaque(&opts("out.jpg", false)));
        assert!(!writes_opaque(&opts("out.png", false)));
        assert!(
            writes_opaque(&opts("out.png", true)),
            "--flatten を見ていない"
        );

        let factor = visible_fill_correction(&img, &opts("out.jpg", false)).expect("補正が無い");
        // 20px の矩形のうち見えるのは 10px。両軸とも 2.0 倍
        assert!((factor - 2.0).abs() < 1e-9, "係数が合わない: {factor}");
    }

    /// **前景の芯は、下地の上で見えなくても数える。**
    ///
    /// 芯が背景と同じ色（白い商品を白へ落とす）だと、床が無ければ矩形が
    /// 見える画素だけまで縮み、補正が 1.0 で止まるほど大きくなる。
    /// 400x400 の白地に ΔE 1.7 の矩形と 20px の黒い点を置いた画像では、
    /// `content` が 1376x1376 ではなく 1600x1600（余白ゼロ）になる。
    #[test]
    fn the_foreground_core_is_counted_even_when_it_cannot_be_seen() {
        // 芯は白（下地と同じ色）でアルファ 255、縁はアルファ 3
        let img = image::RgbaImage::from_fn(20, 20, |x, y| {
            let core = (5..15).contains(&x) && (5..15).contains(&y);
            image::Rgba([255, 255, 255, if core { 255 } else { 3 }])
        });
        assert_eq!(
            visible_bounds(&img, [255, 255, 255]),
            Some((5, 5, 14, 14)),
            "色で見えない芯が数から落ちている"
        );
        let factor = visible_fill_correction(&img, &opts("out.jpg", false)).expect("補正が無い");
        assert!((factor - 2.0).abs() < 1e-9, "係数が合わない: {factor}");
    }

    /// **悪いほうの軸を採る。** `canvas::plan` の倍率は content の狭いほうの
    /// 軸で決まるので、緩いほうの比を採ると倍率を決める軸で足りない。
    #[test]
    fn the_correction_takes_the_worse_of_the_two_axes() {
        // 幅は 20 のうち 10 が見え（2.0 倍）、高さは 20 のうち 16 が見える（1.25 倍）
        let img = image::RgbaImage::from_fn(20, 20, |x, y| {
            let visible = (5..15).contains(&x) && (2..18).contains(&y);
            image::Rgba([0, 0, 0, if visible { 255 } else { 3 }])
        });
        let factor = visible_fill_correction(&img, &opts("out.jpg", false)).expect("補正が無い");
        assert!(
            (factor - 2.0).abs() < 1e-9,
            "緩いほうを採っている: {factor}"
        );
    }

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

    fn resize_to(
        width: u32,
        height: Option<u32>,
        fit: crate::transform::resize::FitMode,
    ) -> crate::transform::resize::ResizeSpec {
        crate::transform::resize::ResizeSpec {
            width: Some(width),
            height,
            fit,
            allow_upscale: false,
        }
    }

    /// 回した実行は写像を持たない。回さなければ全面が全面へ写る。
    #[test]
    fn a_rotation_drops_the_mapping() {
        assert_eq!(placement_of(true, None, None, (40, 30)), None);
        let whole = placement_of(false, None, None, (40, 30)).unwrap();
        assert_eq!(
            whole.through((40, 30), None),
            Some(([0, 0, 39, 29], [0, 0, 39, 29]))
        );
    }

    /// `cover` で切り取られた分は、入力の側も同じ比で詰める。
    #[test]
    fn a_cover_crop_narrows_the_source_as_well() {
        use crate::transform::resize::FitMode;
        // 200x100 の最終画像を 100x100 へ cover で: 倍率 1.0、左右 50px ずつ切る
        let whole = placement_of(false, None, None, (200, 100)).unwrap();
        let spec = resize_to(100, Some(100), FitMode::Cover);
        assert_eq!(
            whole.through((200, 100), Some(&spec)),
            Some(([50, 0, 149, 99], [0, 0, 99, 99]))
        );
        // 縦横で倍率の違う指定（片方だけの width で縮小）
        let spec = resize_to(100, None, FitMode::Contain);
        assert_eq!(
            whole.through((200, 100), Some(&spec)),
            Some(([0, 0, 199, 99], [0, 0, 99, 49]))
        );
    }

    /// キャンバスに置いた矩形は `offset` から `content` の寸法で写る。
    #[test]
    fn a_canvas_places_the_trimmed_rectangle() {
        let canvas = CanvasReport {
            width: 100,
            height: 100,
            fill_ratio: 0.5,
            content: [50, 25],
            offset: [25, 37],
            scale: 0.25,
        };
        let placed =
            placement_of(false, Some(&canvas), Some((10, 20, 209, 119)), (400, 300)).unwrap();
        assert_eq!(
            placed.through((100, 100), None),
            Some(([10, 20, 209, 119], [25, 37, 74, 61]))
        );
    }

    #[test]
    fn pixel_coordinates_pass_through() {
        let b = resolve_bbox([10.0, 20.0, 300.0, 400.0], false, 800, 600).unwrap();
        assert_eq!(b, (10, 20, 300, 400));
    }

    #[test]
    fn normalized_coordinates_are_scaled() {
        let b = resolve_bbox([0.1, 0.25, 0.5, 0.75], true, 1000, 800).unwrap();
        assert_eq!(b, (100, 200, 500, 600));
    }

    #[test]
    fn a_bbox_larger_than_the_image_is_clipped() {
        let b = resolve_bbox([10.0, 10.0, 9999.0, 9999.0], false, 100, 50).unwrap();
        assert_eq!(b, (10, 10, 99, 49));
    }

    #[test]
    fn a_bbox_starting_outside_the_image_is_an_error() {
        let err = resolve_bbox([500.0, 10.0, 600.0, 40.0], false, 100, 50).unwrap_err();
        assert_eq!(err.code.as_str(), "INVALID_BBOX");
        assert_eq!(err.exit_code(), 2);
    }

    #[test]
    fn normalized_values_above_one_are_rejected() {
        // 画素座標を --normalized で渡す取り違えを検出する
        let err = resolve_bbox([120.0, 80.0, 900.0, 1400.0], true, 1600, 2000).unwrap_err();
        assert_eq!(err.code.as_str(), "INVALID_BBOX");
        assert!(err.hint.unwrap().contains("--normalized"));
    }

    #[test]
    fn points_resolve_in_both_coordinate_systems() {
        assert_eq!(
            resolve_point([120.0, 80.0], false, 200, 200).unwrap(),
            (120, 80)
        );
        assert_eq!(
            resolve_point([0.5, 0.25], true, 200, 400).unwrap(),
            (100, 100)
        );
    }

    #[test]
    fn a_point_outside_the_image_is_an_error() {
        let err = resolve_point([200.0, 10.0], false, 100, 100).unwrap_err();
        assert_eq!(err.code.as_str(), "INVALID_SEED");
    }

    fn polygon(values: &[f64]) -> Polygon {
        Polygon::from_values(values).unwrap()
    }

    #[test]
    fn polygon_coordinates_resolve_in_both_systems() {
        let square = polygon(&[10.0, 20.0, 30.0, 20.0, 30.0, 40.0]);
        assert_eq!(
            resolve_polygon(&square, false, 100, 100, "--fg-polygon").unwrap(),
            [[10.0, 20.0], [30.0, 20.0], [30.0, 40.0]]
        );
        let normalized = polygon(&[0.1, 0.25, 0.5, 0.25, 0.5, 0.75]);
        assert_eq!(
            resolve_polygon(&normalized, true, 1000, 800, "--fg-polygon").unwrap(),
            [[100.0, 200.0], [500.0, 200.0], [500.0, 600.0]]
        );
    }

    /// 画素座標を `--normalized` で渡す取り違えを検出する。
    #[test]
    fn normalized_polygon_values_far_outside_the_range_are_rejected() {
        let err = resolve_polygon(
            &polygon(&[120.0, 80.0, 900.0, 80.0, 900.0, 1400.0]),
            true,
            1600,
            2000,
            "--fg-polygon",
        )
        .unwrap_err();
        assert_eq!(err.code.as_str(), "INVALID_POLYGON");
        assert_eq!(err.exit_code(), 2);
        assert!(err.hint.unwrap().contains("--normalized"));
    }

    /// **正規化座標でも 0.0-1.0 の外は通す。** bbox の外側を帯で囲む指示は、
    /// 帯の外周が画像の縁に接するか、その外へ出る（`-0.05` / `1.05`）。
    /// そこを断ると、いちばん素直な書き方が端で使えなくなる。
    #[test]
    fn a_normalized_polygon_may_reach_just_outside_the_image() {
        let band = polygon(&[-0.05, -0.05, 1.05, -0.05, 1.05, 0.30, -0.05, 0.30]);
        let points = resolve_polygon(&band, true, 1000, 800, "--bg-polygon").unwrap();
        assert_eq!(points[0], [-50.0, -40.0]);
        assert_eq!(points[2], [1050.0, 240.0]);
    }

    /// 画像の外へ出る頂点は、点と違って**面ごと捨てない**。
    ///
    /// `--fg-seed` は範囲外を無視するが、頂点 1 つが 1px はみ出しただけで
    /// 面が消えるのは失うものが大きすぎる。切り詰めは充填の側が行う。
    #[test]
    fn a_polygon_reaching_outside_the_image_is_not_refused() {
        let outside = polygon(&[-0.0, 0.0, 9999.0, 0.0, 9999.0, 9999.0]);
        assert!(resolve_polygon(&outside, false, 100, 50, "--bg-polygon").is_ok());
    }
}
