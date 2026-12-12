//! `kiri crop` — 矩形を切り出し、必要なら寸法を合わせて書く。
//!
//! **人が見るための画像を作る入口である。** 切り抜きの出来をペインで確かめる
//! （`plugins/kiri-review`）には、指摘の範囲を原寸で切り出して拡大した画像と、
//! 透過を市松模様の上に重ねた縮小が要る。それを OS の道具（macOS の `sips` /
//! Quick Look / AppKit）に頼ると、kiri が動く所でもレビューは動かない。
//! 向きの適用・色の正規化・書き出しは kiri が既に持っているので、ここでは
//! 「どこを切るか」と「透過を何の上に見せるか」だけを足す。

use std::time::Instant;

use image::RgbaImage;

use crate::cli::CropArgs;
use crate::commands::output;
use crate::error::{Error, ErrorCode, Result};
use crate::image_io::load;
use crate::report::{CropReport, ProcessReport};
use crate::transform::{ResizeSpec, apply, plan};

/// 市松模様の 1 マスの一辺（出力の px）
pub const CHECKER_SIZE: u32 = 8;
/// 市松模様の明るいマスと暗いマス。透過の縁に残った白い背景も灰色の背景も見えるよう、
/// 白と薄い灰色を交互に置く
pub const CHECKER_LIGHT: [u8; 3] = [255, 255, 255];
pub const CHECKER_DARK: [u8; 3] = [199, 199, 199];

pub fn run(args: &CropArgs) -> Result<ProcessReport> {
    let started = Instant::now();
    let (output_plan, output_warnings) = output::prepare(&args.out)?;

    let loaded = load::load_with(&args.input, &args.color.to_load_options())?;
    let (w, h) = (loaded.width(), loaded.height());
    let rect = match args.rect {
        Some(r) => check_rect(r, (w, h))?,
        None => [0, 0, w - 1, h - 1],
    };
    let cut = if rect == [0, 0, w - 1, h - 1] {
        loaded.image.clone()
    } else {
        image::imageops::crop_imm(
            &loaded.image,
            rect[0],
            rect[1],
            rect[2] - rect[0] + 1,
            rect[3] - rect[1] + 1,
        )
        .to_image()
    };

    let mut warnings = loaded.warnings();
    warnings.extend(output_warnings);

    let sized = if args.width.is_some() || args.height.is_some() {
        let source = (cut.width(), cut.height());
        let spec = ResizeSpec {
            width: args.width,
            height: args.height,
            fit: args.fit,
            allow_upscale: args.allow_upscale,
        };
        let plan = plan(source, &spec)?;
        if args.allow_upscale && (plan.scaled.0 > source.0 || plan.scaled.1 > source.1) {
            warnings.push(output::upscaled(source, plan.scaled));
        }
        apply(&cut, &plan)?
    } else {
        cut
    };

    let finished = if args.checker {
        on_checker(&sized)
    } else {
        sized
    };

    let mut report = output::finish(
        &args.input,
        &loaded,
        &finished,
        &args.out,
        &output_plan,
        started,
        warnings,
    )?;
    report.crop = Some(CropReport {
        rect,
        source_has_alpha: loaded.has_alpha,
        checker: args.checker,
    });
    Ok(report)
}

/// `--rect` が画像の中に収まるか確かめる。はみ出しは詰めずに断る。
///
/// **黙って画像の端で切り詰めない。** 渡す側はその矩形を元の座標へ戻して
/// 使う（拡大の上で選んだ範囲を元画像の画素へ戻す）ので、切り詰めた結果を
/// 返すと、戻した位置が実際の画素とずれる
fn check_rect(r: [u32; 4], (w, h): (u32, u32)) -> Result<[u32; 4]> {
    if r[2] >= w || r[3] >= h {
        return Err(Error::new(
            ErrorCode::InvalidBbox,
            format!(
                "--rect {},{},{},{} が画像（{w}x{h}、右下の画素は {},{}）からはみ出しています",
                r[0],
                r[1],
                r[2],
                r[3],
                w - 1,
                h - 1
            ),
        )
        .with_hint("座標は EXIF の向きを適用した後の画素で、右と下の端を含みます"));
    }
    Ok(r)
}

/// 透過を市松模様の上に重ね、不透明にする。マスは出力の画素で数える
pub fn on_checker(image: &RgbaImage) -> RgbaImage {
    let mut out = RgbaImage::new(image.width(), image.height());
    for (x, y, p) in out.enumerate_pixels_mut() {
        let s = image.get_pixel(x, y).0;
        let dark = ((x / CHECKER_SIZE) + (y / CHECKER_SIZE)) % 2 == 1;
        let bg = if dark { CHECKER_DARK } else { CHECKER_LIGHT };
        let a = u32::from(s[3]);
        let mix = |c: u8, b: u8| ((u32::from(c) * a + u32::from(b) * (255 - a) + 127) / 255) as u8;
        p.0 = [mix(s[0], bg[0]), mix(s[1], bg[1]), mix(s[2], bg[2]), 255];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rect_inside_the_image_is_kept_as_is() {
        assert_eq!(check_rect([0, 0, 9, 4], (10, 5)).unwrap(), [0, 0, 9, 4]);
    }

    #[test]
    fn a_rect_past_the_edge_is_refused() {
        let e = check_rect([0, 0, 10, 4], (10, 5)).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidBbox);
    }

    #[test]
    fn the_checker_shows_through_transparency_only() {
        let mut img = RgbaImage::new(16, 1);
        img.put_pixel(0, 0, image::Rgba([10, 20, 30, 255]));
        let out = on_checker(&img);
        assert_eq!(out.get_pixel(0, 0).0, [10, 20, 30, 255]);
        assert_eq!(out.get_pixel(1, 0).0, [255, 255, 255, 255]);
        assert_eq!(out.get_pixel(8, 0).0, [199, 199, 199, 255]);
    }
}
