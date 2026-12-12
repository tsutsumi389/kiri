//! 値の読み取り（clap の `value_parser`）と、それが返す型。
//!
//! 範囲の上限は定数で持ち、`kiri schema` と結果の JSON が同じ数を配る。

use serde::Serialize;

use crate::compliance::FailOn;
use crate::profile::{self, PROFILE_NAMES, Profile};

/// `cutout --rotate` が受け取る値。**角度そのものか、測って決める指示か。**
///
/// 数値と `auto` を 1 つの引数に畳むのは、両者が「切り抜いた後にどれだけ回すか」
/// という同じ問いへの答えだからである。別の引数（`--rotate-auto`）にすると、
/// 両方渡されたときの勝ち負けという**契約には要らない規則**が 1 つ増える。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RotateArg {
    /// 指定された角度(度)。時計回りが正
    Degrees(f64),
    /// `subject.level_rotation` を測って適用する
    Auto,
}

impl RotateArg {
    /// 結果 JSON へ出す前の丸め。**`auto` は丸めるものを持たない。**
    ///
    /// 指定値をそのまま返す規約（`settings.rotate`）なので、ここで角度を
    /// 解決してはいけない——効いた角度は `rotate` ブロックのほうが言う
    pub fn rounded(self) -> Self {
        match self {
            RotateArg::Degrees(d) => RotateArg::Degrees(crate::commands::output::round4(d)),
            RotateArg::Auto => RotateArg::Auto,
        }
    }
}

/// **`settings.rotate` は数値か `"auto"` の union である。**
///
/// `auto` を渡した実行で 0 を返すと、「回さないと指定した」と「測った結果
/// 回らなかった」が区別できなくなる。効いた角度は `rotate` ブロックが言うので、
/// ここは指定値をそのままの形で返し切る
impl Serialize for RotateArg {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            RotateArg::Degrees(d) => s.serialize_f64(*d),
            RotateArg::Auto => s.serialize_str(ROTATE_AUTO),
        }
    }
}

/// `auto` の綴り。**契約として 1 箇所から配る。**
pub const ROTATE_AUTO: &str = "auto";

/// `--rotate` の値を読む。`auto` か有限の数値。
///
/// **spec 経由も同じここを通る**（`commands::batch`）。別に書くと、`auto` の
/// 綴りや nan の扱いが片方でだけ通る／通らないが起きる。数値の側は `finite` を
/// そのまま使う——角度だけが負値に意味を持つ、という約束もそこにある
pub fn parse_rotate(s: &str) -> Result<RotateArg, String> {
    if s == ROTATE_AUTO {
        return Ok(RotateArg::Auto);
    }
    finite(s)
        .map(RotateArg::Degrees)
        .map_err(|_| format!("'{s}' は角度(度)の数値でも {ROTATE_AUTO} でもありません"))
}

/// `--rotate` の value_parser。**候補に `auto` を名乗らせるためだけに自前で書く。**
///
/// `profile_parser` が `PossibleValuesParser` を通しているのと同じ事情で、
/// `accepts` が空になると**綴りを外したときに exit 2 で落ちる項目の
/// 候補を、呼ぶ前に知る手段が無くなる**。とはいえ `--rotate` は自由な数値も
/// 取るので候補の表では作れない——そこで解釈は `parse_rotate` に任せ、
/// `possible_values` だけを自分で名乗る。clap は候補を**検証には使わない**
/// （ヘルプと綴り違いの助言にしか読まない）ので、数値が弾かれることはない
#[derive(Clone)]
pub(super) struct RotateParser;

impl clap::builder::TypedValueParser for RotateParser {
    type Value = RotateArg;

    fn parse_ref(
        &self,
        cmd: &clap::Command,
        arg: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<Self::Value, clap::Error> {
        // 失敗の綴り方は clap に任せる。自前で組むと、他の項目と文面が揃わない
        clap::builder::StringValueParser::new()
            .try_map(|s: String| parse_rotate(&s))
            .parse_ref(cmd, arg, value)
    }

    fn possible_values(
        &self,
    ) -> Option<Box<dyn Iterator<Item = clap::builder::PossibleValue> + '_>> {
        Some(Box::new(std::iter::once(
            clap::builder::PossibleValue::new(ROTATE_AUTO)
                .help("subject.level_rotation を適用する（high のときだけ）"),
        )))
    }
}

/// `--profile` の値を読む。**候補を clap に持たせる**ために
/// `PossibleValuesParser` を通す。
///
/// 自前の `value_parser` にすると `kiri schema` の `accepts` が空になり、
/// **綴りを外したときに exit 2 で落ちる項目の候補を、呼ぶ前に知る
/// 手段が無くなる**（`format_name_parser` とまったく同じ事情）。名前の表は
/// `PROFILE_NAMES` が配るので、候補とここの解決が離れることはない。
pub(super) fn profile_parser() -> impl clap::builder::TypedValueParser<Value = &'static Profile> {
    use clap::builder::TypedValueParser;
    clap::builder::PossibleValuesParser::new(PROFILE_NAMES)
        .map(|name| profile::named(&name).expect("候補は named が引ける綴りだけ"))
}

/// `--fail-on` を解く。
///
/// **入力を 1 バイトも読む前に通る。** clap の `value_parser` なので、綴り違いは
/// 切り抜きを回し切る前に断られる（`INVALID_MAX_BYTES` / `INVALID_DERIVATION` と
/// 同じく、CLI では exit 2 になり、`--json` なら `cli::arg_error` が同じ code を付ける）。
pub fn parse_fail_on(s: &str) -> Result<FailOn, String> {
    FailOn::parse(s)
}

/// 多角形の頂点列。
///
/// **clap の `Vec<Vec<f64>>` は「1 回の指定で複数の値を取る」の意味になる**ので、
/// 新しい型にして「1 回の指定 = 1 つの多角形」であることを型でも示す。
#[derive(Debug, Clone, PartialEq)]
pub struct Polygon(Vec<[f64; 2]>);

impl Polygon {
    /// `[x1, y1, x2, y2, ...]` の並びから作る。
    ///
    /// CLI（文字列）と batch（JSON の配列）が同じ関門を通るように、検証を
    /// ここ 1 箇所に置く。片方だけ緩いと、spec 経由でだけ 2 点の「多角形」が
    /// 通って、指示が黙って無視される。
    pub fn from_values(values: &[f64]) -> Result<Self, String> {
        if values.len() % 2 != 0 {
            return Err(format!(
                "多角形の座標は x,y の対で並べます（{} 個の数値が指定されました）",
                values.len()
            ));
        }
        if values.len() < 6 {
            return Err(format!(
                "多角形には 3 点以上が必要です（{} 点が指定されました）",
                values.len() / 2
            ));
        }
        // **負の座標も画像より大きい座標も通す。** 走査線充填が画像の中へ
        // 切り詰めるので、範囲外の頂点は「その部分が写っていない」だけで
        // 済む。ここで弾くと、bbox の外側を帯で囲む指示が画像の端で書けなく
        // なる（帯の外周は必ず画像の縁に接するか、その外へ出る）。
        // `--normalized` のときだけ `resolve_polygon` が桁違いの値を断る
        if values.iter().any(|v| !v.is_finite()) {
            return Err("多角形の座標に有限でない値が含まれています".to_string());
        }
        Ok(Polygon(values.chunks(2).map(|p| [p[0], p[1]]).collect()))
    }

    pub fn points(&self) -> &[[f64; 2]] {
        &self.0
    }
}

/// `x1,y1,x2,y2,...` を受け付ける。
pub fn parse_polygon(s: &str) -> Result<Polygon, String> {
    let values = s
        .split(',')
        .map(|p| parse_number(p.trim()))
        .collect::<Result<Vec<f64>, String>>()?;
    Polygon::from_values(&values)
}

/// カンマ区切りの 1 項目を数値として読む。
fn parse_number(p: &str) -> Result<f64, String> {
    p.parse::<f64>()
        .map_err(|_| format!("'{p}' を数値として解釈できません"))
}

/// 0 以上の有限な実数だけを受け付ける。
///
/// 許容量やしきい値に負値や nan が入ると、比較が常に偽になってその機能が
/// 黙って無効化される。「指定したのに効かない」は、結果の JSON を見て
/// 判断するエージェントにとって最も追いにくい失敗なので、受け取る前に断る。
pub fn non_negative(s: &str) -> Result<f64, String> {
    let v: f64 = s
        .parse()
        .map_err(|_| format!("'{s}' は数値として読めません"))?;
    if !v.is_finite() || v < 0.0 {
        return Err(format!("'{s}' は 0 以上の有限な数値である必要があります"));
    }
    Ok(v)
}

/// `--smooth-contour` の上限(px, 長辺 1000px 換算)。
///
/// **上限が無いと、要求値と効く値が食い違う。** 実効の半径は `RADIUS_CEILING`
/// で頭打ちになるので、`--smooth-contour 100` と指定しても効くのは 48px までで、
/// 結果の `settings.smooth_contour` には 100 が出る。「指定したのに効かない」が
/// 数値の上では見分けられない。
///
/// 16 は、長辺 1000px の素材で「商品の角（曲率半径 20px 級）が丸まり始める」
/// 手前の値で、`RADIUS_CEILING`（48）に当たるのは長辺 3000px を超えてからに
/// なる。実効半径は `settings.smooth_radius_px` に出す。
pub const MAX_SMOOTH_CONTOUR: f64 = 16.0;

/// 0 以上 `MAX_SMOOTH_CONTOUR` 以下の実数だけを受け付ける。
pub fn smooth_contour_px(s: &str) -> Result<f64, String> {
    at_most(s, MAX_SMOOTH_CONTOUR)
}

/// `--shadow-blur` の上限(px, 長辺 1000px 換算)。
///
/// **σ が画像の長辺に達した時点で、影はどこもアルファ 0 まで薄まる。** 箱型の
/// 台がそれだけ広がると、商品の面積ぶんのインクが画像全体へ均され、8bit へ
/// 丸めた結果は一様な 0 になる。1000 は px@1000 換算でちょうど「最終画像の
/// 長辺いっぱい」にあたる値で、これより大きい指定に意味のある結果は無い。
///
/// **上限が無いと算術が壊れる**のがもう半分の理由である。`--shadow-blur 8e9`
/// は箱型の幅を 32 億まで押し上げ、3 回ぶんの半径を足す計算が `u32` を溢れて
/// debug では panic し、release では幅が化けて「ぼかしていないのに
/// `blur: 2e29` と報告する」嘘の結果になる。`transform/shadow.rs` 側の
/// `MAX_BOX_WIDTH` は同じ事故への二重の備えで、こちらが第一の門である。
pub const SHADOW_BLUR_MAX: f64 = 1000.0;

/// 0 以上 `SHADOW_BLUR_MAX` 以下の実数だけを受け付ける。
pub fn shadow_blur_px(s: &str) -> Result<f64, String> {
    at_most(s, SHADOW_BLUR_MAX)
}

/// `--reflect-height` の上限(px, 長辺 1000px 換算)。
///
/// **反射が最終画像の長辺に達した時点で、それ以上に意味のある結果は無い。**
/// 写せる行は基準線（商品のアルファの下端）より上にある分しかなく、基準線は
/// 画像の中にあるので、長辺ぶんを指定すれば必ず「素材のある行すべて」を
/// 覆い切る。1000 は px@1000 換算でちょうど最終画像の長辺いっぱいにあたる。
///
/// `SHADOW_BLUR_MAX` と同じ根拠がもう半分ある——**上限が無いと算術に無理が
/// 掛かる。** `transform/reflect.rs` は走る行数を `baseline + 1` で抑えて
/// あるので桁溢れも長時間の走りも起きないが、それは二重の備えのほうで、
/// こちらが第一の門である（`MAX_BOX_WIDTH` と `SHADOW_BLUR_MAX` の関係と同じ）。
pub const REFLECT_HEIGHT_MAX: f64 = 1000.0;

/// `--reflect-gap` の上限(px, 長辺 1000px 換算)。
///
/// 隙間が最終画像の長辺に達すれば反射は必ず画像の外へ落ちる（`clipped` が
/// 真になって `bounds` は `null`）。それ以上の指定に意味のある結果は無い。
/// 上限を `REFLECT_HEIGHT_MAX` と同じ値にしてあるのは、2 つを足しても
/// 「長辺の 2 倍」までしか届かないことが読んで分かるほうがよいからである。
pub const REFLECT_GAP_MAX: f64 = 1000.0;

/// 0 以上 `REFLECT_HEIGHT_MAX` 以下の実数だけを受け付ける。
pub fn reflect_height_px(s: &str) -> Result<f64, String> {
    at_most(s, REFLECT_HEIGHT_MAX)
}

/// 0 以上 `REFLECT_GAP_MAX` 以下の実数だけを受け付ける。
pub fn reflect_gap_px(s: &str) -> Result<f64, String> {
    at_most(s, REFLECT_GAP_MAX)
}

/// 0 以上 `max` 以下の有限な実数だけを受け付ける。
fn at_most(s: &str, max: f64) -> Result<f64, String> {
    let v = non_negative(s)?;
    if v > max {
        return Err(format!("'{s}' は 0 から {max} の範囲で指定してください"));
    }
    Ok(v)
}

/// 0.0 以上 1.0 以下の有限な実数だけを受け付ける。
///
/// 不透明度に 1.5 を渡せば飽和して 1.0 と同じ結果になり、-0.2 は影が消える。
/// どちらも「指定したのに効かない」という最も追いにくい失敗になるので、
/// 受け取る前に断る。
pub fn unit_interval(s: &str) -> Result<f64, String> {
    let v = non_negative(s)?;
    if v > 1.0 {
        return Err(format!("'{s}' は 0.0 から 1.0 の範囲で指定してください"));
    }
    Ok(v)
}

/// `compose --free-margin` の値。0 以上の有限な実数で、**キャンバスの辺の上限
/// （`compose::MAX_CANVAS_SIDE`）以下**に限る。
///
/// 上限を置くのは、結果の `margin` を渡した値と食い違わせないためである。どの
/// キャンバスもこの辺を超えないので、上限より広い距離はどれも上限と同じ答えに
/// なり、受け取れば「効いた値」を返すには切り詰めるしかない。上限の内側は
/// キャンバスより広くても切り詰めずに空ける（`compose::free::margin_from`）。
pub fn parse_free_margin(s: &str) -> Result<f64, String> {
    let v = non_negative(s)?;
    let limit = f64::from(crate::compose::MAX_CANVAS_SIDE);
    if v > limit {
        return Err(format!(
            "'{s}' はキャンバスの辺の上限 {limit}px を超えています"
        ));
    }
    Ok(v)
}

/// 有限な実数だけを受け付ける。符号は問わない。
///
/// `non_negative` と分けているのは、角度だけが負値に意味を持つためである
/// （反時計回り）。nan / inf を弾く理由は同じで、以降の三角関数と寸法計算が
/// 黙って壊れるより、受け取る前に断るほうがよい。
pub fn finite(s: &str) -> Result<f64, String> {
    let v: f64 = s
        .parse()
        .map_err(|_| format!("'{s}' は数値として読めません"))?;
    if !v.is_finite() {
        return Err(format!("'{s}' は有限な数値である必要があります"));
    }
    Ok(v)
}

/// `1000x1000` または `1000`（正方形）を受け付ける。
pub fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let parse = |v: &str| -> Result<u32, String> {
        v.trim()
            .parse::<u32>()
            .map_err(|_| format!("'{v}' を寸法として解釈できません"))
            .and_then(|n| {
                if n == 0 {
                    Err("寸法に 0 は指定できません".into())
                } else {
                    Ok(n)
                }
            })
    };
    match s.split_once(['x', 'X']) {
        Some((w, h)) => Ok((parse(w)?, parse(h)?)),
        None => {
            let n = parse(s)?;
            Ok((n, n))
        }
    }
}

/// `x1,y1,x2,y2` を受け付ける。
pub fn parse_bbox(s: &str) -> Result<[f64; 4], String> {
    let v = parse_numbers(s, 4)?;
    let bbox = [v[0], v[1], v[2], v[3]];
    if bbox[0] >= bbox[2] || bbox[1] >= bbox[3] {
        return Err(format!("'{s}' は x1<x2, y1<y2 を満たしていません"));
    }
    Ok(bbox)
}

/// `x1,y1,x2,y2` を画素の整数で受け付ける（両端を含む）。
///
/// **`outputs[].source_rect` と同じ綴りにする。** 結果の矩形をそのまま次の
/// 呼び出しへ渡せることが要点で、`x,y,w,h` にすると書き写す側が毎回変換する
pub fn parse_rect(s: &str) -> Result<[u32; 4], String> {
    let parts = split_fields(s, 4)?;
    let mut v = [0u32; 4];
    for (slot, p) in v.iter_mut().zip(&parts) {
        *slot = p
            .parse::<u32>()
            .map_err(|_| format!("'{p}' は 0 以上の整数の画素座標ではありません"))?;
    }
    if v[0] > v[2] || v[1] > v[3] {
        return Err(format!("'{s}' は x1<=x2, y1<=y2 を満たしていません"));
    }
    Ok(v)
}

/// `x,y` を受け付ける。
pub fn parse_point(s: &str) -> Result<[f64; 2], String> {
    let v = parse_numbers(s, 2)?;
    Ok([v[0], v[1]])
}

/// `dx,dy` を受け付ける。**負値を許す**点だけが `parse_point` と違う。
///
/// 座標は画像の中を指すので負値は取り違えでしかないが、ずらし量は影を上や
/// 左へ出す正当な指定になる。同じ関数で両方を受けると、どちらかの関門が緩む。
pub fn parse_offset(s: &str) -> Result<[f64; 2], String> {
    let parts = split_fields(s, 2)?;
    Ok([finite(parts[0])?, finite(parts[1])?])
}

/// カンマで区切り、ちょうど `expected` 個であることを確かめる。
fn split_fields(s: &str, expected: usize) -> Result<Vec<&str>, String> {
    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
    if parts.len() != expected {
        return Err(format!(
            "'{s}' はカンマ区切りの数値 {expected} 個である必要があります"
        ));
    }
    Ok(parts)
}

fn parse_numbers(s: &str, expected: usize) -> Result<Vec<f64>, String> {
    let v = split_fields(s, expected)?
        .into_iter()
        .map(parse_number)
        .collect::<Result<Vec<f64>, String>>()?;
    if v.iter().any(|x| !x.is_finite() || *x < 0.0) {
        return Err(format!("'{s}' に負数または不正な値が含まれています"));
    }
    Ok(v)
}

/// `#RRGGBB` / `RRGGBB` / `#RGB` を受け付ける。
pub fn parse_hex_color(s: &str) -> Result<[u8; 3], String> {
    let hex = s.strip_prefix('#').unwrap_or(s);
    // **16 進かどうかを長さより先に見る。** `len()` も `hex[i * 2..]` も
    // バイトで数えるので、`#日本`（6 バイト）は 6 桁として通り、文字の途中で
    // 切って panic する。3 桁側も同じで、`#あ`（3 バイト）は `chars()` が
    // 1 つしか返さないのに `d[1]` を読む。**どちらも利用者が書いた文字列から
    // 届く**ので、code も exit code も名乗らずに落ちることになる
    if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!(
            "'{s}' は色として解釈できません（#RRGGBB 形式で指定してください）"
        ));
    }
    // 1 チャンネルあたりの桁数。`#RGB` の 1 桁は 17 倍して 8bit へ広げる
    let width = match hex.len() {
        3 => 1,
        6 => 2,
        _ => {
            return Err(format!(
                "'{s}' は色として解釈できません（#RRGGBB 形式で指定してください）"
            ));
        }
    };
    let mut out = [0u8; 3];
    for (i, slot) in out.iter_mut().enumerate() {
        let v = u8::from_str_radix(&hex[i * width..(i + 1) * width], 16)
            .map_err(|_| format!("'{s}' は色として解釈できません"))?;
        *slot = if width == 1 { v * 17 } else { v };
    }
    Ok(out)
}

/// `--max-bytes` の値を読む。10 進の整数に単位を付けられる（大文字も可）。
///
/// | 単位 | 倍率 |
/// |---|---|
/// | なし | 1 |
/// | `k` / `kb` | 1,000 |
/// | `m` / `mb` | 1,000,000 |
/// | `kib` | 1,024 |
/// | `mib` | 1,048,576 |
///
/// **`k` と `kb` は 1000 進である。** これは「外部の上限に収める」ための機能で、
/// 規約の側（ストアの出品規定、CDN の制限、メールの添付上限）は十進で書かれて
/// いることが多い。「500KB まで」に対して `500kb` が 512,000 バイトを許すと、
/// **解釈の誤りが上限を破る向きにずれる。** 1000 進なら常に安全側に倒れ、
/// 2 の冪が要る場合は `kib` / `mib` で明示的に言える。
///
/// 小数を断るのは、`1.5m` を丸めた値が指定と食い違うためである——`1500k` と
/// 書けば同じことが誤解なく言える。**0 も断る。** 0 バイトに収まる画像は無いので、
/// 指定できてしまうと必ず `MAX_BYTES_UNREACHABLE` が出る実行になる。
///
/// spec 経由でも同じ関門を通す（`commands::batch`）。片方だけ緩いと、その項目
/// だけ上限が黙って効かないまま数百点が処理される。
pub fn parse_max_bytes(s: &str) -> Result<u64, String> {
    let lower = s.to_ascii_lowercase();
    let split = lower
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(lower.len());
    let (digits, unit) = lower.split_at(split);

    if unit.starts_with('.') {
        return Err(format!(
            "'{s}' は小数です。整数で指定してください（1.5m なら 1500k）"
        ));
    }
    let multiplier: u64 = match unit {
        "" => 1,
        "k" | "kb" => 1_000,
        "m" | "mb" => 1_000_000,
        "kib" => 1024,
        "mib" => 1024 * 1024,
        _ => {
            return Err(format!(
                "'{s}' はバイト数として解釈できません（整数に k / kb / m / mb / kib / mib を\
                 付けて指定してください）"
            ));
        }
    };
    if digits.is_empty() {
        return Err(format!(
            "'{s}' に数値がありません（例: 500k / 2mb / 512000）"
        ));
    }
    let bytes = digits
        .parse::<u64>()
        .ok()
        .and_then(|v| v.checked_mul(multiplier))
        .ok_or_else(|| format!("'{s}' は大きすぎます（バイト数は 2^64 未満で指定してください）"))?;
    if bytes == 0 {
        return Err("0 バイトに収まる画像はありません（1 以上を指定してください）".to_string());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_six_digit_hex() {
        assert_eq!(parse_hex_color("#FFFFFF"), Ok([255, 255, 255]));
        assert_eq!(parse_hex_color("000000"), Ok([0, 0, 0]));
        assert_eq!(parse_hex_color("#f8f8f7"), Ok([248, 248, 247]));
    }

    #[test]
    fn parses_three_digit_shorthand() {
        assert_eq!(parse_hex_color("#fff"), Ok([255, 255, 255]));
        assert_eq!(parse_hex_color("#08f"), Ok([0, 136, 255]));
    }

    #[test]
    fn rejects_malformed_input() {
        assert!(parse_hex_color("#GGGGGG").is_err());
        assert!(parse_hex_color("#12345").is_err());
        assert!(parse_hex_color("white").is_err());
        assert!(parse_hex_color("").is_err());
    }

    #[test]
    fn parses_a_byte_budget_with_and_without_a_unit() {
        assert_eq!(parse_max_bytes("512000"), Ok(512_000));
        assert_eq!(parse_max_bytes("500k"), Ok(500_000));
        assert_eq!(parse_max_bytes("500kb"), Ok(500_000));
        assert_eq!(parse_max_bytes("2m"), Ok(2_000_000));
        assert_eq!(parse_max_bytes("2MB"), Ok(2_000_000), "大文字も読む");
        assert_eq!(parse_max_bytes("500kib"), Ok(512_000));
        assert_eq!(parse_max_bytes("2MiB"), Ok(2 * 1024 * 1024));
        assert_eq!(parse_max_bytes("1"), Ok(1), "1 バイトは値として正しい");
    }

    /// **k と kb は 1000 進、kib と mib だけが 1024 進。**
    ///
    /// 「500KB まで」という十進で書かれた規約に対して `500kb` が 512,000 バイトを
    /// 許すと、解釈の誤りが**上限を破る向き**へずれる。この機能は外部の上限に
    /// 収めるためのものなので、誤るなら常に安全側でなければならない
    #[test]
    fn the_decimal_units_never_exceed_the_binary_ones() {
        for (decimal, binary) in [("500k", "500kib"), ("2m", "2mib")] {
            let (d, b) = (parse_max_bytes(decimal), parse_max_bytes(binary));
            assert!(d.unwrap() < b.unwrap(), "{decimal} < {binary} であるべき");
        }
        assert_eq!(parse_max_bytes("1k"), Ok(1_000));
        assert_eq!(parse_max_bytes("1kib"), Ok(1_024));
    }

    /// **0 と小数と符号は断る。** どれも「書けてしまうが意図どおりに効かない」
    /// 種類の指定で、黙って丸めると成果物を見るまで気づけない
    #[test]
    fn rejects_a_malformed_byte_budget() {
        assert!(parse_max_bytes("0").is_err(), "0 バイトに収まる画像は無い");
        assert!(parse_max_bytes("0k").is_err());
        assert!(parse_max_bytes("1.5m").is_err(), "小数は 1500k と書く");
        assert!(parse_max_bytes("0.5").is_err());
        assert!(parse_max_bytes("-500k").is_err());
        assert!(parse_max_bytes("+500k").is_err());
        assert!(parse_max_bytes("500 k").is_err(), "空白は挟めない");
        assert!(parse_max_bytes("500g").is_err(), "単位は k / m 系だけ");
        assert!(parse_max_bytes("500b").is_err(), "単位なしが素のバイト数");
        assert!(parse_max_bytes("k").is_err(), "単位だけでは数にならない");
        assert!(parse_max_bytes("").is_err());
        assert!(parse_max_bytes("big").is_err());
    }

    /// 桁あふれで小さな値へ化けさせない。`u64::MAX` に単位を付けた値は
    /// 掛け算で一周し、**指定より小さい上限**として効いてしまう
    #[test]
    fn rejects_a_byte_budget_that_overflows() {
        assert!(parse_max_bytes("18446744073709551616").is_err(), "u64 超え");
        assert!(parse_max_bytes("18446744073709551615k").is_err());
        assert_eq!(
            parse_max_bytes(&format!("{}", u64::MAX)),
            Ok(u64::MAX),
            "単位なしなら u64 の上限まで読める"
        );
    }

    #[test]
    fn parses_a_canvas_size() {
        assert_eq!(parse_size("1000x1000"), Ok((1000, 1000)));
        assert_eq!(parse_size("800X1200"), Ok((800, 1200)));
        assert_eq!(
            parse_size("1000"),
            Ok((1000, 1000)),
            "単一の数値は正方形として扱う"
        );
    }

    #[test]
    fn rejects_a_malformed_canvas_size() {
        assert!(parse_size("0x100").is_err());
        assert!(parse_size("100x0").is_err());
        assert!(parse_size("axb").is_err());
        assert!(parse_size("").is_err());
        assert!(parse_size("-100").is_err());
    }

    #[test]
    fn parses_a_bbox() {
        assert_eq!(parse_bbox("10,20,300,400"), Ok([10.0, 20.0, 300.0, 400.0]));
        assert_eq!(parse_bbox("0.1, 0.2, 0.8, 0.9"), Ok([0.1, 0.2, 0.8, 0.9]));
    }

    #[test]
    fn rejects_an_inverted_or_malformed_bbox() {
        assert!(
            parse_bbox("300,20,10,400").is_err(),
            "x1>x2 を許してはいけない"
        );
        assert!(
            parse_bbox("10,400,300,20").is_err(),
            "y1>y2 を許してはいけない"
        );
        assert!(parse_bbox("10,10,10,20").is_err(), "幅0を許してはいけない");
        assert!(parse_bbox("10,20,30").is_err());
        assert!(parse_bbox("a,b,c,d").is_err());
        assert!(parse_bbox("-1,0,10,10").is_err(), "負数を許してはいけない");
    }

    #[test]
    fn parses_a_point() {
        assert_eq!(parse_point("120,80"), Ok([120.0, 80.0]));
        assert_eq!(parse_point("0.5,0.5"), Ok([0.5, 0.5]));
        assert!(parse_point("1,2,3").is_err());
    }

    #[test]
    fn parses_a_polygon() {
        let p = parse_polygon("10,20,300,20,300,400").unwrap();
        assert_eq!(
            p.points(),
            [[10.0, 20.0], [300.0, 20.0], [300.0, 400.0]],
            "x,y の対に畳めていない"
        );
        assert_eq!(
            parse_polygon("0.1, 0.2, 0.8, 0.2, 0.8, 0.9")
                .unwrap()
                .points()
                .len(),
            3,
            "空白を挟んでも読めるべき"
        );
        assert_eq!(parse_polygon("0,0,1,0,1,1,0,1").unwrap().points().len(), 4);
    }

    #[test]
    fn rejects_a_malformed_polygon() {
        assert!(
            parse_polygon("10,20,300,20,300").is_err(),
            "奇数個を許してはいけない"
        );
        assert!(
            parse_polygon("10,20,300,400").is_err(),
            "2 点は面にならない"
        );
        assert!(parse_polygon("a,b,c,d,e,f").is_err());
        assert!(parse_polygon("").is_err());
        assert!(
            parse_polygon("nan,0,10,0,10,10").is_err(),
            "nan を許してはいけない"
        );
    }

    /// **範囲外の座標は通す。** 「bbox の外側を帯で囲む」という最も素直な
    /// 指示は、帯の外周が必ず画像の縁に接するか、その外へ出る。1px の
    /// はみ出しで面ごと消えるより、充填の側で切り詰めるほうが失うものが少ない。
    #[test]
    fn coordinates_outside_the_image_are_accepted() {
        assert!(parse_polygon("-1,0,10,0,10,10").is_ok(), "負数は通す");
        assert!(parse_polygon("-0.05,-0.05,1.05,-0.05,1.05,1.05").is_ok());
        assert!(Polygon::from_values(&[-5.0, -5.0, 9999.0, -5.0, 9999.0, 9999.0]).is_ok());
    }

    /// CLI と batch が同じ関門を通ること。
    ///
    /// **片方だけ緩いと、spec 経由でだけ 2 点の「多角形」が通る。** その項目の
    /// 指示だけが黙って無視され、気づけるのは仕上がりを目で見たときになる。
    #[test]
    fn the_same_gate_applies_to_values_from_a_spec_file() {
        assert!(Polygon::from_values(&[0.0, 0.0, 1.0, 0.0, 1.0, 1.0]).is_ok());
        assert!(Polygon::from_values(&[0.0, 0.0, 1.0, 0.0]).is_err());
        assert!(Polygon::from_values(&[0.0, 0.0, 1.0, 0.0, 1.0]).is_err());
        assert_eq!(
            Polygon::from_values(&[0.0, 0.0, 1.0, 0.0, 1.0, 1.0]),
            parse_polygon("0,0,1,0,1,1"),
            "同じ値から違う多角形が出てはいけない"
        );
    }

    #[test]
    fn finite_accepts_both_signs_but_not_nan_or_infinity() {
        assert_eq!(finite("90"), Ok(90.0));
        assert_eq!(finite("-3.5"), Ok(-3.5), "角度は負値に意味がある");
        assert_eq!(finite("0"), Ok(0.0));
        assert!(finite("nan").is_err());
        assert!(finite("inf").is_err());
        assert!(finite("-inf").is_err());
        assert!(finite("sideways").is_err());
    }
}
