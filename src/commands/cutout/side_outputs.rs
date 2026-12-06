//! 本体の出力の横に書くもの（プレビューとデバッグ用のマスク）と、その衝突の検査。

use std::path::PathBuf;

use crate::cli::CutoutArgs;
use crate::commands::output::{self};
use crate::cutout::Constraints;
use crate::error::{Error, ErrorCode, Result};
use crate::image_io::{IccPolicy, OutputFormat, SaveOptions, save};
use crate::preview::{PreviewSpec, contact_sheet};
use crate::warning::{Warning, WarningCode};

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
pub(super) fn check_side_outputs(args: &CutoutArgs) -> Result<Option<OutputFormat>> {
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
pub(super) fn write_preview(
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

pub(super) fn write_debug_mask(
    path: Option<&PathBuf>,
    mask: &crate::cutout::Mask,
) -> Result<Option<String>> {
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
