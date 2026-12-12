//! 見るための出力（`crop.*` と `kiri compare` の結果）。

use crate::report::FieldEntry;

fn entry(
    path: &'static str,
    appears_in: &'static str,
    unit: &'static str,
    nullable: Option<&'static str>,
    summary: &'static str,
    notes: Option<&'static str>,
) -> FieldEntry {
    FieldEntry {
        path,
        appears_in: vec![appears_in],
        unit,
        nullable: nullable.is_some(),
        null_means: nullable,
        warns: vec![],
        gates: None,
        summary,
        notes,
    }
}

/// `kiri crop` の `crop` ブロックと、`kiri compare` の測り。
pub(super) fn entries() -> Vec<FieldEntry> {
    vec![
        entry(
            "crop.rect",
            "crop",
            "list",
            None,
            "切り出した入力の矩形 [x1, y1, x2, y2]（画素、両端を含む）",
            Some(
                "座標は EXIF の向きを適用した後の入力画素で、outputs[].source_rect と同じ綴り。\
                 --rect を省けば画像全体になる。出力の寸法は outputs[] が言う",
            ),
        ),
        entry(
            "crop.source_has_alpha",
            "crop",
            "bool",
            None,
            "入力に不透明でない画素が 1 つでもあったか",
            Some(
                "info の has_alpha と同じ意味。--checker や --flatten で出力が不透明になっても入力の事実を言う",
            ),
        ),
        entry(
            "crop.checker",
            "crop",
            "bool",
            None,
            "透過を市松模様の上に重ねたか（--checker）",
            None,
        ),
        entry(
            "missing",
            "compare",
            "ratio",
            None,
            "欠け: 正解では商品なのに出力に無い量（正解の商品の面積に対する割合）",
            Some(
                "アルファを重みに全画素を数えるので、縁の半透明も入る。縁の帯を除いて二値で\
                 数えるベンチより大きめに出る",
            ),
        ),
        entry(
            "leak",
            "compare",
            "ratio",
            None,
            "漏れ: 正解では背景なのに出力にある量（正解の商品の面積に対する割合）",
            None,
        ),
        entry(
            "truth_area",
            "compare",
            "ratio",
            None,
            "正解の商品が出力画像に占める割合",
            Some("0 なら missing と leak は 0 になる（割る面積が無い）"),
        ),
        entry(
            "cell_px",
            "compare",
            "px",
            None,
            "誤差の太さを測った升の一辺（入力画像の px）",
            Some("出力画像の画素で 2 の冪に丸めた升を、入力画像の px へ戻した値。およそ 32 になる"),
        ),
        entry(
            "regions[].missing_px",
            "compare",
            "px",
            None,
            "その範囲の欠けの太さ（入力画像の px）",
            Some(
                "範囲に掛かる升ごとに欠けを平均し、最大の「平均 × 升の一辺」を入力画像の px で返す。\
                 輪郭がまっすぐ升を横切っていれば、ずれの幅になる。升の一辺で頭打ちになる。\
                 画像の外の範囲は要素ごと null になる",
            ),
        ),
        entry(
            "regions[].leak_px",
            "compare",
            "px",
            None,
            "その範囲の漏れの太さ（入力画像の px）",
            None,
        ),
        entry(
            "output",
            "compare",
            "path",
            Some("-o を渡さず、測るだけだった"),
            "差分の合成画像を書いた先",
            Some("市松模様の上に出力を薄く敷き、欠けを赤、漏れを青で重ねた PNG"),
        ),
    ]
}
