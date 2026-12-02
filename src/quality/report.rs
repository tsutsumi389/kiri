//! 測った値を結果 JSON の `quality` と警告へ落とす。
//!
//! 丸めは `mask.*` と同じ小数第 4 位（実効の長辺は整数の px）。警告の `data` も
//! 同じ丸めの数を載せる——同じ値の 2 つの表記をエージェントに突き合わせさせない。

use serde_json::{Value, json};

use super::{
    BLURRED_SHARE_WARN, EFFECTIVE_LONG_SIDE_WARN, EFFECTIVE_RATIO_WARN, JPEG_BLOCKING_WARN,
    JPEG_STEP_MIN, OUTPUT_SCALE_WARN, Quality,
};
use crate::commands::output::round4;
use crate::cutout::regions;
use crate::report::QualityReport;
use crate::warning::{Warning, WarningCode};

impl Quality {
    /// 結果 JSON の `quality`。`output_scale` はキャンバスへ置いたときだけ渡す。
    pub fn report(&self, output_scale: Option<f64>) -> QualityReport {
        QualityReport {
            measured_on: self.source.as_str(),
            edge_count: self.edge_count,
            edge_spread: self.edge_spread.map(round4),
            edge_spread_px: self.edge_spread_px.map(round4),
            blurred_share: self.blurred_share.map(round4),
            effective_long_side: self.effective_long_side,
            effective_ratio: self.effective_ratio.map(round4),
            jpeg_blocking: self.jpeg_blocking.map(round4),
            jpeg_blocking_step: self.jpeg_blocking_step.map(round4),
            high_band_db: self.high_band_db.map(round4),
            output_scale: output_scale.map(round4),
        }
    }

    /// 素材についての警告（`SOURCE_*`）。並びは決まっている（ボケ → 解像度 → 圧縮）。
    pub fn warnings(&self) -> Vec<Warning> {
        let mut out = Vec::new();
        if self.is_blurry() {
            out.push(self.blurry_warning());
        }
        if self.is_low_resolution() {
            let (effective, ratio) = (
                self.effective_long_side.unwrap_or_default(),
                self.effective_ratio.unwrap_or_default(),
            );
            out.push(
                Warning::new(
                    WarningCode::SourceLowEffectiveResolution,
                    format!(
                        "素材の中身は長辺 {effective}px ぶんの細かさしかありません（画素の長辺 {}px の \
                         {:.0}%）。拡大された素材です",
                        self.long_side(),
                        ratio * 100.0
                    ),
                )
                .with_hint(format!(
                    "拡大する前の元ファイルを使ってください。無ければ出力の長辺を {effective}px 以下に抑えてください"
                ))
                .with_data("effective_long_side", effective)
                .with_data("long_side", self.long_side())
                .with_data("effective_ratio", round4(ratio))
                .with_data(
                    "high_band_db",
                    round4(self.high_band_db.unwrap_or_default()),
                )
                .with_data("high_band_threshold", super::HIGH_BAND_FLOOR_DB)
                .with_data("ratio_threshold", EFFECTIVE_RATIO_WARN)
                .with_data("long_side_threshold", EFFECTIVE_LONG_SIDE_WARN),
            );
        }
        if self.is_blocky() {
            let b = self.jpeg_blocking.unwrap_or_default();
            out.push(
                Warning::new(
                    WarningCode::SourceJpegBlocking,
                    format!(
                        "素材に JPEG の 8x8 のブロックが出ています（格子の境の段差が中の {b:.2} 倍）"
                    ),
                )
                .with_hint("圧縮する前の元ファイルを使ってください")
                .with_data("jpeg_blocking", round4(b))
                .with_data(
                    "jpeg_blocking_step",
                    round4(self.jpeg_blocking_step.unwrap_or_default()),
                )
                .with_data("threshold", JPEG_BLOCKING_WARN)
                .with_data("step_min", JPEG_STEP_MIN),
            );
        }
        out
    }

    fn blurry_warning(&self) -> Warning {
        let share = self.blurred_share.unwrap_or_default();
        let regions = self.blur_regions();
        let (w, h) = (self.width, self.height);
        let region_data: Vec<Value> = regions
            .iter()
            .map(|r| {
                let (x1, y1, x2, y2) = r.region.bbox;
                json!({
                    "bbox": [x1, y1, x2, y2],
                    "normalized_bbox": regions::normalized(r.region.bbox, w, h),
                    "score": round4(r.region.score),
                    "edge_spread": round4(r.edge_spread),
                    "edge_spread_px": round4(r.edge_spread_px),
                })
            })
            .collect();
        let spread = self.edge_spread.unwrap_or_default();
        let spread_px = self.edge_spread_px.unwrap_or_default();
        let worst = regions.first().map_or(String::new(), |r| {
            format!(
                "。最も悪い区間では立ち上がり幅が {:.1}px（長辺 1000px 換算、素材で {:.1}px）",
                r.edge_spread, r.edge_spread_px
            )
        });
        Warning::new(
            WarningCode::SourceBlurry,
            format!(
                "商品の {:.0}% がぼけています（エッジの立ち上がり幅の中位値 {spread:.2}px、長辺 1000px \
                 換算）{worst}",
                share * 100.0
            ),
        )
        .with_hint("ピントを商品に合わせて撮り直すか、加工前の元ファイルを使ってください")
        .with_data("blurred_share", round4(share))
        .with_data("share_threshold", BLURRED_SHARE_WARN)
        .with_data("edge_spread", round4(spread))
        .with_data("edge_spread_px", round4(spread_px))
        .with_data("width_threshold", super::BLUR_WIDTH_AT_1000)
        .with_data("regions", Value::Array(region_data))
    }

    /// キャンバスへ置いた中身が、実効解像度より大きく引き伸ばされたときの警告。
    ///
    /// **画素の倍率が 1 を超えるときは出さない。** そのときは `CANVAS_UPSCALED`
    /// が既に「拡大した」と言っており、同じ拡大を 2 つの code で言わない。
    /// ここが言うのは、画素では縮めているのに中身では引き伸ばしている場合
    /// ——拡大済みの素材を、その画素の長辺で選んだ大きなキャンバスへ置いた場合
    /// である。
    ///
    /// **素材が拡大済みと言えるときだけ出す**（`is_low_resolution`）。実写は中身が
    /// 画素数ほど細かくない（スマートフォンの原寸で `effective_ratio` 0.52〜0.59）
    /// ので、倍率だけで決めると、加工していない原寸の素材を画素で 0.94 倍に置いた
    /// だけで 1.78 倍と言った（レビュー H2）。実写の原寸より上の素材は無いので、
    /// その素材に「解像度の高い素材を使う」は実行できない手である。ぼけた素材も
    /// 出さない（拡大ではなくボケの話で、`is_low_resolution` が偽になる）
    pub fn output_warning(&self, canvas_scale: f64) -> Option<Warning> {
        let scale = self.output_scale(canvas_scale);
        if canvas_scale > 1.0 || scale <= OUTPUT_SCALE_WARN || !self.is_low_resolution() {
            return None;
        }
        let effective = self.effective_long_side.unwrap_or_default();
        Some(
            Warning::new(
                WarningCode::OutputUpscaled,
                format!(
                    "キャンバスへ {canvas_scale:.2} 倍で置きましたが、素材の中身は長辺 {effective}px \
                     ぶんしか無いので、中身としては {scale:.2} 倍に引き伸ばしています"
                ),
            )
            .with_hint("--canvas を小さくするか --fill-ratio を下げてください")
            .with_data("output_scale", round4(scale))
            .with_data("canvas_scale", round4(canvas_scale))
            .with_data("effective_long_side", effective)
            .with_data(
                "effective_ratio",
                round4(self.effective_ratio.unwrap_or_default()),
            )
            .with_data("threshold", OUTPUT_SCALE_WARN),
        )
    }
}
