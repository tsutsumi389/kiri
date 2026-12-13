//! `kiri cutout` — 背景を透過して商品を切り抜く。
//!
//! bbox は任意。未指定なら全自動で判定する。単色背景に限定したことで自動判定が
//! 成立するため、AI エージェントは「全件の座標を出す」のではなく「結果の JSON を
//! 見て、失敗した数枚だけを救済する」役割を担える。

mod canvas;
mod colour;
mod constraints;
mod hints;
mod layers;
mod placement;
mod profile_args;
mod rescue;
mod side_outputs;
mod tilt;

use std::time::Instant;

use crate::cli::CutoutArgs;
use crate::color::normalize;
use crate::commands::output::{self, round4};
use crate::commands::segment;
use crate::cutout::edge_repair::{self, Bands, EdgeRepairMode};
use crate::cutout::optimize;
use crate::cutout::{CutoutOptions, Matting, cutout_seen};
use crate::error::Result;
use crate::image_io::load;
use crate::profile;
use crate::report::{
    CutoutReport, Dimensions, MaskReport, ProfileRef, SCHEMA_VERSION, SettingsReport,
};
use crate::warning::WarningCode;

use canvas::place_on_canvas;
use colour::{color_report, match_colour};
use constraints::{constraints_report, resolve_constraints, resolve_point};
use hints::{Repair, edge_repair_report, guide_hints};
use layers::{Layers, compose_layers, resolve_reflect, resolve_shadow};
use placement::placement_of;
use profile_args::{apply_profile, derivation_size_warnings, resolve_canvas};
use rescue::{
    Model, Rescue, Returned, fill_bites, may_promote, not_adopted_warning, optimize_report,
    promote_to_segment,
};
use side_outputs::{check_side_outputs, write_debug_mask, write_preview};
use tilt::{apply_rotation, resolve_rotate};

pub(crate) use canvas::content_bounds;
pub use colour::{ColourProbe, ColourTask, ProbeRecord, colour_proxy};
pub use constraints::resolve_bbox;

pub fn run(args: &CutoutArgs) -> Result<CutoutReport> {
    run_in_set(args, None).map(|(report, _)| report)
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
                    outputs: crate::report::OrderedJson::of(&output_reports),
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
