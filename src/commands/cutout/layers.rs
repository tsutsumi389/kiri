//! 影（`--shadow`）と反射（`--reflect`）の層を組み、結果 JSON へ落とす。

use crate::cli::CutoutArgs;
use crate::commands::output::round4;
use crate::report::{ReflectReport, ShadowReport};
use crate::transform::reflect::{self, ReflectMode, ReflectSpec};
use crate::transform::shadow::{self, ShadowMode, ShadowSpec};

/// 長辺 1000px 換算の指定を、最終画像の実寸へ掛け戻す。
///
/// `--shadow off` なら `None`。合成しない実行で仕様を組み立てても使い道が無く、
/// 「影の設定は解釈された」という事実だけが下流に残ると、どこかで誤って
/// 効いてしまう余地を作る。
pub(super) fn resolve_shadow(args: &CutoutArgs, long_side: u32) -> Option<ShadowSpec> {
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
pub(super) fn resolve_reflect(args: &CutoutArgs, long_side: u32) -> Option<ReflectSpec> {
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
pub(super) struct Layers<'a> {
    pub(super) shadow: Option<&'a ShadowSpec>,
    pub(super) reflect: Option<&'a ReflectSpec>,
}

impl Layers<'_> {
    /// 敷く層が 1 つでもあるか。
    ///
    /// `--flatten` の塗り順を組み替えるかどうかがこれで決まる（`place_on_canvas`）。
    pub(super) fn any(self) -> bool {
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
pub(super) fn compose_layers(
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
