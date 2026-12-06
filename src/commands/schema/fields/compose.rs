//! `kiri compose` の測り（`layers[].*` / `previews[].*` / `free_regions.*` ほか）。

use std::sync::LazyLock;

use crate::report::{FieldEntry, FieldThreshold};
use crate::warning::WarningCode;

/// `free_regions.margin` の読み方。既定の距離を定数から差し込む。
static FREE_MARGIN_NOTE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "既定は round(canvas の幅 × {} / 1280)（1280 幅で {}px）で、--free-margin で\
         上書きできる（端数は切り上げる。上限は {}px で、それを超える値は断る。\
         キャンバスの辺より広い値も切り詰めずにそのまま空け、ここに返す）。障害物を一辺 2 × margin + 1 の正方形で膨らませた\
         のと同じ距離で、チェビシェフ距離で margin 以下の画素を候補に含めない。\
         **候補の rect をそのまま文字の rect に書けば、文字が rect に収まる限り、この距離より商品に近づく\
         ことは無い**",
        crate::compose::free::MARGIN_AT_1280,
        crate::compose::free::default_margin(1280),
        crate::compose::MAX_CANVAS_SIDE
    )
});

/// `free_regions.min_size` の読み方。
static FREE_MIN_SIZE_NOTE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "高さは --profile があれば、最も狭い表示で {}px になる文字 1 行の高さ\
         （ceil({} × canvas の幅 / 表示幅)。note なら 98）、無ければ canvas の短辺の {}% \
         の切り上げ。幅は高さの 2 倍（2 文字を下回る幅に見出しは入らない）。\
         読めない大きさの文字しか入らない候補は、出しても使い道が無い",
        crate::compose::display::MIN_DISPLAY_SIZE,
        crate::compose::display::MIN_DISPLAY_SIZE,
        crate::compose::free::MIN_HEIGHT_PERCENT_OF_SHORT_SIDE
    )
});

/// `free_regions.regions[]` の読み方。上限と捨てる割合を定数から差し込む。
static FREE_REGIONS_NOTE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "**避けるのは decoration でない画像の不透明度が 0 でない画素と、全ての文字の \
         placed の矩形である。** 画像は外接矩形（opaque_rect）ではなく画素で避けるので、\
         外接矩形の内側の空きにも候補が出る。不透明度 1〜3 の Lanczos の裾も避ける。\
         **位置を決めたい文字の層は spec から抜いて引く**——残すとその文字自身が移動先を\
         塞ぐ。subject 以外の画像（ロゴなど）も避ける\
         （layer_overlap が subject だけを数えるのとは線引きが違う）。図形と decoration \
         の画像は文字を載せる下地なので避けない——背景の写真の上で読めるかは見ていない。\
         並びは面積の大きい順、同じなら (y, x) の小さい順、それも同じなら幅の小さい順\
         （同じ左上の縦長と横長は縦長が先）で、最大 {} 個。既に返した\
         候補のどれか 1 つに面積の {}% 以上が入るものは捨てる（角で重なる横長と縦長は\
         両方残る）。**kiri は置かない**——候補の 1 つを文字の rect に書くのは spec の側で\
         ある",
        crate::compose::free::MAX_REGIONS,
        crate::compose::free::MAX_CONTAINED * 100.0
    )
});

/// `layers[].size_range.min` の読み方。表示上の大きさの線を定数から差し込む。
static SIZE_RANGE_MIN_NOTE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "**--size-range を渡した実行の文字の層にだけ size_range のキーが出る**（画像と\
         図形の層には無い）。ceil({} × canvas の幅 / 最も狭い測る表示の幅)\
         （1280 幅の note なら 98）で、TEXT_ILLEGIBLE_AT_DISPLAY の too_small の hint が\
         「size を N 以上に」と言う N と同じ式・同じ丸めである。押さえるのは too_small \
         だけで、strokes_lost と low_contrast を消す size は言わない。role は問わない\
         （decoration の文字にも出す）。**stroke.width 未満の size は書けない**\
         （SPEC_INVALID）——min がそれを下回るときは、stroke.width 以上を書く",
        crate::compose::display::MIN_DISPLAY_SIZE
    )
});

/// `layers[].size_range.max` の読み方。見積もりの定数を差し込む。
static SIZE_RANGE_MAX_NOTE: LazyLock<String> = LazyLock::new(|| {
    format!(
        "**書いたら確実に収まる整数である。** spec の size と max({} × size, {}) の 2 点で\
         4 辺のはみ出しを size の 1 次式として解いて見積もり、その値と + 1 を組み直して\
         確かめる（外れていれば 1 ずつ {} 回まで歩き、それでも決まらなければ二分探索で\
         詰める）。max で組めば text_overflow は 0、max + 1 で組めば 0 より大きい。\
         縁取りの幅は size に依らない定数として効き、stroke.width を下回る値は返さない\
         （spec に書けない）。**min > max でもそのまま返す**——size をいじっても解けない\
         ので、lines を割るか rect を広げる。max も limited_by も null なら、どの整数も\
         収まらない（rect が縁の幅の 2 倍に届かないなど）ので、rect を広げるか stroke を\
         細くする。今の size が範囲の中かどうかは spec の size と比べる。**はみ出しは size \
         について単調（大きくするほど減らない）という前提で探す**——placed の 4 辺は size \
         の 1 次式か、縁の矩形との入れ替わりでできる区分的な 1 次式である",
        crate::compose::size::S1_FACTOR,
        crate::compose::size::S1_FLOOR,
        crate::compose::size::STEPS
    )
});

/// compose が返す値。
pub(super) fn entries() -> Vec<FieldEntry> {
    let compose = || vec!["compose"];
    // compose の測り。**`--fail-on` の指標の綴りはこの `path` の末尾である**
    // （cutout の指標が `mask.*` の末尾であるのと同じ規約）。しきい値は
    // `measure` の定数をそのまま引く——書き写すと、線を動かしたときに
    // schema だけが古い値を配る
    vec![
        FieldEntry {
            path: "layers[].placed",
            appears_in: compose(),
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "実際に置かれた矩形 [x, y, 幅, 高さ]",
            notes: Some(
                "spec が書いた rect とは違う値になる。画像は枠へ内接して縮み、文字は\
                 組んだ結果の外接矩形になる（stroke があれば縁を含む）。図形は rect\
                 そのもの。**余白を計算できるのはこちらである**",
            ),
        },
        FieldEntry {
            path: "layers[].opaque_rect",
            appears_in: compose(),
            unit: "list",
            nullable: true,
            null_means: Some("文字・図形のレイヤ、または 1 画素も不透明でない画像"),
            warns: vec![],
            gates: None,
            summary: "画像の不透明な画素（不透明度が 0 でない）が実際に占める矩形 [x, y, 幅, 高さ]",
            notes: Some(
                "画素の格子へ外向きに丸めた整数。placed は素材の矩形なので、\
                 trim: none の素材の透過の余白まで含む。\
                 **商品が実際にどこを占めるかはこちらで見る。** outside_safe_area は\
                 この矩形で判定する",
            ),
        },
        FieldEntry {
            path: "layers[].text_overflow",
            appears_in: compose(),
            unit: "px",
            nullable: true,
            null_means: Some("画像・図形のレイヤ（はみ出しは文字にだけ測る）"),
            warns: vec![FieldThreshold {
                code: WarningCode::TextOverflow,
                operator: "gt",
                threshold: 0.0,
            }],
            gates: None,
            summary: "文字が rect からはみ出した量（4 辺のうち最も大きい 1 つ）",
            notes: Some(
                "**どの向きであれ最も大きい 1 つ**で、向きまで要るなら rect と placed の\
                 差で出る。kiri は縮めも折り返しもしないので、直すのは spec の側である",
            ),
        },
        FieldEntry {
            path: "layers[].text_contrast",
            appears_in: compose(),
            unit: "ratio",
            nullable: true,
            null_means: Some(
                "role が decoration、画像・図形のレイヤ、または 1 画素も描かれなかった",
            ),
            warns: vec![FieldThreshold {
                code: WarningCode::TextContrastLow,
                operator: "lt",
                threshold: crate::compose::measure::MIN_CONTRAST,
            }],
            gates: None,
            summary: "文字と、その文字が実際に載っている背後とのコントラスト比",
            notes: Some(
                "**背景色の指定からではなく実測である**\
                 ——下に画像が敷いてあればそこが背後で、ちょうどそこが読めなくなる。\
                 しきい値 4.5 は WCAG 2.1 の AA（kiri が決めた数ではない）。\
                 **stroke のある層では塗りの色と縁の色の比と、塗りと縁の下の地の比の\
                 良いほう**（縁は字の背後になるが、塗りと同じ色の縁は字を分けない）",
            ),
        },
        FieldEntry {
            path: "layers[].text_obscured",
            appears_in: compose(),
            unit: "ratio",
            nullable: true,
            null_means: Some("画像・図形のレイヤ、または 1 画素も描かれなかった"),
            warns: vec![FieldThreshold {
                code: WarningCode::TextObscured,
                operator: "gt",
                threshold: crate::compose::measure::MAX_OBSCURED,
            }],
            gates: None,
            summary: "文字が覆う画素のうち、自分より後の層に塗られた割合",
            notes: Some(
                "**text_contrast と対で読む。** あちらは背後しか見ないので、\
上から塗り潰された文字でも高い値を返す",
            ),
        },
        FieldEntry {
            path: "layers[].font.path",
            appears_in: compose(),
            unit: "path",
            nullable: true,
            null_means: Some(
                "画像・図形のレイヤ（layers[].font ごと null）、または字体がファイルとして辿れない",
            ),
            warns: vec![],
            gates: None,
            summary: "この文字の層を実際に組んだ字体のファイル",
            notes: Some(
                "**その層の weight で引いた face のファイルである**（最上位の font.path は\
                 最上位の指定を weight 400 で引いたもの）。layers[].font には family / \
                 sha256 / weight も並び、weight は**実際に描かれる太さ**で spec の weight \
                 ではない。違えば FONT_WEIGHT_UNAVAILABLE が出ている",
            ),
        },
        FieldEntry {
            path: "layers[].layer_overlap",
            appears_in: compose(),
            unit: "ratio",
            nullable: true,
            null_means: Some("role が subject のレイヤが 1 つも無い、または図形のレイヤ"),
            warns: vec![FieldThreshold {
                code: WarningCode::LayersOverlap,
                operator: "gt",
                threshold: crate::compose::measure::MAX_SUBJECT_OVERLAP,
            }],
            gates: None,
            summary: "文字が覆う画素のうち、subject の不透明部分と重なった比",
            notes: Some(
                "**外接矩形ではなく字が実際に覆う画素で数える**ので、行間の空白は\
                 重なりに入らない",
            ),
        },
        FieldEntry {
            path: "layers[].outside_safe_area",
            appears_in: compose(),
            unit: "bool",
            nullable: true,
            null_means: Some(
                "spec に safe_area が無い、図形のレイヤ、または role が decoration の画像",
            ),
            warns: vec![],
            gates: None,
            summary: "そのレイヤが safe_area の外へ出たか",
            notes: Some(
                "画像は opaque_rect（不透明な画素）で判定し、透過の余白が外へ出ても\
                 言わない。role が decoration の画像は測らない——全面に敷いた背景の\
                 写真は外へ出るのが当然で、切られても欠ける情報は無い。1 画素も不透明でない画像は false。文字は placed で判定する。\
                 **範囲は spec が書く**——どこまでが切られずに残るかは媒体ごとに違い、\
                 出典も媒体の側にある。--profile を渡して spec が省いたときは、\
                 profile の範囲を使う（null と書いても同じ）。比が profile と同じ\
                 （PROFILE_ASPECT_MISMATCH が出ない）なら比で合わせ、外れていれば\
                 表示側が中央を規格の比へ切り取った後に残る範囲になる\
                 （1280x720 の note なら [0, 133, 1280, 454]）",
            ),
        },
        // 縮小表示の測り。`--fail-on` の綴りは `display_*` で、path の末尾とは
        // 違う（入れ子のキーを全層・全表示にわたって畳んだ量なので）
        FieldEntry {
            path: "layers[].display[].size_px",
            appears_in: compose(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![FieldThreshold {
                code: WarningCode::TextIllegibleAtDisplay,
                operator: "lt",
                threshold: crate::compose::display::MIN_DISPLAY_SIZE,
            }],
            gates: None,
            summary: "--profile の表示幅へ縮めたときの文字の大きさ（size × 表示幅 / canvas の幅）",
            notes: Some(
                "**--profile を渡し、role が decoration でなく、原寸で 1 画素でも\
                 描かれた文字の層にだけ出る**（それ以外では display のキーごと無い。\
                 描かれなかった層は TEXT_NOT_RENDERED が言う）。表示幅がキャンバスの\
                 幅以上の表示は縮小にならないので測らず、display[] に行ごと出ない\
                 （1 つも測らなければ空の配列）。em で測るので CSS の font-size と\
                 同じ量で、spec の size から逆算できる。11 は Apple の HIG が本文の最小と\
                 する 11pt（kiri が決めた数ではない）。--fail-on では display_text_size \
                 が全層・全表示の最小を見る",
            ),
        },
        FieldEntry {
            path: "layers[].display[].contrast",
            appears_in: compose(),
            unit: "ratio",
            nullable: true,
            null_means: Some(
                "縮めた絵に前景（被覆 0.5 以上）か背景（被覆 0.05 未満）の画素が 1 つも無い",
            ),
            warns: vec![FieldThreshold {
                code: WarningCode::TextIllegibleAtDisplay,
                operator: "lt",
                threshold: crate::compose::measure::MIN_CONTRAST,
            }],
            gates: None,
            summary: "--profile の表示幅へ縮めた絵での、見えている前景と背景のコントラスト比",
            notes: Some(
                "**text_contrast とは量の定義が違う。** あちらは原寸の文字色と背後、\
                 こちらは全層を重ねた絵を面積平均で縮めてから、その文字の被覆が 0.5 以上の\
                 画素（前景）と、外接矩形の中で 0.05 未満の画素（背景）の相対輝度の中央値を\
                 比べる。細い線は地の色と混ざって前景が薄まるので、原寸で 4.5 を超えても\
                 ここで下回ることがある。透過は出力が透過を保てるなら白（note の一覧の地）、\
                 保てないなら潰す色へ重ねてから縮める。--fail-on では display_contrast \
                 が全層・全表示の最小を見る（null は数えない）",
            ),
        },
        FieldEntry {
            path: "layers[].display[].reasons",
            appears_in: compose(),
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "読めないと判断した理由。too_small / strokes_lost / low_contrast",
            notes: Some(
                "**1 つでも当たれば legible は false** で、TEXT_ILLEGIBLE_AT_DISPLAY が\
                 出る。strokes_lost は縮めた被覆が 0.5 に届く画素が 1 つも無い\
                 （線が 1px 未満に潰れた）ことで、--fail-on では display_strokes_lost が\
                 旗として見る",
            ),
        },
        FieldEntry {
            path: "layers[].display[].against",
            appears_in: compose(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "縁取りのある層で、縮めた絵の背景として何と比べたか。stroke / ground",
            notes: Some(
                "**layers[].stroke を書いた層にだけ出る**（無い層ではキーごと無い）。\
                 stroke は縮めても残った縁（塗りの被覆が 0.05 未満で、塗り + 縁の被覆が\
                 0.5 以上の画素）と比べた、ground は縁の外の地（塗り + 縁の被覆が 0.05 未満）\
                 と比べた。縁が縮小で地に溶けたときは ground になる。縁が残っても縁との比が\
                 4.5 に届かなければ地とも比べ、良いほうを採って名乗る（塗りと同じ色の縁は\
                 字を地から分けていないので、地と比べる）。**縁が溶けての ground なら縁は\
                 効いていない**——縮小で 1px 以上残るには、width が canvas の幅 / 表示幅（px）\
                 以上要る",
            ),
        },
        // `--size-range`（15-phase-34.md）。**範囲を返すだけで、size は書き換えない**
        FieldEntry {
            path: "layers[].size_range.min",
            appears_in: compose(),
            unit: "px",
            nullable: true,
            null_means: Some(
                "--profile が無いか、測る表示（表示幅がキャンバスの幅より狭い表示）が 1 つも無い",
            ),
            warns: vec![],
            gates: None,
            summary: "--profile の最も狭い測る表示で、表示上 11px に届く最小の整数 size",
            notes: Some(&SIZE_RANGE_MIN_NOTE),
        },
        FieldEntry {
            path: "layers[].size_range.max",
            appears_in: compose(),
            unit: "px",
            nullable: true,
            null_means: Some(
                "収まる整数が 1 つも無い（limited_by も null）か、どれだけ大きくしても\
                 はみ出さない（limited_by が none）",
            ),
            warns: vec![],
            gates: None,
            summary: "この rect・lines・weight・line_height・align・font・stroke のまま、text_overflow が 0 になる最大の整数 size",
            notes: Some(&SIZE_RANGE_MAX_NOTE),
        },
        FieldEntry {
            path: "layers[].size_range.limited_by",
            appears_in: compose(),
            unit: "enum",
            nullable: true,
            null_means: Some("収まる整数が 1 つも無い（max も null）"),
            warns: vec![],
            gates: None,
            summary: "上限を決めた向き。width（最も長い行の幅）/ height（行の積み上げ）/ none（上限が無い）",
            notes: Some(
                "max + 1 で組んだときに最も大きくはみ出した辺で言う（左右なら width、\
                 上下なら height）。width なら lines を割るか rect を広げる、height なら\
                 行を減らすか line_height を詰めるか rect を高くする。none は字が 1 つも\
                 組めず placed が rect の左上に潰れた層などで、max は null になる",
            ),
        },
        FieldEntry {
            path: "previews[].display",
            appears_in: compose(),
            unit: "enum",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--preview が書いた絵の表示の名前（layers[].display[].name と同じ綴り）",
            notes: Some(
                "**--preview を渡したときだけ previews のキーが出る。** 並びは \
                 compose_profiles[].displays[] の並びで、表示幅がキャンバスの幅以上の表示は\
                 測らないので並ばない",
            ),
        },
        FieldEntry {
            path: "previews[].path",
            appears_in: compose(),
            unit: "path",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--preview が書いた PNG。出力の隣の <出力の stem>.<display>.png",
            notes: Some(
                "縮小の測りが見た絵そのもの（透過を白か潰す色へ重ね、面積平均で縮め、\
                 8bit へ丸めた RGB）で、画素から計算した相対輝度は display[] の測りが使った\
                 輝度と一致する。出力とプレビューの先は描く前に全部確かめ（既存のファイルは \
                 --force が無ければ、ディレクトリは --force があっても断る）、全部を\
                 エンコードしてから書く。書く途中で失敗したら、その実行が新しく作った\
                 ファイルは消す（--force で上書きしたファイルは戻せない）",
            ),
        },
        FieldEntry {
            path: "previews[].width",
            appears_in: compose(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "プレビューの幅。表示の CSS px（拡大しない）",
            notes: None,
        },
        FieldEntry {
            path: "previews[].height",
            appears_in: compose(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "プレビューの高さ。round(canvas の高さ × 表示幅 / canvas の幅)",
            notes: None,
        },
        FieldEntry {
            path: "free_regions.within",
            appears_in: compose(),
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "--free-regions が空きを探した範囲 [x, y, 幅, 高さ]。safe_area があればそれ、無ければキャンバス全体",
            notes: Some(
                "**--free-regions を渡したときだけ free_regions のキーが出る。** \
                 safe_area はキャンバスへ切り詰め、画素の格子へ内向きに丸めた整数で返す\
                 （1/64px までの端数は見逃す）。--profile が safe_area を埋めた spec では\
                 その値になる",
            ),
        },
        FieldEntry {
            path: "free_regions.margin",
            appears_in: compose(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "障害物から空けた距離。候補と障害物の画素の間には少なくともこの数の画素が挟まる",
            notes: Some(&FREE_MARGIN_NOTE),
        },
        FieldEntry {
            path: "free_regions.min_size",
            appears_in: compose(),
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "これより小さい候補は捨てた [幅, 高さ]",
            notes: Some(&FREE_MIN_SIZE_NOTE),
        },
        FieldEntry {
            path: "free_regions.cell",
            appears_in: compose(),
            unit: "px",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "探索に使った格子の大きさ。候補の座標は within の左上からこの倍数へ内向きに丸まる",
            notes: Some(
                "固定で、変えられない。within の右端と下端だけは端数のまま線にするので、\
                 候補の右端・下端は within の端に一致することがある。極大な空き矩形の数は\
                 輪郭のギザギザの数に比例して増えるので、原寸ではなく格子の上で並べる",
            ),
        },
        FieldEntry {
            path: "free_regions.regions[].rect",
            appears_in: compose(),
            unit: "list",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "文字を置ける空き矩形 [x, y, 幅, 高さ]（整数）。中のどの画素も障害物から margin を超えて離れている",
            notes: Some(&FREE_REGIONS_NOTE),
        },
        FieldEntry {
            path: "free_regions.regions[].area_ratio",
            appears_in: compose(),
            unit: "ratio",
            nullable: false,
            null_means: None,
            warns: vec![],
            gates: None,
            summary: "候補の面積の within に対する比",
            notes: None,
        },
    ]
}
