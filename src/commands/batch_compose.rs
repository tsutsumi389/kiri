//! `kiri batch` の `compose` — 切り抜いた項目ごとに、ひな形の 1 枚を組む（Phase 49）。
//!
//! バナーや見出し画像を商品の数だけ作るとき、今までは `kiri batch` の後に
//! `kiri compose` を商品の数だけ呼び、そのたびに layout をコピーして商品の
//! パスと文字を書き換える必要があった。spec の `compose` にひな形を 1 つ書けば、
//! **切り抜いた出力を名指しの画像の層へ差し込み、項目ごとの違い（文字など）を
//! 層の `id` で引いて上書きした spec** を、項目を切り抜き終えたその場で組む。
//!
//! # 組むのは `kiri compose` と同じ 1 本である
//!
//! 項目ごとに組み立てた spec を `compose::parse` に通し、`commands::compose::run_spec`
//! で組む。**層の検査も測りも `--fail-on` も、単体の `kiri compose` と食い違わない。**
//!
//! # spec の誤りは 1 枚も切り抜く前に断る
//!
//! ひな形の誤り（layout が読めない、`subject` の層が無い、出力の形式が分からない）
//! も、項目ごとの上書きの誤り（無い層の `id`、書けないキー）も、**全項目ぶんを
//! 組み立てて `compose::parse` に通すところまで先に済ませる。** 項目を処理しながら
//! 見つけると、同じ 1 つの誤りが項目数ぶんの失敗になって返り、しかも切り抜きの
//! 時間を払った後になる（`batch::validate_set` と同じ理由）。字体が見つかるかと
//! 素材が読めるかは、組むときにしか分からないので項目ごとの失敗になる。
//!
//! # パスの基準は書いた場所で決まる
//!
//! layout の中の素材と字体は、今までどおり **layout の場所**を基準に解く。
//! 項目の上書きに書いた `source` と `font.path`、差し込む切り抜きの出力は
//! **batch の spec の場所**（`--base-dir`）を基準に解いて、絶対パスで layout へ
//! 書き込む。同じ spec に書いた `input` と `source` が別の基準で解かれると、
//! 書いた人には区別が付かない。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Map, Value};

use crate::batch::{self, BatchSpec, ComposeTemplate, check, closest};
use crate::cli::{ComposeArgs, parse_hex_color};
use crate::commands::batch_state::{FileHashes, Fnv64};
use crate::commands::compose as compose_cmd;
use crate::compose::gate::FailOn;
use crate::compose::profile::{self as compose_profile, ComposeProfile};
use crate::compose::{self, ComposeSpec, Layer};
use crate::error::{Error, ErrorCode, Result};
use crate::image_io::{DEFAULT_EFFORT, DEFAULT_QUALITY, OutputFormat};
use crate::panic_guard;
use crate::report::{BatchComposeReport, ErrorBody};

/// 項目の上書き（`items[].compose.<name>`）に書けるキー。
pub const OVERRIDE_KEYS: &[&str] = &["layers", "output"];

/// 出力のテンプレートで置換する語。
const PLACEHOLDERS: &[&str] = &["{stem}", "{name}"];

/// 解き終えたひな形。
struct Template {
    name: String,
    layout: PathBuf,
    raw: Value,
    output: String,
    subject: Option<String>,
    profile: Option<&'static ComposeProfile>,
    fail_on: Option<FailOn>,
    quality: f32,
    effort: u8,
    background: [u8; 3],
    flatten: bool,
}

/// 1 項目で組む 1 枚。
struct Planned {
    template: usize,
    output: PathBuf,
    spec: ComposeSpec,
    /// 指紋の材料。差し替え後の spec の綴り（`Value` は鍵を並べ替えるので決まった綴りになる）
    material: String,
    /// 指紋に中身を入れるファイル（差し込んだ切り抜き以外の素材と、パスで指した字体）
    files: Vec<PathBuf>,
}

/// spec の `compose` を全項目ぶん解いたもの。
pub struct Plan {
    templates: Vec<Template>,
    items: Vec<Vec<Planned>>,
}

impl Plan {
    /// spec の `compose` を解く。**書かれていなければ `None`。**
    pub fn new(spec: &BatchSpec, base: &Path) -> Result<Option<Plan>> {
        if spec.compose.is_empty() {
            if let Some(i) = spec.items.iter().position(|item| item.compose.is_some()) {
                return Err(Error::new(
                    ErrorCode::SpecInvalid,
                    format!("items[{i}].compose は最上位の compose と一緒に指定してください"),
                )
                .with_hint(
                    "items[].compose は最上位の compose[] に書いたひな形を name で引いて、\
                     その項目だけの違いを書くところです",
                ));
            }
            return Ok(None);
        }

        let mut templates = Vec::with_capacity(spec.compose.len());
        for (t, template) in spec.compose.iter().enumerate() {
            if templates
                .iter()
                .any(|known: &Template| known.name == template.name)
            {
                return Err(Error::new(
                    ErrorCode::SpecInvalid,
                    format!("compose[{t}] の name '{}' が重複しています", template.name),
                )
                .with_hint(
                    "items[].compose が name で引くので、ひな形ごとに別の name を付けてください",
                ));
            }
            templates.push(Template::new(template, t, base)?);
        }
        let names: Vec<&str> = templates.iter().map(|t| t.name.as_str()).collect();

        let mut items = Vec::with_capacity(spec.items.len());
        for (i, item) in spec.items.iter().enumerate() {
            let overrides = item.compose.as_ref();
            if let Some(overrides) = overrides {
                check(overrides.keys(), &names, &format!("items[{i}].compose"))?;
            }
            let cutout = batch::resolve(base, &item.output);
            let mut planned = Vec::with_capacity(templates.len());
            for (t, template) in templates.iter().enumerate() {
                let location = format!("items[{i}].compose.{}", template.name);
                let over = match overrides.and_then(|o| o.get(&template.name)) {
                    None => None,
                    Some(Value::Bool(false)) => continue,
                    Some(Value::Object(object)) => {
                        check(object.keys(), OVERRIDE_KEYS, &location)?;
                        Some(object)
                    }
                    Some(_) => {
                        return Err(Error::new(
                            ErrorCode::SpecInvalid,
                            format!("{location} は false かオブジェクトである必要があります"),
                        )
                        .with_hint(
                            "この項目で組まないなら false、違いを書くなら \
                             {\"layers\": {\"<層の id>\": {...}}, \"output\": \"...\"} と書いてください",
                        ));
                    }
                };
                planned.push(template.plan(t, &cutout, over, base, &location)?);
            }
            items.push(planned);
        }

        let plan = Plan { templates, items };
        plan.refuse_conflicts(spec, base)?;
        Ok(Some(plan))
    }

    /// 書く先が重なる spec を断る。**重なれば後の 1 枚が前の 1 枚を黙って消す。**
    fn refuse_conflicts(&self, spec: &BatchSpec, base: &Path) -> Result<()> {
        let cutouts: HashSet<PathBuf> = spec
            .items
            .iter()
            .map(|item| batch::resolve(base, &item.output))
            .collect();
        let mut seen: HashSet<&Path> = HashSet::new();
        for (i, planned) in self.items.iter().enumerate() {
            for p in planned {
                let name = &self.templates[p.template].name;
                if cutouts.contains(&p.output) {
                    return Err(Error::new(
                        ErrorCode::SideOutputConflict,
                        format!(
                            "items[{i}] の compose '{name}' の出力 {} が、items のどれかの output と同じです",
                            p.output.display()
                        ),
                    )
                    .with_hint("組んだ 1 枚が切り抜きの出力を上書きします。compose の output を変えてください"));
                }
                if !seen.insert(&p.output) {
                    return Err(Error::new(
                        ErrorCode::SideOutputConflict,
                        format!(
                            "items[{i}] の compose '{name}' の出力 {} が、他の項目かひな形の出力と同じです",
                            p.output.display()
                        ),
                    )
                    .with_hint(
                        "compose の output に {stem} を入れると項目ごとに別の名前になります\
                         （ひな形が 2 つ以上なら {name} も）",
                    ));
                }
            }
        }
        Ok(())
    }

    /// 項目の指紋へ足す材料。**素材か字体を読めなければ `None`**（その項目は飛ばさない）。
    pub fn fingerprint(&self, index: usize, hashes: &FileHashes) -> Option<u64> {
        let mut hasher = Fnv64::default();
        hasher.field(b"compose");
        for p in &self.items[index] {
            let t = &self.templates[p.template];
            hasher
                .field(t.name.as_bytes())
                .field(p.output.display().to_string().as_bytes())
                .field(p.material.as_bytes())
                .field(
                    format!(
                        "{:?} {:?} {} {} {:?} {}",
                        t.profile.map(|p| p.name),
                        t.fail_on.as_ref().map(FailOn::spec),
                        t.quality,
                        t.effort,
                        t.background,
                        t.flatten
                    )
                    .as_bytes(),
                );
            for file in &p.files {
                hasher.field(&hashes.get(file)?.to_le_bytes());
            }
        }
        Some(hasher.finish())
    }

    /// 項目 `index` のひな形を全部組む。**1 枚の失敗で残りを止めない。**
    ///
    /// `--dry-run` では組まない——差し込む切り抜きがまだ書かれていない。
    /// 書く先と spec の検査（`Plan::new`）までで、`status` は `planned` になる。
    pub fn run(&self, index: usize, force: bool, dry_run: bool) -> Vec<BatchComposeReport> {
        self.items[index]
            .iter()
            .map(|p| {
                let t = &self.templates[p.template];
                let output = p.output.display().to_string();
                if dry_run {
                    return BatchComposeReport {
                        name: t.name.clone(),
                        output,
                        status: "planned",
                        result: None,
                        error: None,
                    };
                }
                let args = ComposeArgs {
                    spec: t.layout.clone(),
                    output: p.output.clone(),
                    quality: t.quality,
                    effort: t.effort,
                    background: t.background,
                    flatten: t.flatten,
                    force,
                    dry_run: false,
                    fail_on: t.fail_on.clone(),
                    profile: t.profile,
                    preview: false,
                    free_regions: false,
                    free_margin: None,
                    size_range: false,
                };
                let outcome = panic_guard::catch(|| {
                    compose_cmd::run_spec(&args, p.spec.clone(), Instant::now())
                });
                match outcome {
                    Ok(report) => BatchComposeReport {
                        name: t.name.clone(),
                        output,
                        status: match report.compliance.as_ref() {
                            Some(c) if !c.passed => crate::commands::batch::REJECTED,
                            _ => "ok",
                        },
                        result: Some(Box::new(report)),
                        error: None,
                    },
                    Err(e) => BatchComposeReport {
                        name: t.name.clone(),
                        output,
                        status: "error",
                        result: None,
                        error: Some(ErrorBody::from(&e)),
                    },
                }
            })
            .collect()
    }
}

impl Template {
    fn new(template: &ComposeTemplate, t: usize, base: &Path) -> Result<Template> {
        let location = format!("compose[{t}]");
        if template.name.is_empty() {
            return Err(Error::new(
                ErrorCode::SpecInvalid,
                format!("{location}.name が空です"),
            ));
        }
        let layout = batch::resolve(base, &template.layout);
        let text = std::fs::read_to_string(&layout).map_err(|e| {
            Error::new(
                ErrorCode::SpecUnreadable,
                format!(
                    "{location}.layout の {} を読めません: {e}",
                    layout.display()
                ),
            )
        })?;
        let raw: Value = serde_json::from_str(&text).map_err(|e| {
            Error::new(
                ErrorCode::SpecInvalidJson,
                format!(
                    "{location}.layout の {} は JSON として不正です: {e}",
                    layout.display()
                ),
            )
        })?;

        let profile = template
            .profile
            .as_deref()
            .map(|name| {
                compose_profile::named(name).ok_or_else(|| {
                    Error::new(
                        ErrorCode::UnknownProfile,
                        format!(
                            "{location}.profile の '{name}' は compose の profile にありません"
                        ),
                    )
                    .with_hint(format!(
                        "{} のいずれかを書いてください（cutout の profile とは別の表です）",
                        compose_profile::NAMES.join(" / ")
                    ))
                })
            })
            .transpose()?;
        let fail_on = template
            .fail_on
            .as_deref()
            .map(|text| {
                FailOn::parse(text).map_err(|reason| {
                    Error::new(
                        ErrorCode::InvalidFailOn,
                        format!("{location}.fail_on: {reason}"),
                    )
                    .with_hint("kiri compose --fail-on と同じ書式です（cutout の指標は書けません）")
                })
            })
            .transpose()?;
        let quality = template.quality.unwrap_or(DEFAULT_QUALITY);
        if !(0.0..=100.0).contains(&quality) {
            return Err(Error::new(
                ErrorCode::InvalidQuality,
                format!(
                    "{location}.quality は 0〜100 で指定してください（{quality} が指定されました）"
                ),
            ));
        }
        let effort = template.effort.unwrap_or(DEFAULT_EFFORT);
        if !(1..=10).contains(&effort) {
            return Err(Error::new(
                ErrorCode::InvalidEffort,
                format!(
                    "{location}.effort は 1〜10 で指定してください（{effort} が指定されました）"
                ),
            ));
        }
        let background = match template.background.as_deref() {
            None => [255, 255, 255],
            Some(text) => parse_hex_color(text).map_err(|reason| {
                Error::new(
                    ErrorCode::InvalidColor,
                    format!("{location}.background: {reason}"),
                )
            })?,
        };

        // **出力の置換子は 2 つだけ。** 知らない置換子を素通しすると `{sku}` という
        // 名前のファイルが全項目ぶん同じ名前で書かれ、重なりの検査で初めて気づく
        let probe = substitute(&template.output, "stem", &template.name);
        if probe.contains('{') || probe.contains('}') {
            return Err(Error::new(
                ErrorCode::SpecInvalid,
                format!(
                    "{location}.output '{}' に知らない置換子があります",
                    template.output
                ),
            )
            .with_hint(format!("置換子は {} の 2 つです", PLACEHOLDERS.join(" / "))));
        }

        if let Some(subject) = template.subject.as_deref() {
            match find_layer(&raw, subject) {
                Some(layer) if layer.get("type").and_then(Value::as_str) == Some("image") => {}
                Some(_) => {
                    return Err(Error::new(
                        ErrorCode::SpecInvalid,
                        format!("{location}.subject の層 '{subject}' は画像の層ではありません"),
                    )
                    .with_hint("切り抜きを差し込めるのは \"type\": \"image\" の層だけです"));
                }
                None => {
                    let ids = layer_ids(&raw);
                    let hint = match closest(subject, &ids) {
                        Some(s) => format!("'{s}' の綴り違いではありませんか"),
                        None => format!("layout の層の id: {}", ids.join(", ")),
                    };
                    return Err(Error::new(
                        ErrorCode::SpecInvalid,
                        format!(
                            "{location}.subject の '{subject}' は layout {} のどの層の id とも一致しません",
                            layout.display()
                        ),
                    )
                    .with_hint(hint));
                }
            }
        }

        Ok(Template {
            name: template.name.clone(),
            layout,
            raw,
            output: template.output.clone(),
            subject: template.subject.clone(),
            profile,
            fail_on,
            quality,
            effort,
            background,
            flatten: template.flatten.unwrap_or(false),
        })
    }

    /// 1 項目ぶんの spec を組み立てて検査する。
    fn plan(
        &self,
        t: usize,
        cutout: &Path,
        over: Option<&Map<String, Value>>,
        base: &Path,
        location: &str,
    ) -> Result<Planned> {
        let mut raw = self.raw.clone();
        if let Some(subject) = self.subject.as_deref() {
            if let Some(layer) = find_layer_mut(&mut raw, subject) {
                layer.insert("source".into(), absolute(cutout).into());
            }
        }

        if let Some(layers) = over.and_then(|o| o.get("layers")) {
            let layers = layers.as_object().ok_or_else(|| {
                Error::new(
                    ErrorCode::SpecInvalid,
                    format!("{location}.layers はオブジェクトである必要があります"),
                )
                .with_hint("{\"<層の id>\": {\"lines\": [\"...\"]}} の形で書いてください")
            })?;
            let ids = layer_ids(&self.raw);
            for (id, patch) in layers {
                let at = format!("{location}.layers.{id}");
                let patch = patch.as_object().ok_or_else(|| {
                    Error::new(
                        ErrorCode::SpecInvalid,
                        format!("{at} はオブジェクトである必要があります"),
                    )
                })?;
                let Some(layer) = find_layer_mut(&mut raw, id) else {
                    let hint = match closest(id, &ids) {
                        Some(s) => format!("'{s}' の綴り違いではありませんか"),
                        None => format!("layout の層の id: {}", ids.join(", ")),
                    };
                    return Err(Error::new(
                        ErrorCode::SpecInvalid,
                        format!(
                            "{location}.layers の '{id}' は layout {} のどの層の id とも一致しません",
                            self.layout.display()
                        ),
                    )
                    .with_hint(hint));
                };
                apply_patch(layer, patch, &at, base, self.subject.as_deref() == Some(id))?;
            }
        }

        let output = match over.and_then(|o| o.get("output")) {
            None => substitute(&self.output, &stem(cutout), &self.name),
            Some(Value::String(text)) => text.clone(),
            Some(_) => {
                return Err(Error::new(
                    ErrorCode::SpecInvalid,
                    format!("{location}.output は文字列である必要があります"),
                ));
            }
        };
        let output = batch::resolve(base, Path::new(&output));
        if OutputFormat::from_path(&output).is_none() {
            return Err(Error::new(
                ErrorCode::UnknownOutputFormat,
                format!(
                    "{location} の出力 {} の拡張子から形式を判別できません",
                    output.display()
                ),
            )
            .with_hint("avif / png / jpg / webp のいずれかの拡張子を付けてください"));
        }

        let material = raw.to_string();
        let spec = compose::parse(&material, &self.layout.display().to_string(), self.profile)
            .map_err(|mut e| {
                e.message = format!("{location}: {}", e.message);
                e
            })?;
        let files = referenced_files(&spec, &self.layout, self.subject.as_deref());
        Ok(Planned {
            template: t,
            output,
            spec,
            material,
            files,
        })
    }
}

/// 層 1 つへ上書きを当てる。**`null` はキーを消す**（JSON Merge Patch と同じ）。
fn apply_patch(
    layer: &mut Map<String, Value>,
    patch: &Map<String, Value>,
    at: &str,
    base: &Path,
    is_subject: bool,
) -> Result<()> {
    for (key, value) in patch {
        match key.as_str() {
            // **層の正体は変えさせない。** `id` を変えると結果の `layers[]` で層を
            // 引けなくなり、`type` を変えると別の層になる
            "id" | "type" => {
                return Err(Error::new(
                    ErrorCode::SpecInvalid,
                    format!("{at} で '{key}' は書き換えられません"),
                )
                .with_hint("層の id と type は layout のまま使います。別の層が要るなら layout に足してください"));
            }
            "source" if is_subject => {
                return Err(Error::new(
                    ErrorCode::SpecInvalid,
                    format!("{at}.source は subject の層には書けません"),
                )
                .with_hint(
                    "subject の層の source には、その項目の切り抜きの出力が入ります。\
                     別の画像を置くならひな形の subject を外してください",
                ));
            }
            _ => {}
        }
        if value.is_null() {
            layer.remove(key);
            continue;
        }
        let value = match (key.as_str(), value) {
            ("source", Value::String(path)) => {
                absolute(&batch::resolve(base, Path::new(path))).into()
            }
            ("font", Value::Object(font)) => {
                let mut font = font.clone();
                if let Some(Value::String(path)) = font.get("path") {
                    let path = absolute(&batch::resolve(base, Path::new(path)));
                    font.insert("path".into(), path.into());
                }
                Value::Object(font)
            }
            _ => value.clone(),
        };
        layer.insert(key.clone(), value);
    }
    Ok(())
}

/// 中身を指紋に入れるファイル。**差し込んだ切り抜きは入れない**——その中身は
/// 切り抜きの指紋（入力と設定）が決めている。
fn referenced_files(spec: &ComposeSpec, layout: &Path, subject: Option<&str>) -> Vec<PathBuf> {
    let dir = layout.parent().unwrap_or(Path::new("."));
    let mut files = Vec::new();
    if let Some(path) = spec.font.as_ref().and_then(|f| f.path.as_ref()) {
        files.push(dir.join(path));
    }
    for layer in &spec.layers {
        match layer {
            Layer::Image(image) if Some(image.id.as_str()) != subject => {
                files.push(dir.join(&image.source));
            }
            Layer::Text(text) => {
                if let Some(path) = text.font.as_ref().and_then(|f| f.path.as_ref()) {
                    files.push(dir.join(path));
                }
            }
            _ => {}
        }
    }
    files
}

fn layers(raw: &Value) -> impl Iterator<Item = &Map<String, Value>> {
    raw.get("layers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
}

fn layer_ids(raw: &Value) -> Vec<&str> {
    layers(raw)
        .filter_map(|l| l.get("id").and_then(Value::as_str))
        .collect()
}

fn find_layer<'a>(raw: &'a Value, id: &str) -> Option<&'a Map<String, Value>> {
    layers(raw).find(|l| l.get("id").and_then(Value::as_str) == Some(id))
}

fn find_layer_mut<'a>(raw: &'a mut Value, id: &str) -> Option<&'a mut Map<String, Value>> {
    raw.get_mut("layers")?
        .as_array_mut()?
        .iter_mut()
        .filter_map(Value::as_object_mut)
        .find(|l| l.get("id").and_then(Value::as_str) == Some(id))
}

fn substitute(template: &str, stem: &str, name: &str) -> String {
    template.replace("{stem}", stem).replace("{name}", name)
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// layout の場所に依らずに同じファイルを指すよう、絶対パスへ。
/// 作業ディレクトリが取れない（消された）ときは、そのまま返す。
fn absolute(path: &Path) -> String {
    std::path::absolute(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}
