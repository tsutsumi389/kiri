//! `kiri batch` — 仕様ファイルに従って複数の画像を一括処理する。
//!
//! 1 件の失敗で全体を止めない。数百点を回すバッチでは、失敗した項目を報告しつつ
//! 残りを処理し切るほうが有用であるため。失敗があれば終了コードで知らせる。

use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use rayon::prelude::*;

use crate::batch::{self, BatchItem, ItemSettings};
use crate::cli::{
    BatchArgs, ColorOpts, CutoutArgs, OutputOpts, Polygon, RotateArg, SegmentOpts, parse_hex_color,
    parse_size,
};
use crate::color::match_color;
use crate::color::normalize::NormalizeMode;
use crate::commands::batch_compose::Plan;
use crate::commands::batch_state::{FileHashes, Fnv64, Measured, State, Survey, spell};
use crate::commands::cutout::{ColourProbe, ColourTask};
use crate::commands::{cutout, output};
use crate::compliance::FailOn;
use crate::cutout::{
    BackgroundModel, CutoutOptions, DEFAULT_BORDER, Matting, OptimizeFixed, see_background,
};
use crate::error::{Error, ErrorCode, Result};
use crate::image_io::OutputFormat;
use crate::image_io::derive::DeriveSpec;
use crate::image_io::load;
use crate::panic_guard;
use crate::profile::{self, ExplicitOptions, PROFILE_NAMES};
use crate::report::{
    BatchItemReport, BatchReport, ErrorBody, ItemCompose, ItemResult, ManifestItem, MatchColorView,
    ReferenceSelectionReport, SCHEMA_VERSION, SetColorReport, SetPlacementReport, SetReport,
    SpreadReport,
};
use crate::segment::SegmentMode;
use crate::transform::reflect::ReflectMode;
use crate::transform::shadow::ShadowMode;
use crate::warning::{Warning, WarningCode};

/// 「処理は成功したが規格に達しなかった」項目の綴り。
///
/// `"ok"` / `"error"` の 2 値に足す 3 つ目で、**`succeeded` と `failed` の
/// どちらの定義も動かさない。**
pub const REJECTED: &str = "rejected";

pub fn run(args: &BatchArgs) -> Result<BatchReport> {
    let started = Instant::now();
    let spec = batch::load(&args.spec)?;
    let base = batch::base_dir(&args.spec, args.base_dir.as_deref());
    // **組むひな形は 1 枚も切り抜く前に全項目ぶん解く**（`batch_compose` の doc）。
    // 項目ごとの上書きの誤りも、ここで spec の誤りとして断る
    let compose = Plan::new(&spec, &base)?;
    // **1 件も処理する前に目録の上書き可否を問う。** 書き終えてから断ると、
    // 数百点を書いた後に `OUTPUT_EXISTS` が `Err` として返り、`BatchReport` が
    // 丸ごと捨てられる——利用者に残るのはエラー 1 行だけで、何枚書かれたのかも
    // どれが成功したのかも返らない。convert / resize / rotate / cutout の 4 つが
    // `run()` の先頭で問うているのと同じ位置に揃える
    let manifest_warnings: Vec<Warning> =
        output::ensure_manifest_writable(args.manifest.as_deref(), args.force, args.dry_run)?
            .into_iter()
            .collect();

    // **記録も 1 件も処理する前に開く。** 読めない記録や書けない置き場所を
    // 数百点の後で知っても、そこまでの記録は残らない
    if let (Some(state), Some(manifest)) = (args.state.as_deref(), args.manifest.as_deref()) {
        if state == manifest {
            return Err(Error::new(
                ErrorCode::SideOutputConflict,
                format!(
                    "--state と --manifest が同じパス {} を指しています",
                    state.display()
                ),
            ));
        }
    }
    let state = args
        .state
        .as_deref()
        .map(|path| State::open(path, args.dry_run))
        .transpose()?;
    let hashes = FileHashes::default();

    // **プールは 1 本だけ建てて 2 つの pass で使い回す。** 2 本建てると
    // `--jobs` の意味が「同時に走る件数」から「pass ごとの上限」へ静かに
    // 変わる。`jobs == 1` では建てない——1 スレッドのプールで回すのと結果は
    // 同じだが、費用を払う理由が無い
    let pool = if args.jobs == 1 {
        None
    } else {
        Some(
            rayon::ThreadPoolBuilder::new()
                .num_threads(args.jobs)
                .build()
                .map_err(|e| Error::new(ErrorCode::ThreadPoolFailed, e.to_string()))?,
        )
    };

    // **pass 1。** `--dry-run` でも走る（`--max-bytes` の品質探索が dry-run でも
    // 走るのと同じ規約で、1 バイトも書かずに「何が起きるか」を返すのが
    // その旗の約束である）
    //
    // **測った見立ては記録に持たせ、前回と同じ材料の項目は測り直さない**（`Surveys`）。
    // `set` のある spec は、全点が前回のままでも目標と色の基準を決めるために
    // 全点を decode していた（60 点で 2.1 秒）
    let surveys = Surveys::new(&spec, &base, state.as_ref(), &hashes);
    let (set, set_warnings) = resolve_set(&spec, &base, pool.as_ref(), &surveys);

    // **`set` の目標は指紋に入れる。** 中央値で決めた T は全点で決まるので、
    // 1 枚の差し替えで T が動けば全点の指紋が変わり、セット全体がやり直しになる。
    // 古い T で書いた項目を飛ばすと、揃えたはずのセットに 2 つの基準が混ざる
    let placement = set.as_ref().map(|s| s.placement);
    // 項目の位置。`compose` の計画は spec の並びで持っている
    let index_of = |item: &BatchItem| -> usize {
        spec.items
            .iter()
            .position(|i| std::ptr::eq(i, item))
            .expect("spec の項目")
    };
    let fingerprint = |item: &BatchItem| -> Option<u64> {
        state.as_ref()?;
        let fp = item_fingerprint(&base, item, &spec.defaults, placement, &hashes)?;
        // **組むひな形も指紋に入れる。** layout・上書き・素材・字体のファイルの
        // どれかが動けば、その項目は切り抜きからやり直す
        match compose.as_ref() {
            None => Some(fp),
            Some(plan) => Some(mix(
                fp,
                &[&plan.fingerprint(index_of(item), &hashes)?.to_le_bytes()],
            )),
        }
    };
    let unchanged = |item: &BatchItem, fp: Option<u64>| -> bool {
        match (state.as_ref(), fp) {
            (Some(state), Some(fp)) => {
                let output = batch::resolve(&base, &item.output).display().to_string();
                state.unchanged(&output, fp).is_some()
            }
            _ => false,
        }
    };

    let process = |item: &BatchItem,
                   task: Option<ColourTask<'_>>,
                   fp: Option<u64>|
     -> (BatchItemReport, Option<ColourProbe>) {
        let input = batch::resolve(&base, &item.input);
        let output = batch::resolve(&base, &item.output);
        let settings = item.settings.merged_over(&spec.defaults);
        let output_key = output.display().to_string();

        let is_reference = matches!(task, Some(ColourTask::Reference { .. }));
        // **前回と同じ項目は処理しない。** 前回の結果をそのまま返す
        if let (Some(state), Some(fp)) = (state.as_ref(), fp) {
            if let Some(record) = state.unchanged(&output_key, fp) {
                // 前回の記録に見立てが無ければ（Phase 51 より前の記録）、今回測った
                // ものを書き足す。次の実行で測り直さずに済む
                state.amend(&output_key, surveys.get(index_of(item)), None);
                let report = BatchItemReport {
                    input: input.display().to_string(),
                    output: output_key,
                    status: if record.status == REJECTED {
                        REJECTED
                    } else {
                        "ok"
                    },
                    skipped: true,
                    result: Some(ItemResult::Recorded(record.result.clone())),
                    compose: record.compose.clone().map(ItemCompose::Recorded),
                    error: None,
                };
                return (report, None);
            }
        }
        // 前回この記録の下で書き終えた出力先は、kiri 自身が書いたものなので
        // `--force` が無くても上書きする。変えた項目を流し直すたびに `--force` を
        // 要ると、変えていない項目の保護まで外すことになる
        let force = args.force || state.as_ref().is_some_and(|s| s.knows(&output_key));

        // **1 項目ずつ panic を囲む。** 囲まないと、1 枚の素材が kiri の不具合を
        // 踏んだだけで実行全体が落ち、それまでに書いた数百点の報告も消える。
        // 囲めばその項目だけが `INTERNAL_ERROR` で落ち、他の失敗と同じ形で
        // `results[]` に並ぶ
        let outcome = panic_guard::catch(|| {
            to_cutout_args(&base, &input, &output, &settings, force, args.dry_run).and_then(
                |mut args| {
                    attach_set(&mut args, placement)?;
                    cutout::run_in_set(&args, task)
                },
            )
        });
        let (outcome, probe) = match outcome {
            Ok((report, probe)) => (Ok(report), probe),
            Err(e) => (Err(e), None),
        };

        let report = match outcome {
            Ok(report) => {
                // **切り抜けた項目だけを組む。** 差し込む切り抜きが無ければ組めない
                let composed = compose
                    .as_ref()
                    .map(|plan| plan.run(index_of(item), force, args.dry_run));
                let cutout_rejected = report.compliance.as_ref().is_some_and(|c| !c.passed);
                // **組めなかった 1 枚があれば、項目は失敗である。** 頼まれた成果物が
                // 揃っていないので `succeeded` に数えず、記録もしない（次の実行で
                // やり直す）。理由は最初に失敗した 1 枚の error が言う
                let compose_error = composed.iter().flatten().find_map(|c| c.error.clone());
                let compose_rejected = composed.iter().flatten().any(|c| c.status == REJECTED);
                BatchItemReport {
                    input: input.display().to_string(),
                    output: output_key,
                    // **不合格も `result` を通常どおり入れる。** 処理は成功していて
                    // 成果物も書かれているので、`status` の綴りだけで区別する
                    status: if compose_error.is_some() {
                        "error"
                    } else if cutout_rejected || compose_rejected {
                        REJECTED
                    } else {
                        "ok"
                    },
                    skipped: false,
                    result: Some(ItemResult::fresh(report)),
                    compose: composed.map(ItemCompose::Fresh),
                    error: compose_error,
                }
            }
            Err(e) => BatchItemReport {
                input: input.display().to_string(),
                output: output_key,
                status: "error",
                skipped: false,
                result: None,
                compose: None,
                error: Some(ErrorBody::from(&e)),
            },
        };
        // **書き終えたらすぐ記録する。** 実行が途中で止まっても、ここまでの
        // 項目は次の実行で飛ばせる
        if let (Some(state), Some(fp)) = (state.as_ref(), fp) {
            let reference = probe
                .as_ref()
                .filter(|_| is_reference)
                .map(ColourProbe::to_record);
            state.record(fp, &report, surveys.get(index_of(item)), reference);
        }
        (report, probe)
    };

    // **色を揃えるセットは、基準の項目を先に 1 つだけ処理する。** 基準は動かさない
    // ので、その 1 回で書き出しまで済む。残りは基準の署名（8KB）を受け取って
    // 1 回ずつ通る——全点を 2 度切り抜くことも、切り抜いた画像を抱えることもしない。
    // 色を揃えない spec（`colour` が `None`）は、これまでと同じ 1 本の map を通る
    let colour = spec.colour_plan().map(|(mode, index)| {
        let choice = match index {
            Some(index) => ReferenceChoice {
                index,
                source: "specified",
                pick: None,
            },
            None => pick_reference(&spec, &base, pool.as_ref(), &surveys),
        };
        (mode, choice)
    });
    let mut colour_warnings = Vec::new();
    let results: Vec<BatchItemReport> = match colour.as_ref() {
        None => map_items(pool.as_ref(), &spec.items, |item| {
            process(item, None, fingerprint(item)).0
        }),
        Some(&(mode, ref choice)) => {
            let index = choice.index;
            let reference_item = &spec.items[index];
            let reference_input = batch::resolve(&base, &reference_item.input)
                .display()
                .to_string();
            // 基準の指紋は「基準として処理した」ことまで含める（`match_color` の
            // 役が変わると結果 JSON が変わる）
            let reference_fp = fingerprint(reference_item)
                .map(|fp| mix(fp, &[b"reference", mode.as_str().as_bytes()]));
            // **基準も `--jobs` の池の中で回す。** 外で呼ぶと、切り抜きの中の並列が
            // 既定の池（全コア）で走り、この 1 件だけ `--jobs` の上限を破る
            // **基準も `--jobs` の池の中で回す。** 外で呼ぶと、切り抜きの中の並列が
            // 既定の池（全コア）で走り、この 1 件だけ `--jobs` の上限を破る
            let (reference_report, mut probe) = in_pool(pool.as_ref(), || {
                process(
                    reference_item,
                    Some(ColourTask::Reference {
                        input: &reference_input,
                    }),
                    reference_fp,
                )
            });
            // 基準を測れたか。飛ばした基準は前回の結果が言う
            let mut measured = if reference_report.skipped {
                reference_report
                    .result
                    .as_ref()
                    .and_then(ItemResult::match_color)
                    .is_some_and(|m| m.status == "reference")
            } else {
                probe.is_some()
            };
            // 残りの項目の指紋は、基準の指紋と「基準を測れたか」に依る。基準を
            // 差し替えれば全点がやり直しになり、前回測れなかった基準が今回
            // 測れたなら、色を寄せずに書いた項目もやり直しになる
            let item_fp = |item: &BatchItem, measured: bool| {
                fingerprint(item).map(|fp| {
                    mix(
                        fp,
                        &[
                            b"item",
                            mode.as_str().as_bytes(),
                            &reference_fp.unwrap_or(0).to_le_bytes(),
                            &[u8::from(measured)],
                        ],
                    )
                })
            };
            // **基準を飛ばしても、他に処理する項目があれば署名は要る。** 書き出さずに
            // 基準をもう 1 度切り抜いて測る（1 枚ぶんの費用）。全点が飛ばせる
            // 実行では回さない
            if measured && probe.is_none() {
                let others_pending = spec
                    .items
                    .iter()
                    .enumerate()
                    .any(|(i, item)| i != index && !unchanged(item, item_fp(item, true)));
                if others_pending {
                    let output = batch::resolve(&base, &reference_item.output)
                        .display()
                        .to_string();
                    // **前回の記録に基準の署名があれば、切り抜き直さない。** 基準を
                    // 飛ばせたということは、指紋（入力・設定・基準の役）が前回と
                    // 同じなので、切り抜き直しても同じ署名になる
                    let recorded = state
                        .as_ref()
                        .and_then(|s| s.reference_probe(&output))
                        .and_then(ColourProbe::from_record);
                    probe = match recorded {
                        Some(recorded) => Some(recorded),
                        None => {
                            let fresh = in_pool(pool.as_ref(), || {
                                reference_probe(&base, &spec, index, placement, &reference_input)
                            });
                            // 次の実行のために書き足す
                            if let (Some(state), Some(p)) = (state.as_ref(), fresh.as_ref()) {
                                state.amend(&output, None, Some(p.to_record()));
                            }
                            fresh
                        }
                    };
                    measured = probe.is_some();
                }
            }
            if !measured {
                colour_warnings.push(colour_not_measured(&reference_input, &reference_report));
            }
            // 並びを保つため、基準の席には番号だけを置いて後で差し替える
            let indexed: Vec<(usize, &BatchItem)> = spec.items.iter().enumerate().collect();
            let run = |&(i, item): &(usize, &BatchItem)| -> Option<BatchItemReport> {
                if i == index {
                    return None;
                }
                let task = probe.as_ref().map(|reference| ColourTask::Against {
                    reference,
                    input: &reference_input,
                    apply: mode == batch::MatchColor::Apply,
                });
                Some(process(item, task, item_fp(item, measured)).0)
            };
            let rest: Vec<Option<BatchItemReport>> = match pool.as_ref() {
                None => indexed.iter().map(run).collect(),
                Some(pool) => pool.install(|| indexed.par_iter().map(run).collect()),
            };
            let mut reference_report = Some(reference_report);
            rest.into_iter()
                .map(|r| {
                    r.or_else(|| reference_report.take())
                        .expect("基準の席は 1 つ")
                })
                .collect()
        }
    };

    let failed = results.iter().filter(|r| r.status == "error").count();
    let rejected = results.iter().filter(|r| r.status == REJECTED).count();
    let with_warnings = results
        .iter()
        .filter(|r| {
            r.result.as_ref().is_some_and(ItemResult::has_warnings)
                || r.compose.as_ref().is_some_and(ItemCompose::has_warnings)
        })
        .count();

    // **セット統一の報告は指示についてのもの**なので、書き出しの結果より先に
    // 並べる（`cutout::run` が指示の警告を結果の警告より先に置くのと同じ）
    let mut warnings = set_warnings;
    warnings.extend(colour_warnings);
    warnings.extend(manifest_warnings);
    warnings.extend(state.as_ref().and_then(State::warning));
    warnings.extend(write_manifest(args, &results, failed)?);

    let placement = set.map(|set| SetPlacementReport {
        align: set.placement.align.as_str(),
        // **丸めない。** `align: "bbox"` では `f_i = T` なので、ここと
        // `results[].result.canvas.fill_ratio` は同じ 1 つの数である。片方だけを
        // 小数第 4 位で畳むと、受け手が等値で比べたときに食い違う。
        // `canvas.fill_ratio` は要求値を丸めずに返す側なので、こちらも丸めない
        fill_ratio: set.placement.target,
        source: set.source,
        measured: set.measured,
        // **止まった件数は pass 2 を終えてからしか数えられない。** `f_i` は
        // 切り抜いた後の寸法で決まるので、pass 1 には分からない
        clamped: results
            .iter()
            .filter(|r| {
                r.result
                    .as_ref()
                    .is_some_and(|c| c.has_warning(WarningCode::SetScaleClamped))
            })
            .count(),
    });
    let match_color = colour
        .as_ref()
        .and_then(|(mode, choice)| set_colour_report(*mode, choice, &results));
    // 大きさも色も効かなかった実行では、`set` はキーごと現れない
    let set = (placement.is_some() || match_color.is_some()).then_some(SetReport {
        placement,
        match_color,
    });

    Ok(BatchReport {
        schema_version: SCHEMA_VERSION,
        spec: args.spec.display().to_string(),
        total: results.len(),
        // **不合格は成功に数える。** 処理は通っていて成果物も書かれており、
        // `succeeded` は「書けた件数」である。人が見るべき件数は `rejected` が
        // 別に言う
        succeeded: results.len() - failed,
        failed,
        rejected,
        with_warnings,
        skipped: results.iter().filter(|r| r.skipped).count(),
        dry_run: args.dry_run,
        set,
        warnings,
        elapsed_ms: started.elapsed().as_millis(),
        results,
    })
}

/// 色の基準にする項目と、その出所。
struct ReferenceChoice {
    index: usize,
    /// `specified`（`set.color_reference` で名指し）/ `auto`（kiri が選んだ）/
    /// `first`（自動で選ぼうとしたが、測れなかったか、どの候補にも寄せられる項目が
    /// 無く、先頭に落とした）
    source: &'static str,
    pick: Option<match_color::Pick>,
}

/// 色の基準を自動で選ぶ（`set.color_reference` を省いたか `"auto"`）。
///
/// **切り抜かずに測る**（[`cutout::colour_proxy`]）。全点を読み込んで背景を推定する
/// 分だけ掛かるが、切り抜きは 1 度しか回らない。`--dry-run` でも走る（pass 1 と同じ規約）。
fn pick_reference(
    spec: &batch::BatchSpec,
    base: &Path,
    pool: Option<&rayon::ThreadPool>,
    surveys: &Surveys,
) -> ReferenceChoice {
    let probes: Vec<Option<ColourProbe>> = map_indexed(pool, &spec.items, |i, item| {
        surveys.colour(i, || {
            let input = batch::resolve(base, &item.input);
            let output = batch::resolve(base, &item.output);
            let settings = item.settings.merged_over(&spec.defaults);
            let args = to_cutout_args(base, &input, &output, &settings, true, true).ok()?;
            // pass 1 と同じく、panic した項目は「測れなかった」として基準の候補から外す
            panic_guard::catch_value(|| cutout::colour_proxy(&args))
                .ok()
                .flatten()
        })
    });
    let views: Vec<_> = probes
        .iter()
        .map(|p| p.as_ref().map(|p| (p.signature(), p.background())))
        .collect();
    let pick = match pool {
        Some(pool) => pool.install(|| match_color::pick_reference(&views)),
        None => match_color::pick_reference(&views),
    };
    match pick {
        Some(pick) => ReferenceChoice {
            index: pick.index,
            source: if pick.fallback { "first" } else { "auto" },
            pick: Some(pick),
        },
        None => ReferenceChoice {
            index: 0,
            source: "first",
            pick: None,
        },
    }
}

/// 基準の項目を測れなかったことを、実行全体の警告として言う。
fn colour_not_measured(reference: &str, report: &BatchItemReport) -> Warning {
    let reason = if report.result.is_some() {
        "no_material"
    } else {
        "failed"
    };
    Warning::new(
        WarningCode::SetColorNotMeasured,
        "色の基準にする項目を測れなかったので、色を測っても揃えてもいません",
    )
    .with_hint(if reason == "failed" {
        "基準の項目が失敗しています（理由は results[] が言います）。直すか、\
         set.color_reference で別の項目を基準にしてください"
    } else {
        "基準の項目に、色を測れるだけの商品の画素がありません。\
         set.color_reference で別の項目を基準にしてください"
    })
    .with_data("reference", reference)
    .with_data("reason", reason)
}

/// 項目ごとの `match_color` から、セット全体の報告を組む。
///
/// **基準を測れなかった実行では `None`**（どの項目にも `match_color` が無い）。
fn set_colour_report(
    mode: batch::MatchColor,
    choice: &ReferenceChoice,
    results: &[BatchItemReport],
) -> Option<SetColorReport> {
    let blocks: Vec<MatchColorView> = results
        .iter()
        .filter_map(|r| r.result.as_ref()?.match_color())
        .collect();
    let reference = blocks.iter().find(|b| b.role == "reference")?;
    if reference.status != "reference" {
        return None;
    }
    let items: Vec<&MatchColorView> = blocks.iter().filter(|b| b.role == "item").collect();
    let spread = |pick: fn(&MatchColorView) -> Option<f64>| {
        let values: Vec<f64> = items.iter().filter_map(|b| pick(b)).collect();
        let max = values.iter().copied().fold(0.0, f64::max);
        let mean = if values.is_empty() {
            0.0
        } else {
            values.iter().sum::<f64>() / values.len() as f64
        };
        SpreadReport {
            max,
            mean: (mean * 100.0).round() / 100.0,
        }
    };
    let has = |code: WarningCode| {
        results
            .iter()
            .filter(|r| r.result.as_ref().is_some_and(|c| c.has_warning(code)))
            .count()
    };
    Some(SetColorReport {
        mode: mode.as_str(),
        reference: reference.reference.clone(),
        reference_source: choice.source,
        reference_selection: choice.pick.map(|pick| ReferenceSelectionReport {
            compatible: pick.compatible,
            measured: pick.measured,
        }),
        measured: items.iter().filter(|b| b.delta_e_before.is_some()).count(),
        applied: items.iter().filter(|b| b.status == "applied").count(),
        skipped: has(WarningCode::MatchColorSkipped),
        mismatched: has(WarningCode::SetColorMismatch),
        delta_e_before: spread(|b| b.delta_e_before),
        delta_e_after: spread(|b| b.delta_e_after),
    })
}

/// 建ててあればプールの上で 1 つの処理を回す。
fn in_pool<R: Send>(pool: Option<&rayon::ThreadPool>, f: impl FnOnce() -> R + Send) -> R {
    match pool {
        Some(pool) => pool.install(f),
        None => f(),
    }
}

/// 指紋に部品を足す。
fn mix(fingerprint: u64, parts: &[&[u8]]) -> u64 {
    let mut hasher = Fnv64::default();
    hasher.field(&fingerprint.to_le_bytes());
    for part in parts {
        hasher.field(part);
    }
    hasher.finish()
}

/// 項目の指紋（色の基準を除く）。何を材料にするかは [`crate::commands::batch_state`] の冒頭が言う。
///
/// **入力か指示の画像を読めなければ `None`**——その項目は飛ばさず記録もしない。
/// 読めないことは切り抜きの側がその項目の失敗として報告する。
fn item_fingerprint(
    base: &Path,
    item: &BatchItem,
    defaults: &ItemSettings,
    placement: Option<batch::SetPlacement>,
    hashes: &FileHashes,
) -> Option<u64> {
    let settings = item.settings.merged_over(defaults);
    let mut hasher = Fnv64::default();
    hasher
        .field(b"kiri batch item")
        .field(env!("CARGO_PKG_VERSION").as_bytes())
        .field(
            batch::resolve(base, &item.output)
                .display()
                .to_string()
                .as_bytes(),
        )
        // 設定は `Debug` の綴りで取る。版が変われば綴りも変わりうるが、版そのものを
        // 指紋に入れてあるので、同じ版の中で同じ設定が同じ綴りになれば足りる
        .field(format!("{settings:?}").as_bytes())
        .field(
            &hashes
                .get(&batch::resolve(base, &item.input))?
                .to_le_bytes(),
        );
    for (name, path) in [
        ("trimap", &settings.trimap),
        ("alpha_trimap", &settings.alpha_trimap),
        ("fg_mask", &settings.fg_mask),
        ("bg_mask", &settings.bg_mask),
        ("model_path", &settings.model_path),
    ] {
        hasher.field(name.as_bytes());
        match path {
            Some(path) => hasher.field(&hashes.get(&batch::resolve(base, path))?.to_le_bytes()),
            None => hasher.field(b"-"),
        };
    }
    hasher.field(format!("{placement:?}").as_bytes());
    Some(hasher.finish())
}

/// 飛ばした基準の署名を、書き出さずに取り直す。
///
/// 色を寄せる項目は基準の署名を要るが、署名は記録に残していない（8KB の
/// 数値の塊で、記録を項目数ぶん太らせる）。基準は決まった入力と設定から
/// 決まった署名になるので、切り抜き直せば同じものが得られる。
fn reference_probe(
    base: &Path,
    spec: &batch::BatchSpec,
    index: usize,
    placement: Option<batch::SetPlacement>,
    reference_input: &str,
) -> Option<ColourProbe> {
    let item = &spec.items[index];
    let input = batch::resolve(base, &item.input);
    let output = batch::resolve(base, &item.output);
    let settings = item.settings.merged_over(&spec.defaults);
    panic_guard::catch(|| {
        let mut args = to_cutout_args(base, &input, &output, &settings, true, true)?;
        attach_set(&mut args, placement)?;
        cutout::run_in_set(
            &args,
            Some(ColourTask::Reference {
                input: reference_input,
            }),
        )
    })
    .ok()
    .and_then(|(_, probe)| probe)
}

/// pass 1 の見立てを項目ごとに持つ（`--state` のある実行で、記録から引き継ぐ）。
///
/// **鍵は測りの材料だけで作る**（`survey_key`）。前回と鍵が同じ項目は記録の値を
/// 使い、違えば測って今回の記録に書く。`--state` の無い実行では毎回測る
/// （これまでどおり）。
struct Surveys {
    /// 項目ごとの見立て。`--state` が無ければ `None`
    slots: Vec<Option<Mutex<Survey>>>,
}

impl Surveys {
    fn new(
        spec: &batch::BatchSpec,
        base: &Path,
        state: Option<&State>,
        hashes: &FileHashes,
    ) -> Surveys {
        let slots = spec
            .items
            .iter()
            .map(|item| {
                let state = state?;
                // 入力を読めなければ鍵が作れない。その項目は毎回測る（本当の失敗は
                // pass 2 が項目ごとに言う）
                let key = survey_key(base, item, &spec.defaults, hashes)?;
                let output = batch::resolve(base, &item.output).display().to_string();
                let survey = state.survey(&output, key).cloned().unwrap_or(Survey {
                    key: spell(key),
                    ..Survey::default()
                });
                Some(Mutex::new(survey))
            })
            .collect();
        Surveys { slots }
    }

    /// `index` の項目の主体の矩形。記録にあればそれを、無ければ `measure` で測って覚える
    fn subject(
        &self,
        index: usize,
        measure: impl FnOnce() -> Option<[f64; 4]>,
    ) -> Option<[f64; 4]> {
        let Some(slot) = self.slots.get(index).and_then(Option::as_ref) else {
            return measure();
        };
        let mut survey = lock(slot);
        if let Some(m) = survey.subject.as_ref() {
            return m.value.map(|bits| bits.map(f64::from_bits));
        }
        let value = measure();
        survey.subject = Some(Measured {
            value: value.map(|b| b.map(f64::to_bits)),
        });
        value
    }

    /// `index` の項目の色の見立て。記録にあればそれを、無ければ `measure` で測って覚える
    fn colour(
        &self,
        index: usize,
        measure: impl FnOnce() -> Option<ColourProbe>,
    ) -> Option<ColourProbe> {
        let Some(slot) = self.slots.get(index).and_then(Option::as_ref) else {
            return measure();
        };
        let mut survey = lock(slot);
        if let Some(m) = survey.colour.as_ref() {
            // 「測ったが測れなかった」は測り直さない
            let record = m.value.as_ref()?;
            // 戻せない（壊れた）記録は使わずに測り直す
            if let Some(probe) = ColourProbe::from_record(record) {
                return Some(probe);
            }
        }
        let value = measure();
        survey.colour = Some(Measured {
            value: value.as_ref().map(ColourProbe::to_record),
        });
        value
    }

    /// 記録に書く見立て。何も測っていなければ `None`（`set` の無い spec）
    fn get(&self, index: usize) -> Option<Survey> {
        let survey = lock(self.slots.get(index)?.as_ref()?).clone();
        (survey.subject.is_some() || survey.colour.is_some()).then_some(survey)
    }
}

/// 毒された鍵もそのまま使う。中身は測った値の入れ物で、ほかの項目の panic で
/// 壊れることはない（測りの panic は `catch_value` が囲んでいる）。
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 見立ての鍵。kiri の版・入力の中身・`defaults` を重ねた設定。
///
/// **出力先と `set` の目標は入れない**（項目の指紋との違い）。測りはどちらにも
/// 依らないので、入れると目標が動いた実行で全点を測り直すことになる。設定は
/// 測りに効かない欄（`quality` など）まで丸ごと入れる——効く欄だけを選ぶと、
/// 測りが新しい欄を読み始めたときに鍵が追いつかない。設定を変えた項目を 1 点
/// 測り直すだけなので、安全な側へ倒す。
fn survey_key(
    base: &Path,
    item: &BatchItem,
    defaults: &ItemSettings,
    hashes: &FileHashes,
) -> Option<u64> {
    let settings = item.settings.merged_over(defaults);
    let mut hasher = Fnv64::default();
    hasher
        .field(b"kiri batch survey")
        .field(env!("CARGO_PKG_VERSION").as_bytes())
        .field(format!("{settings:?}").as_bytes())
        .field(
            &hashes
                .get(&batch::resolve(base, &item.input))?
                .to_le_bytes(),
        );
    Some(hasher.finish())
}

/// `map_items` の、項目の番号も渡す版。
fn map_indexed<T: Send>(
    pool: Option<&rayon::ThreadPool>,
    items: &[BatchItem],
    f: impl Fn(usize, &BatchItem) -> T + Sync + Send,
) -> Vec<T> {
    match pool {
        None => items
            .iter()
            .enumerate()
            .map(|(i, item)| f(i, item))
            .collect(),
        Some(pool) => pool.install(|| {
            items
                .par_iter()
                .enumerate()
                .map(|(i, item)| f(i, item))
                .collect()
        }),
    }
}

/// 全項目を（建ててあればプールの上で）回す。
///
/// **pass 1 と pass 2 で同じ 1 本を通す。** `par_iter` は入力順を保つので、
/// どちらの結果も仕様ファイルの並びのままになる。
fn map_items<T: Send>(
    pool: Option<&rayon::ThreadPool>,
    items: &[BatchItem],
    f: impl Fn(&BatchItem) -> T + Sync + Send,
) -> Vec<T> {
    match pool {
        None => items.iter().map(f).collect(),
        Some(pool) => pool.install(|| items.par_iter().map(&f).collect()),
    }
}

/// pass 1 を終えた `set`。
struct ResolvedSet {
    placement: batch::SetPlacement,
    /// 目標 T の出どころ（"specified" / "median"）
    source: &'static str,
    /// 代表寸法を測れた項目の数
    measured: usize,
}

/// pass 1 — 全点の代表寸法を測り、揃える目標 T を決める。
///
/// # 切り抜きは 1 度も回さない
///
/// 要るのは `subject.normalized_bbox` だけで、それは `see_background` が
/// 背景の見立てと一緒に返す。切り抜きまで回すと 1 件あたりの費用が二桁変わる
/// うえ、**pass 2 が同じことをもう一度やる。** 増えるのは decode 1 回ぶんで、
/// 1000 点級でも「2 回デコードする」が素直である（キャッシュは要らない）。
///
/// # 測れなかった項目は材料から外す
///
/// 読めない画像も、主体が見つからない画像もある。ここで落とすと、1 点の
/// 素材事故がセット全体を止める——**本当のエラーは pass 2 が項目ごとに
/// 報告する**ので、ここは黙って外すのが正しい。1 点も測れなければ `set` は
/// 効かず、`SET_NOT_MEASURED` が実行全体の警告としてそう言う。
///
/// # `set.fill_ratio` があるときは pass 1 ごと省く
///
/// 中央値を採る相手がいない。測っても 1 点も使わない decode を全点ぶん積む
/// だけなので、**分岐で明示的に抜ける。**
fn resolve_set(
    spec: &batch::BatchSpec,
    base: &Path,
    pool: Option<&rayon::ThreadPool>,
    surveys: &Surveys,
) -> (Option<ResolvedSet>, Vec<Warning>) {
    let Some(set) = spec.set.as_ref() else {
        return (None, Vec::new());
    };
    // 綴りと値域は `batch::load` が spec を読んだ時点で断っている。ここへ
    // 届く時点でどちらも解ける（解けなければ `run()` はもう返っている）
    // `align` を書かない `set`（色だけを揃える）では、大きさは何も揃えない
    let (Ok(Some(align)), Ok(target)) = (set.align(), set.target()) else {
        return (None, Vec::new());
    };

    if let Some(target) = target {
        return (
            Some(ResolvedSet {
                placement: batch::SetPlacement { align, target },
                source: "specified",
                measured: 0,
            }),
            Vec::new(),
        );
    }

    // panic した項目は「測れなかった」に数える。本当の失敗は pass 2 が
    // その項目で `INTERNAL_ERROR` として報告する
    let measured: Vec<f64> = map_indexed(pool, &spec.items, |i, item| {
        let bbox = surveys.subject(i, || {
            panic_guard::catch_value(|| {
                subject_bbox(&item.settings.merged_over(&spec.defaults), base, item)
            })
            .ok()
            .flatten()
        })?;
        occupancy(bbox, align)
    })
    .into_iter()
    .flatten()
    .collect();
    let count = measured.len();

    match median(measured) {
        // 材料はどれも `(0, 1]` の正規化座標なので中央値もその中に入るが、
        // **`plan()` が断る値を渡さない**ことは式ではなく型で守れないので、
        // ここで 1 度だけ畳んでおく
        Some(target) => (
            Some(ResolvedSet {
                placement: batch::SetPlacement {
                    align,
                    target: target.min(1.0),
                },
                source: "median",
                measured: count,
            }),
            Vec::new(),
        ),
        None => (
            None,
            vec![
                Warning::new(
                    WarningCode::SetNotMeasured,
                    format!(
                        "{} 点のどれからも代表寸法を測れなかったので、セット統一を適用していません",
                        spec.items.len()
                    ),
                )
                .with_hint(
                    "読めない画像か、主体を 1 つも検出できない画像だけのセットです。\
                     個々の理由は results[] が言います。目標を自分で決めるなら \
                     set.fill_ratio を書いてください（そのときは測りません）",
                )
                .with_data("align", align.as_str())
                .with_data("items", spec.items.len()),
            ],
        ),
    }
}

/// 1 点の主体の `normalized_bbox` を測る。**測れなければ `None`。**
///
/// 記録に持たせるのはこちら（`align` に依らない）で、占有率は `occupancy` が
/// ここから出す。`align` を変えても測り直さずに済む。
fn subject_bbox(settings: &ItemSettings, base: &Path, item: &BatchItem) -> Option<[f64; 4]> {
    let input = batch::resolve(base, &item.input);
    // **読み込みの設定は pass 2 と同じもの（`color_opts`）を使う。**
    // `color_convert` を取り違えると、測った画素と切り抜く画素が違う色空間になる
    let loaded = load::load_with(&input, &color_opts(settings).to_load_options()).ok()?;
    let border = settings.border.unwrap_or(DEFAULT_BORDER);
    Some(
        see_background(&loaded.image, border)
            .subject?
            .normalized_bbox,
    )
}

/// 1 点の占有率。**測れなければ `None`。**
///
/// `align` で見る辺が変わる。どちらも `normalized_bbox`（自分の枠に対する
/// 割合）から採るので**無次元**で、寸法の違う画像どうしを比べられる。
fn occupancy(bbox: [f64; 4], align: batch::SetAlign) -> Option<f64> {
    let value = match align {
        batch::SetAlign::Height => bbox[3] - bbox[1],
        batch::SetAlign::Bbox => (bbox[2] - bbox[0]).max(bbox[3] - bbox[1]),
    };
    (value.is_finite() && value > 0.0).then_some(value.min(1.0))
}

/// 中央値。偶数個は中央 2 つの平均を採る。
///
/// **並べ替えてから採るので、測った順序に依らない。** `--jobs` を変えても
/// T が 1 ビットも動かないのはここが理由で、`par_iter` の並び保存に頼って
/// いるわけではない。`total_cmp` を使うのは、比較が決定的であることを
/// 型で言い切るためである（材料は有限値だけだが、そこに `unwrap` を
/// 置きたくない）。
fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    Some(if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    })
}

/// `set` をこの項目へ効かせる。**canvas が取れない項目は断る。**
///
/// `set` はキャンバス上の占有率の話なので、canvas の無い項目では意味を持たない。
/// 黙って素通しにすると、その 1 点だけが揃わないまま数百点に混ざる——
/// しかも結果 JSON は `set` が効いたと言うので、並べて見るまで気づけない。
///
/// **profile の canvas も数える。** `--profile amazon` は寸法を決めるので、
/// spec に `canvas` が無くてもキャンバスはある。ここで profile を見ないと、
/// 「profile で寸法を決めたセット」だけが `set` を使えない道具になる。
///
/// `to_cutout_args` の引数にしないのは、**この判断が canvas と profile の
/// 両方が解けた後にしかできない**ためである。解けた姿（`CutoutArgs`）を
/// 見れば 2 行で済む。
fn attach_set(args: &mut CutoutArgs, set: Option<batch::SetPlacement>) -> Result<()> {
    let Some(placement) = set else {
        return Ok(());
    };
    let has_canvas =
        args.canvas.is_some() || args.profile.is_some_and(profile::Profile::decides_canvas);
    if !has_canvas {
        return Err(Error::new(
            ErrorCode::InvalidSet,
            "set を指定した項目には canvas が必要です",
        )
        .with_hint(
            "set はキャンバス上の占有率を揃えるものなので、canvas が無いと意味を持ちません。\
             defaults か項目に canvas を書くか、canvas を決める profile を指定してください",
        ));
    }
    args.set = Some(placement);
    Ok(())
}

/// 実行全体で 1 つのマニフェストを書く。
///
/// **成功した項目だけを載せる。** batch は 1 件の失敗で全体を止めない規約なので、
/// 失敗を「書いたもの」の目録へ混ぜようがない。かわりに `MANIFEST_PARTIAL` が
/// 「欠けている」ことを言う——目録だけを見て「これで全部だ」と読まれるのが
/// 最も高くつく誤りで、件数（`data.failed`）まで添えて分岐できる形にする。
///
/// `--dry-run` では 1 バイトも書かない。
///
/// **上書きの可否はここでは問わない。** 検査は `run()` の先頭で済ませてある
/// ——ここまで来た時点で全項目が書き終わっているので、断っても手遅れになる
fn write_manifest(
    args: &BatchArgs,
    results: &[BatchItemReport],
    failed: usize,
) -> Result<Vec<Warning>> {
    let Some(path) = args.manifest.as_deref() else {
        return Ok(Vec::new());
    };
    let mut warnings: Vec<Warning> = Vec::new();
    if failed > 0 {
        warnings.push(
            Warning::new(
                WarningCode::ManifestPartial,
                format!(
                    "{failed} 件が失敗したため、成功した {} 件だけをマニフェストに載せました",
                    results.len() - failed
                ),
            )
            .with_hint("失敗した項目は results[] の status が error のものです")
            .with_data("failed", failed)
            .with_data("manifest", path.display().to_string()),
        );
    }
    if args.dry_run {
        return Ok(warnings);
    }
    let items = results
        .iter()
        // **失敗した項目は載せない。** 組めなかった 1 枚がある項目は切り抜きを
        // 書いていても失敗に数えるので、警告の「成功した N 件だけ」と数を合わせる
        .filter(|r| r.status != "error")
        .filter_map(|r| {
            r.result.as_ref().map(|c| ManifestItem {
                input: r.input.clone(),
                outputs: c.outputs_json(),
            })
        })
        .collect();
    output::write_manifest(path, items)?;
    Ok(warnings)
}

/// 仕様の 1 項目を cutout の引数へ落とす。
///
/// cutout コマンドをそのまま呼ぶことで、単体実行とバッチで挙動が食い違わないようにする。
///
/// `base` を受けるのは、指示として渡される画像（`trimap` / `alpha_trimap` / `fg_mask` /
/// `bg_mask`）のパスを `input` と同じ規則で解決するためである。**片方だけ
/// カレントディレクトリ基準にすると、同じ spec が実行場所によって違う
/// マスクを読む。**
fn to_cutout_args(
    base: &Path,
    input: &Path,
    output: &Path,
    settings: &ItemSettings,
    force: bool,
    dry_run: bool,
) -> Result<CutoutArgs> {
    let format = settings
        .format
        .as_deref()
        .map(|name| {
            OutputFormat::from_name(name).ok_or_else(|| {
                Error::new(
                    ErrorCode::UnknownOutputFormat,
                    format!("'{name}' は未対応の形式です"),
                )
                .with_hint("avif / png / jpeg / webp のいずれかを指定してください")
            })
        })
        .transpose()?;

    let canvas = settings
        .canvas
        .as_deref()
        .map(|s| parse_size(s).map_err(|e| Error::new(ErrorCode::InvalidCanvas, e)))
        .transpose()?;

    // **CLI では clap が同じ併記を断っている。** `auto` は探索と解き直しを
    // 自分で決めるので、同じことを言う指定が並ぶとどちらが効くのかを読めない。
    // 継承の後で見る——`defaults` の `auto` に項目の `optimize` が重なる形も断る
    let auto = settings.auto.unwrap_or(false);
    //
    // **`edge_repair: "auto"` は許す。** `auto` がやることと同じで、断ると
    // `defaults` に `edge_repair` を書いた spec の項目で `auto` を使う道が
    // 無くなる（継承は項目から `None` へ戻せない）。読めない綴りはここを
    // 素通りして、下の `value_enum` が綴り違いとして断る
    if auto && (settings.optimize == Some(true) || settings.edge_repair.as_deref() == Some("off")) {
        return Err(Error::new(
            ErrorCode::SpecInvalid,
            "auto は optimize: true / edge_repair: \"off\" と併記できません",
        )
        .with_hint(
            "auto が探索と解き直しを自分で決めます。この項目で自分で指定するなら \
             \"auto\": false を、auto に任せるなら \"optimize\": false / \
             \"edge_repair\": \"auto\" を書いてください",
        ));
    }

    let background = color(settings.background.as_deref(), [255, 255, 255])?;

    let max_bytes = max_bytes(settings.max_bytes.as_ref())?;

    // **1 バイトも読む前に断る。** CLI では clap が同じ位置で解いている。
    // 切り抜きを全部終えてから綴り違いに気づく形にしない
    let fail_on = settings
        .fail_on
        .as_deref()
        .map(|s| {
            FailOn::parse(s).map_err(|e| {
                Error::new(ErrorCode::InvalidFailOn, e).with_hint(
                    "--fail-on とまったく同じ書式です（kiri cutout --help が綴りを配ります）",
                )
            })
        })
        .transpose()?;

    // **1 バイトも読む前に断る。** CLI では clap の候補が同じ位置で断っている
    // （綴りを外せば exit 2、`--json` なら `UNKNOWN_PROFILE`）。spec 経由だけが、数百点を切り抜いた
    // 後に「そんな profile は無い」と言う形にはしない。CLI と同じ関門
    // （`profile::named`）を通すので、片方だけが未知の名前を黙って既定へ
    // 落とすこともない
    let profile = settings
        .profile
        .as_deref()
        .map(|name| {
            profile::named(name).ok_or_else(|| {
                Error::new(
                    ErrorCode::UnknownProfile,
                    format!("'{name}' は既知の profile ではありません"),
                )
                .with_hint(format!(
                    "指定できるのは {}（条件と出典は kiri schema の profiles[] が配ります）",
                    PROFILE_NAMES.join(" / ")
                ))
            })
        })
        .transpose()?;

    // **排他は CLI と同じ。** 2 つの組み立て方が混ざると「どちらが勝つか」と
    // いう覚える規則が増える。clap は `--derive` と `--sizes` を構造として
    // 弾くので、spec でも同じ形を断っておかないと片方だけが緩くなる
    if settings.derive.is_some() && (settings.sizes.is_some() || settings.formats.is_some()) {
        return Err(Error::new(
            ErrorCode::InvalidDerivation,
            "derive と sizes / formats は同時に指定できません",
        )
        .with_hint(
            "直積が欲しいなら sizes / formats だけを、1 本ずつ書くなら derive だけを使ってください",
        ));
    }
    let derive = derive(settings.derive.as_deref())?;
    let formats = formats(settings.formats.as_deref())?;

    let seal = capped(settings.seal, 1, crate::cli::MAX_SEAL, "seal")?;
    let cleanup = capped(settings.cleanup, 2, crate::cli::MAX_CLEANUP, "cleanup")?;

    let path = |p: &Option<std::path::PathBuf>| p.as_ref().map(|p| batch::resolve(base, p));

    Ok(CutoutArgs {
        input: input.to_path_buf(),
        bbox: settings.bbox,
        normalized: settings.normalized.unwrap_or(false),
        fg_seed: settings.fg_seeds.clone().unwrap_or_default(),
        trimap: path(&settings.trimap),
        alpha_trimap: path(&settings.alpha_trimap),
        fg_mask: path(&settings.fg_mask),
        bg_mask: path(&settings.bg_mask),
        fg_polygon: polygons(settings.fg_polygons.as_deref(), "fg_polygons")?,
        bg_polygon: polygons(settings.bg_polygons.as_deref(), "bg_polygons")?,
        tolerance: checked(settings.tolerance, 12.0, "tolerance")?,
        border: settings.border.unwrap_or(DEFAULT_BORDER),
        cleanup,
        feather: settings.feather.unwrap_or(1),
        no_despill: !settings.despill.unwrap_or(true),
        no_refine: !settings.refine.unwrap_or(true),
        matting: matting(settings.matting.as_deref())?,
        smooth_contour: capped_f64(
            settings.smooth_contour,
            crate::cutout::DEFAULT_SMOOTH_CONTOUR,
            crate::cli::MAX_SMOOTH_CONTOUR,
            "smooth_contour",
        )?,
        no_reclassify: !settings.reclassify.unwrap_or(true),
        edge_repair: value_enum(
            settings.edge_repair.as_deref(),
            crate::cutout::edge_repair::EdgeRepairMode::Off,
            "edge_repair",
        )?,
        background_model: value_enum(
            settings.background_model.as_deref(),
            BackgroundModel::Auto,
            "background_model",
        )?,
        // **CLI と同じ 1 つの列挙を通す**（`value_enum` の doc）。既定は off で、
        // 書かない項目では正規化のコードを 1 行も通らない
        white_balance: value_enum(
            settings.white_balance.as_deref(),
            NormalizeMode::Off,
            "white_balance",
        )?,
        exposure: value_enum(settings.exposure.as_deref(), NormalizeMode::Off, "exposure")?,
        optimize: settings.optimize.unwrap_or(false),
        auto,
        // spec では `Some` がそのまま「明示した」である。CLI 側が clap の
        // `ValueSource` を見て解いているのと同じ問いに、JSON では素直に答えられる
        fixed: OptimizeFixed {
            tolerance: settings.tolerance.is_some(),
            bbox: settings.bbox.is_some(),
            background_model: settings.background_model.is_some(),
        },
        // spec に `segment` を書いた項目は、`"off"` でも明示である
        segment_fixed: settings.segment.is_some(),
        color: color_opts(settings),
        // **spec からも segment を受ける。** 計画をプロセスで 1 つ持ち
        // （`segment::isnet`）、推論そのものは 1 本ずつ通すので、`--jobs` を
        // 上げてもモデルのぶんは増えない（1 件ごとに 176MB を読み直し、ピーク
        // RSS 1.6GB を並列度ぶん積む形にはならない）。**時間は増える**——
        // 1 件あたり 1.3 秒は並べられないので、数百点に一律で付ける値ではない
        segment: SegmentOpts {
            segment: value_enum(settings.segment.as_deref(), SegmentMode::Off, "segment")?,
            model_path: path(&settings.model_path),
        },
        // 未指定は未指定のまま渡す。既定値で埋めてしまうと、テクスチャに応じた
        // 自動調整が spec を書いた人の「8 を指定した」と区別できなくなる
        edge_threshold: checked_opt(settings.edge_threshold, "edge_threshold")?,
        step_tolerance: checked(settings.step_tolerance, 2.2, "step_tolerance")?,
        shadow_tolerance: checked(settings.shadow_tolerance, 35.0, "shadow_tolerance")?,
        shadow: value_enum(settings.shadow.as_deref(), ShadowMode::Off, "shadow")?,
        shadow_offset: offset(settings.shadow_offset, [0.0, 12.0], "shadow_offset")?,
        // spec は clap を通らないので、CLI と同じ上限をここで掛ける。
        // 抜けていると `--shadow-blur` では断る値が spec 経由でだけ通る
        shadow_blur: capped_f64(
            settings.shadow_blur,
            10.0,
            crate::cli::SHADOW_BLUR_MAX,
            "shadow_blur",
        )?,
        shadow_color: color(settings.shadow_color.as_deref(), [0, 0, 0])?,
        shadow_opacity: ratio(settings.shadow_opacity, 0.25, "shadow_opacity")?,
        // **spec は clap を通らないので、CLI と同じ関門をここでも掛ける。**
        // 抜けていると `--reflect-height` では断る値が spec 経由でだけ通り、
        // 数百点を回した後に仕上がりで気づくことになる
        reflect: value_enum(settings.reflect.as_deref(), ReflectMode::Off, "reflect")?,
        reflect_height: capped_f64(
            settings.reflect_height,
            150.0,
            crate::cli::REFLECT_HEIGHT_MAX,
            "reflect_height",
        )?,
        reflect_opacity: ratio(settings.reflect_opacity, 0.25, "reflect_opacity")?,
        reflect_gap: capped_f64(
            settings.reflect_gap,
            0.0,
            crate::cli::REFLECT_GAP_MAX,
            "reflect_gap",
        )?,
        seal,
        // **角度だけは負値を通す。** 反時計回りの指定であり、他の設定の
        // ように「負値は機能が黙って消える」種類の誤りではない
        rotate: rotate(settings.rotate.as_ref())?,
        profile,
        // spec では `Some` がそのまま「明示した」である。CLI 側が clap の
        // `ValueSource` を見て解いているのと同じ問いに、JSON では素直に
        // 答えられる（`fixed` とまったく同じ作り）。**`OutputOpts` の側で
        // `unwrap_or` して既定を埋めた後では区別が付かない**ので、
        // 埋める前の `settings` を見る
        explicit: ExplicitOptions {
            canvas: settings.canvas.is_some(),
            fill_ratio: settings.fill_ratio.is_some(),
            format: settings.format.is_some(),
            background: settings.background.is_some(),
            flatten: settings.flatten.is_some(),
            max_bytes: settings.max_bytes.is_some(),
            quality: settings.quality.is_some(),
        },
        canvas,
        fill_ratio: settings.fill_ratio.unwrap_or(0.85),
        // **セット統一は canvas と profile が解けた後で足す**（`attach_set`）。
        // canvas が無い項目を断る判断が、ここではまだできない
        set: None,
        fail_on,
        debug_mask: None,
        // バッチは JSON だけで回す。数百点でプレビューを吐くと無駄な I/O になる
        preview: None,
        preview_size: crate::preview::DEFAULT_PANEL,
        no_preview_grid: false,
        out: OutputOpts {
            output: output.to_path_buf(),
            format,
            // **spec の既定は CLI の既定と同じ定数を引く。** 手書きの数を並べると
            // 片方だけ動いても気づけない（`the_spec_defaults_for_the_quality_match_the_cli`）
            quality: settings.quality.unwrap_or(crate::image_io::DEFAULT_QUALITY),
            effort: settings.effort.unwrap_or(crate::image_io::DEFAULT_EFFORT),
            max_bytes,
            background,
            flatten: settings.flatten.unwrap_or(false),
            derive,
            sizes: settings.sizes.clone().unwrap_or_default(),
            formats,
            naming: settings.naming.clone(),
            // **マニフェストは項目ごとではなく実行全体で 1 つ。** 数百点が
            // 同じパスへ順に書けば、最後の 1 件だけが残る目録になる。
            // spec のキーにもしていないのはそのためで、入口は
            // `kiri batch --manifest` だけにしてある
            manifest: None,
            force,
            dry_run,
        },
    })
}

/// 読み込みの設定。**pass 1（`occupancy`）と pass 2（`to_cutout_args`）が
/// 同じ 1 つを通る。**
fn color_opts(settings: &ItemSettings) -> ColorOpts {
    ColorOpts {
        no_color_convert: !settings.color_convert.unwrap_or(true),
    }
}

/// spec の `#RRGGBB` を色へ落とす。CLI と同じ `parse_hex_color` を通す。
fn color(value: Option<&str>, default: [u8; 3]) -> Result<[u8; 3]> {
    value
        .map(|s| parse_hex_color(s).map_err(|e| Error::new(ErrorCode::InvalidColor, e)))
        .transpose()
        .map(|c| c.unwrap_or(default))
}

/// spec の `derive[]` を 1 本ずつ解く。
///
/// **CLI と同じ関門（`DeriveSpec::set`）を通す。** 値は JSON の素の型
/// （数値・文字列・真偽値）で書かれるので、綴り直してから渡す——そうすることで
/// `"500k"` も `512000` も CLI とまったく同じ規則で読まれる。
///
/// 断るときの code は `INVALID_DERIVATION` である。`INVALID_SETTING` に
/// まとめないのは、**直し方が他の設定と違う**ためで、`INVALID_MAX_BYTES` を
/// 分けたのと同じ理由になる
fn derive(values: Option<&[serde_json::Value]>) -> Result<Vec<DeriveSpec>> {
    let invalid = |message: String| {
        Error::new(ErrorCode::InvalidDerivation, message).with_hint(
            "derive は [{\"width\":1600,\"format\":\"jpeg\"}] のようなオブジェクトの配列です",
        )
    };
    values
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(i, value)| {
            let object = value
                .as_object()
                .ok_or_else(|| invalid(format!("derive[{i}] はオブジェクトではありません")))?;
            let mut spec = DeriveSpec::default();
            for (key, raw) in object {
                let spelled = match raw {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Number(n) => n.to_string(),
                    serde_json::Value::Bool(b) => b.to_string(),
                    other => {
                        return Err(invalid(format!(
                            "derive[{i}].{key} を値として読めません（{other} が指定されました）"
                        )));
                    }
                };
                spec.set(key, &spelled)
                    .map_err(|e| invalid(format!("derive[{i}]: {e}")))?;
            }
            if spec == DeriveSpec::default() {
                return Err(invalid(format!("derive[{i}] が空です")));
            }
            Ok(spec)
        })
        .collect()
}

/// spec の `formats` を形式の並びへ落とす。
///
/// 綴り違いの code は `format` と同じ `UNKNOWN_OUTPUT_FORMAT` にする。
/// **直し方が同じ種類の誤り**——避けるべきは「どの形式が書けるか」を 2 つの
/// code で言うことで、受け手はそのどちらにも同じ分岐を書くことになる
fn formats(names: Option<&[String]>) -> Result<Vec<OutputFormat>> {
    names
        .unwrap_or_default()
        .iter()
        .map(|name| {
            OutputFormat::from_name(name).ok_or_else(|| {
                Error::new(
                    ErrorCode::UnknownOutputFormat,
                    format!("formats に未対応の形式 '{name}' があります"),
                )
                .with_hint("avif / png / jpeg / jpg / webp のいずれかを指定してください")
            })
        })
        .collect()
}

/// spec の `matting` を解き方へ落とす。
fn matting(name: Option<&str>) -> Result<Matting> {
    value_enum(name, CutoutOptions::default().matting, "matting")
}

/// spec の文字列を `clap::ValueEnum` の枝へ落とす。
///
/// **綴りを外したら断る。** 未知の値を既定へ落とすと、その項目だけ黙って
/// 別の設定で処理され、数百点を回した後に仕上がりを見るまで気づけない。
///
/// **候補は `clap::ValueEnum` から引く。** 手書きの `match` に catch-all を
/// 置くと、列挙に枝を足したときに spec 側だけが取りこぼす——しかもコンパイラは
/// 何も言わない。CLI と spec が同じ 1 つの列挙を見る。
fn value_enum<T: clap::ValueEnum + Copy>(name: Option<&str>, default: T, key: &str) -> Result<T> {
    let Some(name) = name else {
        return Ok(default);
    };
    let known = || -> Vec<String> {
        T::value_variants()
            .iter()
            .filter_map(|v| v.to_possible_value().map(|p| p.get_name().to_string()))
            .collect()
    };
    T::value_variants()
        .iter()
        .find(|v| {
            v.to_possible_value()
                .is_some_and(|p| p.matches(name, false))
        })
        .copied()
        .ok_or_else(|| {
            Error::new(
                ErrorCode::SpecInvalid,
                format!("'{name}' は未対応の {key} です"),
            )
            .with_hint(format!(
                "{} のいずれかを指定してください",
                known().join(" / ")
            ))
        })
}

/// spec の `[[x,y,x,y,...], ...]` を多角形へ落とす。
///
/// **検証は CLI と同じ関門（`Polygon::from_values`）を通す。** spec 経由でだけ
/// 2 点の「多角形」や奇数個の座標が通ると、その項目の指示だけが黙って
/// 無視される。数百点を回した後に、仕上がりを目で見るまで気づけない。
fn polygons(values: Option<&[Vec<f64>]>, key: &str) -> Result<Vec<Polygon>> {
    values
        .unwrap_or_default()
        .iter()
        .map(|v| {
            Polygon::from_values(v).map_err(|e| {
                Error::new(ErrorCode::InvalidPolygon, format!("{key}: {e}")).with_hint(
                    "1 つの多角形は [x1,y1,x2,y2,...] の並びで、3 点以上を書いてください",
                )
            })
        })
        .collect()
}

/// spec の `max_bytes` を解く。**数値でも文字列でも受ける。**
///
/// エージェントが書く JSON には `512000` と `"500k"` の両方が現れる。片方を
/// 断ると、CLI では通る書き方が spec でだけ通らない道具になる。文字列は CLI と
/// 同じ `parse_max_bytes` へ流し、数値は `u64` として読めて 0 より大きいことだけを
/// 見る——小数・負値・0 はどれも `as_u64()` か大小比較で落ちる。
///
/// 断るときの code は `INVALID_MAX_BYTES` で、`INVALID_SETTING` ではない。
/// **上限バイト数の誤りは「どの値をどう直すか」が他の設定と違う**（単位の綴りか、
/// 小数か、0 か）ので、受け手が同じ分岐でまとめて扱える種類の失敗ではない。
fn max_bytes(value: Option<&serde_json::Value>) -> Result<Option<u64>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let invalid = |message: String| {
        Error::new(ErrorCode::InvalidMaxBytes, message).with_hint(
            "max_bytes は 512000 のような整数か、\"500k\" / \"2mb\" のような文字列で指定してください",
        )
    };
    match value {
        serde_json::Value::String(s) => crate::cli::parse_max_bytes(s)
            .map(Some)
            .map_err(|e| invalid(format!("max_bytes: {e}"))),
        serde_json::Value::Number(n) => match n.as_u64() {
            Some(bytes) if bytes > 0 => Ok(Some(bytes)),
            _ => Err(invalid(format!(
                "max_bytes は 1 以上の整数である必要があります（{n} が指定されました）"
            ))),
        },
        other => Err(invalid(format!(
            "max_bytes を数値としても文字列としても読めません（{other} が指定されました）"
        ))),
    }
}

/// 数値の設定に CLI と同じ約束を掛ける。
///
/// バッチは spec の JSON を直接読むので clap の検証を通らない。負値や nan が
/// そのまま通ると、その項目だけ機能が黙って無効化されたまま数百点が処理され、
/// 結果の JSON にも異常が出ない。気づけるのは仕上がりを目で見たときになる。
fn checked(value: Option<f64>, default: f64, key: &str) -> Result<f64> {
    validate(value.unwrap_or(default), key)
}

/// 上限のある整数の設定に CLI と同じ関門を掛ける。
///
/// clap の `value_parser` に相当するものが spec には無い。上限を超えた値を
/// 通すと、`--seal` なら 1MP で秒単位、`--cleanup` なら商品ごと全消しという
/// 形で表れるが、どちらも「数百点を回し終えてから気づく」種類の失敗になる。
fn capped(value: Option<u32>, default: u32, max: u32, key: &str) -> Result<u32> {
    let value = value.unwrap_or(default);
    if value > max {
        return Err(out_of_range(key, format!("0 から {max}"), value));
    }
    Ok(value)
}

/// 上限のある実数の設定に CLI と同じ関門を掛ける。
///
/// `capped` の実数版。上限を超えた `smooth_contour` は `RADIUS_CEILING` で
/// 頭打ちになるだけなので、spec に書いた値と効いた値が黙って食い違う。
fn capped_f64(value: Option<f64>, default: f64, max: f64, key: &str) -> Result<f64> {
    let value = validate(value.unwrap_or(default), key)?;
    if value > max {
        return Err(out_of_range(key, format!("0 から {max}"), value));
    }
    Ok(value)
}

/// 0.0-1.0 の設定に CLI と同じ関門を掛ける（`unit_interval` の spec 版）。
///
/// 1.5 は飽和して 1.0 と同じ結果になり、-0.2 は機能が黙って消える。どちらも
/// 数百点を回し終えてから仕上がりで気づく種類の失敗になる。
fn ratio(value: Option<f64>, default: f64, key: &str) -> Result<f64> {
    let value = validate(value.unwrap_or(default), key)?;
    if value > 1.0 {
        return Err(out_of_range(key, "0.0 から 1.0", value));
    }
    Ok(value)
}

/// 上限を超えた設定の断り。`capped` / `capped_f64` / `ratio` が同じ文面で言う。
fn out_of_range(key: &str, range: impl std::fmt::Display, value: impl std::fmt::Display) -> Error {
    Error::new(
        ErrorCode::InvalidSetting,
        format!("{key} は {range} の範囲で指定してください（{value} が指定されました）"),
    )
}

/// spec の `rotate` を解く。**数値でも文字列でも受ける。**
///
/// `max_bytes` とまったく同じ事情である。エージェントが書く JSON には `90` と
/// `"90"` の両方が現れ、そのうえ `auto` は数値では表せない。**CLI と同じ
/// `cli::parse_rotate` へ流す**ので、`auto` の綴りも nan の扱いも片方でだけ
/// 通る／通らないが起きない——数値は `to_string()` で綴り直してから渡す
/// （`derive` が JSON の素の型を綴り直しているのと同じ作法）。
///
/// 断るときの code は `INVALID_ROTATE` で、`INVALID_SETTING` ではない。
/// **角度の誤りは「どの値をどう直すか」が他の設定と違う**（綴りか、auto の
/// 大文字小文字か、そもそも数値でないか）ので、受け手が同じ分岐でまとめて
/// 扱える種類の失敗ではない。`INVALID_MAX_BYTES` を分けたのと同じ理由になる。
///
/// **負値は通す**（反時計回りの指定）。nan と無限大だけを `parse_rotate` が断る。
fn rotate(value: Option<&serde_json::Value>) -> Result<RotateArg> {
    let Some(value) = value else {
        return Ok(RotateArg::Degrees(0.0));
    };
    let invalid = |message: String| {
        Error::new(ErrorCode::InvalidRotate, message).with_hint(
            "rotate は 90 / -3.5 のような度数か、\"auto\"（主体の傾きを測って適用）で指定してください",
        )
    };
    let spelled = match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        other => {
            return Err(invalid(format!(
                "rotate を数値としても文字列としても読めません（{other} が指定されました）"
            )));
        }
    };
    crate::cli::parse_rotate(&spelled).map_err(|e| invalid(format!("rotate: {e}")))
}

/// ずらし量に CLI と同じ関門を掛ける。**負値は通す**（影を上や左へ出す指定）。
fn offset(value: Option<[f64; 2]>, default: [f64; 2], key: &str) -> Result<[f64; 2]> {
    let value = value.unwrap_or(default);
    if value.iter().any(|v| !v.is_finite()) {
        return Err(Error::new(
            ErrorCode::InvalidSetting,
            format!("{key} は有限な数値 2 個である必要があります"),
        ));
    }
    Ok(value)
}

/// 既定値を持たない設定用。未指定は未指定のまま返す。
///
/// 「未指定」と「既定値を明示」を区別する設定（edge_threshold）では、ここで
/// 埋めてしまうと下流の自動調整が働かなくなる。
fn checked_opt(value: Option<f64>, key: &str) -> Result<Option<f64>> {
    value.map(|v| validate(v, key)).transpose()
}

fn validate(v: f64, key: &str) -> Result<f64> {
    if !v.is_finite() || v < 0.0 {
        return Err(Error::new(
            ErrorCode::InvalidSetting,
            format!("{key} は 0 以上の有限な数値である必要があります（{v} が指定されました）"),
        ));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cutout::CutoutOptions;

    /// 何も書かれていない仕様項目の既定値が、ライブラリの既定値と食い違わないこと。
    ///
    /// 同じ数字が clap の `default_value_t`、`CutoutOptions::default()`、そして
    /// ここの `unwrap_or` の 3 箇所に書かれている。片方だけ動かしてもコンパイルは
    /// 通り、テストも「その値でたまたま通る」ので誰も気づかない。CLI と
    /// ライブラリの突き合わせは tests/cli/defaults.rs にあるが、`to_cutout_args` は
    /// 非公開なのでそちらからは触れない。同じモジュール内なら呼べる。
    #[test]
    fn the_batch_defaults_match_the_library_defaults() {
        let settings = ItemSettings::default();
        let args = to_cutout_args(
            Path::new("."),
            Path::new("in.png"),
            Path::new("out.png"),
            &settings,
            false,
            false,
        )
        .expect("既定値だけの項目は解釈できるはず");
        let defaults = CutoutOptions::default();

        assert_eq!(args.tolerance, defaults.tolerance, "tolerance の既定値");
        assert_eq!(args.border, defaults.border, "border の既定値");
        assert_eq!(args.cleanup, defaults.cleanup, "cleanup の既定値");
        assert_eq!(args.feather, defaults.feather, "feather の既定値");
        assert_eq!(
            args.edge_threshold, defaults.edge_threshold,
            "edge_threshold の既定値（どちらも未指定）"
        );
        assert_eq!(
            args.step_tolerance, defaults.step_tolerance,
            "step_tolerance の既定値"
        );
        assert_eq!(
            args.shadow_tolerance, defaults.shadow_tolerance,
            "shadow_tolerance の既定値"
        );
        assert_eq!(args.seal, defaults.seal, "seal の既定値");
        assert_eq!(!args.no_despill, defaults.despill, "デスピルの既定");
        assert_eq!(!args.no_refine, defaults.refine, "アルファ再推定の既定");
        // 色変換だけ既定値の持ち主が CutoutOptions ではなく LoadOptions になる。
        // 読み込み側の設定なので、切り抜きの設定に混ぜるとかえって追えない
        assert_eq!(
            !args.color.no_color_convert,
            crate::image_io::LoadOptions::default().convert_color,
            "color_convert の既定値"
        );
    }
}
