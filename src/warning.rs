//! 警告型。
//!
//! `error.rs` の冒頭で宣言しているのと同じ原則を警告にも適用する。
//! **AI エージェントから使われる前提のため、警告も機械可読な `code` を必ず持つ。**
//! 日本語の散文を文字列マッチさせるのは、文言を推敲した瞬間に呼び出し側が壊れる
//! 契約であり、エラー側で避けたものを警告側でだけ許す理由が無い。
//!
//! `hint` には次に試すべき手がかりを、`data` には判断に使った数値そのものを入れる。
//! `data` を分けて持つのは、`message` に埋め込んだ数値をエージェントが正規表現で
//! 抜き直す事態を避けるためである。文言は変わりうるが、キーと数値は契約になる。

use serde::Serialize;
use serde_json::{Map, Value};

/// 警告の一覧。**これが唯一の定義である。**
///
/// `WarningCode` そのものと、`kiri schema` が配る一覧と、意味の説明を 1 つの表から
/// 生成する。別々に持つと必ず離れ、離れた表は「載っていない code が飛んでくる」
/// という、受け手が分岐を書きようがない壊れ方をする。ここへ足す以外に警告を
/// 作る方法が無いので、その状態が構造的に起こらない。
///
/// `summary` は「何が起きたか」を 1 行で言う。個々の実行が返す `message` とは別で、
/// **こちらは事前に読むためのもの**である。`message` は数値を含み実行ごとに変わるが、
/// `summary` は分岐を書く前に code の意味を知るために引く。
///
/// `remedy` は「出たら何を試すか」を言う。**全項目に書かせる**——書き忘れると
/// コンパイルが通らない。直すものが無い警告は `None` と明示する。実行時の `hint` とは
/// 役目が違い、`hint` はその実行の数値を埋めた 1 手（`--bbox 0,0.354,...`）、
/// `remedy` は数値を持たない一般の手順で、hint が付かない警告でも次の一手を決められる。
/// **実行できない手は書かない。** 試しても動かないノブを勧めるのは、何も言わないより悪い
macro_rules! warning_catalog {
    ($($variant:ident = $code:literal => $summary:literal, remedy: $remedy:expr,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum WarningCode {
            $($variant,)*
        }

        impl WarningCode {
            /// 契約に載っているすべての警告。
            pub const ALL: &'static [WarningCode] = &[$(WarningCode::$variant,)*];

            pub fn as_str(self) -> &'static str {
                match self {
                    $(WarningCode::$variant => $code,)*
                }
            }

            pub fn summary(self) -> &'static str {
                match self {
                    $(WarningCode::$variant => $summary,)*
                }
            }

            /// この警告が出たときに試す手。`None` は「直すものが無い」——
            /// 起きたことを知らせるだけの警告である。
            pub fn remedy(self) -> Option<&'static str> {
                match self {
                    $(WarningCode::$variant => $remedy,)*
                }
            }
        }
    };
}

warning_catalog! {
    LowUniformity = "LOW_UNIFORMITY"
        => "背景の均一度が低い（単色背景ではない）",
        remedy: Some("まず preview で結果を確かめる。背景が残っているときだけ、kiri info の hint が勧める --bbox <値> --normalized を渡すか、--fg-polygon / --bg-polygon で範囲を渡す"),
    BboxRecommended = "BBOX_RECOMMENDED"
        => "背景が不均一で背景側が前景として残っている。bbox で解ける",
        remedy: Some("hint の --bbox <値> --normalized をそのまま渡す"),
    SubjectTouchesEdge = "SUBJECT_TOUCHES_EDGE"
        => "前景が画像の外周に接している（商品の見切れ）",
        remedy: Some("商品が本当に見切れているなら撮り直す。見切れていないのに出るなら、--bbox で商品を囲うか、外周に残った背景を --bg-polygon で指す"),
    MultipleSubjects = "MULTIPLE_SUBJECTS"
        => "商品と呼べる大きさの塊が 2 つ以上写っている。どれを残すかは kiri には決められない",
        remedy: Some("subject.candidates から残すものを選び、その normalized_bbox を --bbox <値> --normalized へ渡す（1 つだけ切り抜ける）。全部を 1 枚に残すなら --bbox を付けずに切り抜く。候補ごとに別の画像へ分けるなら、候補ごとに cutout を回す"),
    NotSeparable = "NOT_SEPARABLE"
        => "主体と背景の色差が背景自身のばらつきを下回る。調整では改善しない",
        remedy: Some("数値の調整では直らない。--trimap か --fg-polygon / --bg-polygon でどこが商品かを渡すか、--segment isnet を試す。それでも駄目なら撮り直す"),
    ForegroundTooSmall = "FOREGROUND_TOO_SMALL"
        => "前景比率が小さすぎる。商品が消えている可能性がある",
        remedy: Some("--tolerance を下げるか、--bbox / --fg-polygon で商品の範囲を渡す"),
    ForegroundTooLarge = "FOREGROUND_TOO_LARGE"
        => "前景比率が大きすぎる。背景が残っている可能性がある",
        remedy: Some("--tolerance を上げるか、残った背景を --bg-polygon で指す"),
    HaloRemains = "HALO_REMAINS"
        => "境界に背景色のままの縁が残っている。--optimize が tolerance を探索する",
        remedy: Some("--auto か --optimize を付ける（tolerance を探索する。--auto で探索が走っていれば、この手は済んでいる。手で上げてもよいが、効く範囲は狭いので --dry-run で確かめる）。探索しても残るなら、data.regions の区間を --bg-polygon で指すか --trimap を渡す。どこに残っているかは data.regions が悪い順に言う"),
    ContourRough = "CONTOUR_ROUGH"
        => "輪郭がギザギザに蛇行している。背景のテクスチャが輪郭に乗っている",
        remedy: Some("数値の調整では直らない。--auto か --edge-repair auto を付ける（粗い区間だけ境界を解き直す。HALO_REMAINS などが一緒に出ていれば、先にそちらを --optimize で消す。--auto は両方を自分で進めるので、付けていればこの手は済んでいる）。それでも残るなら、--debug-mask のマスクを外部の道具で縮めて --trimap を作る。確定背景を輪郭の数 px 内側から、確定前景を 20px ほど内側から取り、そのあいだを不明の帯にする。どこが粗いかは data.regions が悪い順に言う"),
    RimContaminated = "RIM_CONTAMINATED"
        => "縁の色が商品より背景に近い（HALO_REMAINS も出ていれば --optimize で減る）",
        remedy: Some("HALO_REMAINS も出ていれば --optimize を付ける。単独で出ているなら CONTOUR_ROUGH と同じく --edge-repair auto を付ける（--auto はどちらも自分で進める）。残るなら --trimap を渡す。どこが汚れているかは data.regions が悪い順に言う"),
    MattingNotConverged = "MATTING_NOT_CONVERGED"
        => "closed-form matting が反復の上限で止まった。帯のアルファは解き切れていない",
        remedy: Some("--matting guided に戻す"),
    EdgeThresholdRaised = "EDGE_THRESHOLD_RAISED"
        => "背景のテクスチャに合わせて輪郭の堤防を引き上げた",
        remedy: None,
    BackgroundFieldUsed = "BACKGROUND_FIELD_USED"
        => "背景が均一でないため、1 色ではなく照明場として推定した（直すものは無い）",
        remedy: None,
    BackgroundFieldSkipped = "BACKGROUND_FIELD_SKIPPED"
        => "外周の帯の大半が背景でないため、照明場を諦めて 1 色で測った",
        remedy: None,
    MaskOrientationIgnored = "MASK_ORIENTATION_IGNORED"
        => "指示の画像が EXIF Orientation を持つが、マスクは生の画素として読むので適用していない",
        remedy: Some("向きを適用済みの（EXIF Orientation を持たない）マスクを渡す"),
    ConstraintEmpty = "CONSTRAINT_EMPTY"
        => "渡した空間的な指示が 1 画素も塗らなかった（空のマスク、画像の外だけを指す多角形）",
        remedy: Some("--normalized の付け忘れと、マスクが空でないかを確かめる"),
    OptimizeNoCleanCandidate = "OPTIMIZE_NO_CLEAN_CANDIDATE"
        => "--optimize が候補をすべて試しても致命的な警告が残った（調整では解けない）",
        remedy: Some("数値の探索では解けない（--auto の実行は探索の結果を採っていない。optimize.adopted を参照。何を返したかは data.returned が言う——\"segment\" ならモデルが示した範囲で切った結果、\"default\" なら既定の 1 回）。--trimap / --fg-polygon / --bg-polygon で範囲を渡すか、--segment isnet を試すか（data.segment_tried が true ならモデルの範囲はもう見ている。data.segment_error があれば、モデルを走らせようとしてその code で失敗している）、撮り直す"),
    SegmentUncertain = "SEGMENT_UNCERTAIN"
        => "モデルが対象を掴めておらず、不明の帯が広すぎる（結果は --segment off に近づく）",
        remedy: Some("--trimap や --bg-polygon で、どこが商品かを直接渡す"),
    ModelPathIgnored = "MODEL_PATH_IGNORED"
        => "--model-path を渡したが --segment off なのでモデルを読んでいない",
        remedy: Some("モデルを使うなら --segment isnet（または auto）を一緒に渡す"),
    ModelSizeUnexpected = "MODEL_SIZE_UNEXPECTED"
        => "--model-path のファイルが既知のモデルと大きさが違う（指定を尊重してそのまま読んだ）",
        remedy: Some("既知のモデルのつもりなら、kiri model list --json の url から取り直す"),
    ModelDigestUnexpected = "MODEL_DIGEST_UNEXPECTED"
        => "--model-path のファイルのダイジェストが既知のモデルと違う（指定を尊重してそのまま読んだ）",
        remedy: Some("既知のモデルのつもりなら、kiri model list --json の url から取り直す"),
    CanvasUpscaled = "CANVAS_UPSCALED"
        => "キャンバス配置で商品を拡大した",
        remedy: Some("粗く見えるなら --fill-ratio か --canvas を小さくするか、解像度の高い素材を使う"),
    Upscaled = "UPSCALED"
        => "resize / 派生で元画像より大きくした",
        remedy: Some("元画像より大きくならない寸法を指定する"),
    ManifestPartial = "MANIFEST_PARTIAL"
        => "一部の項目が失敗したままマニフェストを書いた",
        remedy: Some("results[] の status が error の項目を直して、流し直す"),
    AlphaFlattened = "ALPHA_FLATTENED"
        => "出力形式が透過を保持できないので背景色で合成した",
        remedy: Some("透過を残すなら、出力先の拡張子を .png / .webp / .avif のどれかにする（batch では spec の format）"),
    QualityReduced = "QUALITY_REDUCED"
        => "--max-bytes に収めるため要求品質から品質を落とした",
        remedy: None,
    MaxBytesUnreachable = "MAX_BYTES_UNREACHABLE"
        => "下限品質でも --max-bytes に届かなかった（要求品質のまま書いた）",
        remedy: Some("PNG / WebP なら jpeg か avif に、JPEG なら avif に変える。それでも届かなければ寸法を落とすか --max-bytes を緩める"),
    IccNotEmbedded = "ICC_NOT_EMBEDDED"
        => "画素が sRGB でないので sRGB の ICC を埋め込まなかった（AVIF は AV1 の色情報で sRGB を名乗ったまま）",
        remedy: Some("--no-color-convert を外す"),
    PreviewFailed = "PREVIEW_FAILED"
        => "プレビューを書き出せなかった（本出力の成否とは独立。--dry-run なら本出力は無い）",
        remedy: Some("data.error_code を見る。書き出し先のディレクトリがあり、書き込めるかを確かめる"),
    ColorProfileUnsupported = "COLOR_PROFILE_UNSUPPORTED"
        => "ICC が LUT 型などで sRGB へ変換できなかった",
        remedy: Some("あらかじめ sRGB へ変換した素材を渡す"),
    ColorConversionSkipped = "COLOR_CONVERSION_SKIPPED"
        => "--no-color-convert により色を変換していない",
        remedy: None,
    ColorSpaceUncalibrated = "COLOR_SPACE_UNCALIBRATED"
        => "EXIF が uncalibrated で ICC も無い。sRGB と仮定した",
        remedy: Some("色が合わなければ、あらかじめ sRGB へ変換した素材を渡す"),
    StateNotSaved = "STATE_NOT_SAVED"
        => "batch --state の記録へ書き足せなくなった。成果物は書かれているが、それ以降の項目は記録に無い",
        remedy: Some("記録の置き場所の空きと権限を確かめて、同じ --state で流し直す（記録に無い項目がやり直しになるだけ）"),
    DryRunOutputExists = "DRY_RUN_OUTPUT_EXISTS"
        => "--dry-run の出力先が既にある。本番実行には --force が要る",
        remedy: Some("本番では、上書きしてよいことを確かめてから --force を付ける"),
    ProfileOverridden = "PROFILE_OVERRIDDEN"
        => "--profile が求めた値を明示指定が上書きした（明示 > profile > 既定）",
        remedy: Some("意図した上書きでなければ、明示した指定を外すか、出力先の拡張子を profile の形式に揃える"),
    ProfileUncheckable = "PROFILE_UNCHECKABLE"
        => "lint が検査できない項目を飛ばした（AVIF の画素など）。黙って合格にはしていない",
        remedy: Some("飛ばした項目（data.checks）を検査するなら、同じ設定で PNG / JPEG / WebP のどれかに書き出して kiri lint に掛ける"),
    RotateAutoSkipped = "ROTATE_AUTO_SKIPPED"
        => "--rotate auto を適用しなかった（0 度のまま）。data.reason が no_subject / low_confidence / not_measurable / not_rectangular のどれかを言う",
        remedy: Some("回したいなら --rotate <度> で角度を明示する"),
    SetScaleClamped = "SET_SCALE_CLAMPED"
        => "batch の set が求めた占有率が 1.0 を超えたので 1.0 で止めた（その点だけ目標の高さに届いていない）。data.height_shortfall が不足分を言う",
        remedy: Some("set.align を bbox にするか、set.fill_ratio を下げるか、canvas を横長にする"),
    WhiteBalanceSkipped = "WHITE_BALANCE_SKIPPED"
        => "背景が中性でないため白点を当てなかった。data.reason が not_neutral / no_material / gain_out_of_range / would_clip のどれかを言う",
        remedy: Some("data.reason が would_clip なら --white-balance off にするか撮り直す。それ以外なら --bbox で商品を囲って測り直す"),
    ExposureSkipped = "EXPOSURE_SKIPPED"
        => "背景の水準から露出を正せなかった。data.reason が not_light / no_material / gain_out_of_range / would_clip のどれかを言う",
        remedy: Some("data.reason が would_clip なら --exposure off にするか撮り直す。それ以外なら --bbox で商品を囲って測り直す"),
    SetNotMeasured = "SET_NOT_MEASURED"
        => "batch の set が 1 点も測れなかったので揃えていない（各項目は自分で解決した fill_ratio のまま）",
        remedy: Some("目標の占有率を set.fill_ratio に書く（そのときは測らない）。読めない画像は results[] で確かめる"),
    TextOverflow = "TEXT_OVERFLOW"
        => "compose の文字が rect に収まらなかった。縮めても折り返してもいない（data.text_overflow が px で不足を言う）",
        remedy: Some("rect を広げるか、size を下げるか、lines を短くする"),
    TextContrastLow = "TEXT_CONTRAST_LOW"
        => "compose の文字と、その文字が実際に載っている背後とのコントラスト比が低い（data.text_contrast が実測値。stroke のある層では塗りと縁の色の比と、塗りと縁の下の地の比の良いほう）",
        remedy: Some("文字の color か、その文字が載っている下地を変える。変えられなければ layers[].stroke で縁取るか、文字の下に type: shape の帯を敷く"),
    LayersOverlap = "LAYERS_OVERLAP"
        => "compose の文字が subject の不透明部分と重なっている（data.layer_overlap が文字の面積に対する重なりの比）",
        remedy: Some("文字の rect を商品の外へ寄せる"),
    TextObscured = "TEXT_OBSCURED"
        => "compose の文字が後の層に覆われている。text_contrast は背後を測った値なので、覆われた文字でも高い値を返す（data.text_obscured が覆われた比）",
        remedy: Some("layers の中で、文字を覆っている層より後（配列の末尾側）へ移す。後の層ほど上に描かれる"),
    TextNotRendered = "TEXT_NOT_RENDERED"
        => "compose の文字が 1 画素も描かれなかった。rect がキャンバスの外にあるか、字体にその文字のグリフが無い",
        remedy: Some("rect がキャンバスの中にあるか、字体がその文字を持つかを確かめる"),
    FontGlyphsMissing = "FONT_GLYPHS_MISSING"
        => "compose が要求した字体に、spec の文字のグリフが無い。描けば豆腐が並ぶ（data.missing が欠けている文字を言う）",
        remedy: Some("data.missing の文字を持つ字体を font（その層だけなら layers[].font）で指す"),
    FontWeightUnavailable = "FONT_WEIGHT_UNAVAILABLE"
        => "compose の文字の weight（data.requested）に合う face が字体に無く、別の太さ（data.actual）で描かれる。kiri も usvg も太さを合成しないので、weight を変えても絵が変わらない。可変フォントは wght 軸の範囲の中なら出ない",
        remedy: Some("data.requested の太さの face を持つファイル（W8 など別ウェイトのファイルか、可変フォント）を layers[].font で指す。合わせられなければ weight を data.actual（100 刻みへ丸めた値）にして、指定と絵を一致させる"),
    OutsideSafeArea = "OUTSIDE_SAFE_AREA"
        => "compose の要素が safe_area の外へ出た（表示側で切られる範囲にある）。画像は data.opaque_rect（不透明な画素の矩形）で判定する（文字は data.placed で判定し、opaque_rect は添えない）",
        remedy: Some("要素の rect を safe_area の中へ収める"),
    TextIllegibleAtDisplay = "TEXT_ILLEGIBLE_AT_DISPLAY"
        => "compose --profile の縮小表示で文字が読めない。data.layer の文字を data.display（幅 data.width px）へ縮めた絵で測った。data.reasons が too_small（data.size_px が 11 未満）/ strokes_lost（線が 1px 未満に潰れた）/ low_contrast（data.contrast が 4.5 未満）のどれかを言う",
        remedy: Some("too_small なら size を上げる（要る size は 11 × canvas の幅 / data.width）。low_contrast なら文字色か、その文字が載っている下地を変える。変えられなければ layers[].stroke で縁取る（width は canvas の幅 / data.width 以上——縮小で 1px 以上残る太さ。細い縁は地に溶け、display[].against が ground になる）か、文字の下に type: shape の帯を敷く。既に縁があって display[].against が stroke なら、文字色と縁の color を離すか、size か weight を上げて塗りが縁に埋もれないようにする。strokes_lost なら weight を上げる（FONT_WEIGHT_UNAVAILABLE が同じ層に出ていれば weight は効かないので、太い face を持つ字体を layers[].font で指す）"),
    ProfileAspectMismatch = "PROFILE_ASPECT_MISMATCH"
        => "compose の canvas の縦横比が --profile の比から 0.5% 以上外れている。表示側でトリミングされる（data.expected と data.actual が [幅, 高さ]）",
        remedy: Some("canvas の width / height を消して profile の大きさにする（または同じ比の大きさにする）"),
    ProfileMaxBytesExceeded = "PROFILE_MAX_BYTES_EXCEEDED"
        => "compose が書いたバイト数（data.bytes）が --profile の上限（data.max_bytes）を超えた",
        remedy: Some("PNG / WebP（どちらも可逆）なら出力先の拡張子を .jpg か .avif にする。JPEG / AVIF なら --quality を下げ、それでも収まらなければ canvas を小さくする"),
    SourceBlurry = "SOURCE_BLURRY"
        => "素材の商品の領域がぼけている（ピンボケ・被写界深度）。data.blurred_share がぼけているセルの割合、data.regions が悪い順の区間と、その区間のエッジの立ち上がり幅（edge_spread は長辺 1000px 換算、edge_spread_px は素材の px）を言う",
        remedy: Some("数値の調整でも切り抜きでも直らない（kiri は鮮鋭化しない）。ピントを商品に合わせて撮り直すか、縮小・加工する前の元ファイルを使う。data.regions が商品の一部だけなら被写界深度なので、絞りを絞るか商品から離れて撮り直す。ぬいぐるみや布の毛羽のように柔らかいのが正しい素材でも出ることがあり、そのときは区間を目で見て採否を決める"),
    SourceLowEffectiveResolution = "SOURCE_LOW_EFFECTIVE_RESOLUTION"
        => "素材の中身の解像度が画素数より低く、補間の痕跡がある（拡大済みの素材）。data.effective_long_side が実効の長辺(px)、data.high_band_db が高域の強さ。SOURCE_BLURRY が出ているときは出さない",
        remedy: Some("拡大する前の元ファイル（撮影したままの画像）を使う。無ければ、出力の長辺を data.effective_long_side 以下に抑える（--canvas を小さくする）。それ以上に大きく書いても細部は増えない"),
    SourceJpegBlocking = "SOURCE_JPEG_BLOCKING"
        => "素材に JPEG の 8x8 のブロックが出ている（強い圧縮か再圧縮）。data.jpeg_blocking が格子の境と中の段差の比",
        remedy: Some("素材（info / cutout）なら、圧縮する前の元ファイル（撮影したままの画像か、品質を落とす前の書き出し）を使う。kiri で書き直してもブロックは消えない。完成品（lint）なら、それを書いたときの --quality を上げるか、出力先を .png / .webp にして書き直す"),
    OutputUpscaled = "OUTPUT_UPSCALED"
        => "キャンバス配置で、拡大済みの素材（SOURCE_LOW_EFFECTIVE_RESOLUTION と同じ条件）の中身を実効解像度より大きく引き伸ばした（画素の倍率は 1 以下で CANVAS_UPSCALED は出ていない）。data.output_scale が中身の倍率",
        remedy: Some("--canvas を小さくするか --fill-ratio を下げて、data.output_scale が 1 以下になる大きさにする。--profile の canvas は商品の画素の長辺で段を選ぶので、拡大済みの素材では --canvas を明示する。大きさを変えられなければ、実効解像度の高い素材を使う"),
    SetColorMismatch = "SET_COLOR_MISMATCH"
        => "batch の set.match_color で測った商品の色が、基準の項目から離れている（data.delta_e が基準との ΔE76、data.reference が基準の input）。measure の項目と、apply でも寄せなかった項目に出る",
        remedy: Some("set.match_color が measure なら apply にする。apply でも残るなら、同じ項目の MATCH_COLOR_SKIPPED の data.reason に従う。色違いの別商品ならセット（spec）を分ける"),
    MatchColorSkipped = "MATCH_COLOR_SKIPPED"
        => "set.match_color: apply を頼まれたが、この項目は基準へ寄せなかった。data.reason が gain_out_of_range / background_disagrees / background_unusable / poor_fit / would_clip / no_material のどれかを言う",
        remedy: Some("gain_out_of_range / background_disagrees / poor_fit は、色違いの別商品か、見えている面や照明が違う写真。別商品ならセット（spec）を分け、同じ商品なら set.color_reference で基準を選び直すか撮り直す（背景が白い紙なら --white-balance auto / --exposure auto が背景を物差しに 1 枚ずつ正す）。background_unusable は背景が白く飛んでいて撮影条件の違いを裏づけられない——飛ばさずに撮った素材を使う。would_clip は set.color_reference で基準を選び直す"),
    SetColorNotMeasured = "SET_COLOR_NOT_MEASURED"
        => "batch の set.match_color の基準の項目を測れなかったので、色を測っても揃えてもいない（data.reference が基準の input、data.reason が failed / no_material）",
        remedy: Some("results[] で基準の項目のエラーを直すか、set.color_reference で別の項目を基準にする"),
}

impl Serialize for WarningCode {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Warning {
    pub code: WarningCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// 判断に使った数値。エージェントが message をパースせずに済むようにする
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub data: Map<String, Value>,
}

impl Warning {
    pub fn new(code: WarningCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
            data: Map::new(),
        }
    }

    /// 回復のための手がかりを添える。`Error::with_hint` と同じ名前にしてあるのは、
    /// 両者が同じ役目を負っており、呼び出し側が使い分けを覚える必要が無いため。
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// 判断に使った数値を 1 つ添える。
    ///
    /// 丸めはここでは行わない。どの桁まで意味があるかは値の種類ごとに違い
    /// （比率は小数第 4 位、しきい値は第 1 位）、呼び出し側でしか決められない。
    pub fn with_data(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.data.insert(key.to_string(), value.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_message_hint_and_data_all_reach_the_json() {
        let w = Warning::new(WarningCode::LowUniformity, "背景の均一度が低い")
            .with_hint("--bbox を指定してください")
            .with_data("uniformity", 0.201);
        let v: Value = serde_json::to_value(&w).unwrap();

        assert_eq!(v["code"], "LOW_UNIFORMITY");
        assert_eq!(v["message"], "背景の均一度が低い");
        assert_eq!(v["hint"], "--bbox を指定してください");
        assert_eq!(v["data"]["uniformity"], 0.201);
    }

    /// 空の `hint` / `data` はキーごと消す。
    ///
    /// `null` や `{}` を出すと、エージェントは「中身のない手がかりがある」と
    /// 読んで分岐を書いてしまう。無い情報は無いと分かる形で出さない。
    #[test]
    fn empty_hint_and_data_disappear_from_the_json() {
        let w = Warning::new(WarningCode::SubjectTouchesEdge, "外周に接しています");
        let v: Value = serde_json::to_value(&w).unwrap();

        assert_eq!(v.as_object().unwrap().len(), 2, "{v}");
        assert!(v.get("hint").is_none(), "{v}");
        assert!(v.get("data").is_none(), "{v}");
    }

    /// `data` は複数の値を持てる。`EDGE_THRESHOLD_RAISED` は
    /// 「いくつからいくつへ」と「その根拠」を同時に語る必要がある。
    #[test]
    fn several_numbers_can_be_attached() {
        let w = Warning::new(WarningCode::EdgeThresholdRaised, "堤防を引き上げました")
            .with_data("from", 8.0)
            .with_data("to", 41.8)
            .with_data("texture_p50", 11.3)
            .with_data("texture_p90", 27.9);
        let v: Value = serde_json::to_value(&w).unwrap();

        assert_eq!(v["data"]["from"], 8.0);
        assert_eq!(v["data"]["to"], 41.8);
        assert_eq!(v["data"]["texture_p50"], 11.3);
        assert_eq!(v["data"]["texture_p90"], 27.9);
    }

    /// 配列も入れられる。bbox のような「4 つで 1 つの意味」を持つ値を
    /// 4 つのキーへばらすと、そのまま `--bbox` へ渡せなくなる。
    #[test]
    fn an_array_survives_the_round_trip() {
        let w = Warning::new(WarningCode::BboxRecommended, "bbox を指定してください")
            .with_data("normalized_bbox", vec![0.0, 0.35, 0.98, 0.67]);
        let v: Value = serde_json::to_value(&w).unwrap();

        assert_eq!(v["data"]["normalized_bbox"][1], 0.35);
        assert_eq!(v["data"]["normalized_bbox"].as_array().unwrap().len(), 4);
    }
}
