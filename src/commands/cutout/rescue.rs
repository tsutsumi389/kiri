//! `--auto` と `--optimize` の救済: 探索の結果を採るか、モデル（`--segment`）へ
//! 昇格するか、既定の 1 回を返すか。

use crate::cli::CutoutArgs;
use crate::commands::output::round4;
use crate::commands::segment;
use crate::cutout::optimize;
use crate::cutout::{BackgroundSeen, Constraints, CutoutOptions, CutoutResult, cutout_seen};
use crate::error::ErrorCode;
use crate::report::{OptimizeCandidate, OptimizeReport, OptimizeScore, SegmentReport};
use crate::warning::{Warning, WarningCode};

/// `--auto` がモデルへ昇格してよいか。**モデルがまだ走っていない実行について問う。**
///
/// `--segment off` を**書いて**いれば昇格しない（書いたなら「使うな」という
/// 指定である）。既定値の off と、門が走らせなかった `auto` は昇格してよい。
///
/// この build が推論できるか・モデルが置いてあるかは、ここでは見ない。
/// 走らせてみて断られたら昇格しないだけで、答えは同じになる
pub(super) fn may_promote(mode: crate::segment::SegmentMode, segment_fixed: bool) -> bool {
    !(mode.is_off() && segment_fixed)
}

/// `--auto` がモデルへ昇格した結果。
pub(super) enum Rescue {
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

pub(super) struct Promoted {
    pub(super) result: CutoutResult,
    pub(super) report: SegmentReport,
    /// モデルの読み込みと、不明の帯の広さについての警告
    pub(super) warnings: Vec<Warning>,
    /// モデルの外形。この後の窪みの埋め戻しが使う
    pub(super) silhouette: Option<crate::segment::Silhouette>,
    /// 利用者が渡した指示だけの表（モデルの領域を重ねる前のもの）
    pub(super) user_marks: Option<Constraints>,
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
pub(super) fn fill_bites(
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
pub(super) enum Returned {
    /// モデルの領域で切った結果
    Segment,
    /// 既定の 1 回。モデルがどうなったかを添える
    Default(Model),
}

/// 既定の 1 回を返した実行で、モデルがどうなったか。次の一手がこれで変わる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Model {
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
    pub(super) fn as_str(self) -> &'static str {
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
pub(super) fn promote_to_segment(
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
pub(super) fn not_adopted_warning(warning: Warning, returned: Returned) -> Warning {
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

/// 探索の記録を結果 JSON へ落とす。
///
/// **矩形は原寸の画素で出す。** 探索段は縮小版で回っているが、その座標を
/// そのまま出しても `--bbox` へ写せない。候補は「どこから来た矩形か」を
/// 持っているので、原寸へ解き直せばよい。
pub(super) fn optimize_report(
    found: &crate::cutout::Optimized,
    width: u32,
    height: u32,
) -> OptimizeReport {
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
}
