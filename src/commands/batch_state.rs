//! `kiri batch --state` — 項目ごとの記録と、前回から変わっていない項目の見分け。
//!
//! # 何を「変わっていない」とみなすか
//!
//! 項目ごとに**指紋**（64bit）を取る。材料は次のとおりで、どれか 1 つでも動けば
//! 指紋が変わり、その項目はやり直しになる。
//!
//! - kiri の版（版を上げたら全部やり直す。切り抜きの中身が変わりうるため）
//! - 出力先のパス
//! - `defaults` を重ねた後の項目の設定（`profile` の名前を含む）
//! - 入力画像と、指示として読む画像・モデル（`trimap` / `alpha_trimap` /
//!   `fg_mask` / `bg_mask` / `model_path`）の**中身**。更新時刻は見ない
//!   ——複製や展開で時刻だけが動いた素材を「変わった」と数えないため
//! - `set` が効く実行では、セットの目標（`align` と占有率 T）と色の基準
//!
//! 指紋が一致し、前回書いたファイルが同じ大きさで全部残っている項目だけを飛ばす。
//!
//! # 記録の形
//!
//! JSON Lines。1 行目が見出し（`{"kiri_batch_state":1}`）、以降が 1 項目 1 行で、
//! **項目を書き終えるたびに 1 行足す。** 実行が途中で止まっても、それまでに
//! 書き終えた項目の記録は残る。止まった瞬間に書きかけだった最後の 1 行は
//! 読むときに黙って捨てる（その項目はやり直しになるだけである）。
//!
//! 同じ出力先の行が複数あれば後の行が勝つ。開くときに 1 出力 1 行へ詰め直すので、
//! 何度流しても記録は項目数ぶんの行に収まる。

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::error::{Error, ErrorCode, Result};
use crate::report::{BatchItemReport, OrderedJson};
use crate::warning::{Warning, WarningCode};

/// 記録の書式の版。読めない版の記録は `STATE_INVALID` で断る。
pub const FORMAT: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Header {
    kiri_batch_state: u32,
}

/// 1 項目の記録。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    /// 項目の出力先（`results[].output` と同じ綴り）。記録の鍵
    pub output: String,
    pub fingerprint: String,
    /// `"ok"` / `"rejected"`。失敗した項目は記録しない（次の実行でやり直す）
    pub status: String,
    /// 書いたファイルと大きさ。飛ばす前に全部が残っていることを確かめる
    pub files: Vec<FileRecord>,
    /// その項目の `result` をそのまま（欄の並びを保って）持つ。飛ばした項目の
    /// `results[].result` になる
    pub result: OrderedJson,
    /// spec の `compose` で組んだ結果（`results[].compose`）。組まない spec では無い。
    /// **無い記録も読める**——Phase 49 より前の記録は書式の版を上げずにそのまま使う
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose: Option<OrderedJson>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRecord {
    pub path: String,
    pub bytes: u64,
}

/// FNV-1a（64bit）。
///
/// **暗号の強さは要らない。** 相手は手元の素材で、狙って衝突させる者がいない。
/// 要るのは「版と環境によらず同じ値になる」ことで、`std` の `DefaultHasher` は
/// 算法を約束していないので使わない。依存も足さない。
#[derive(Clone, Copy)]
pub struct Fnv64(u64);

impl Default for Fnv64 {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv64 {
    pub fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    /// 長さを前置して書く。`"ab" + "c"` と `"a" + "bc"` を別の指紋にするため
    pub fn field(&mut self, bytes: &[u8]) -> &mut Self {
        self.write(&(bytes.len() as u64).to_le_bytes());
        self.write(bytes);
        self
    }

    pub fn finish(&self) -> u64 {
        self.0
    }
}

/// ファイルの中身の指紋を、パスごとに 1 度だけ取る。
///
/// 同じ `trimap` やモデルを全項目で共有する spec がある（モデルは 170MB ある）。
/// 読めないファイルは `None` を覚える——その項目は飛ばさず、本当の失敗は
/// 切り抜きの側が項目ごとに報告する。
#[derive(Default)]
pub struct FileHashes {
    cache: Mutex<HashMap<PathBuf, Option<u64>>>,
}

impl FileHashes {
    pub fn get(&self, path: &Path) -> Option<u64> {
        if let Some(hit) = lock(&self.cache).get(path) {
            return *hit;
        }
        // 読むのは鍵の外で。並列の項目が別のファイルを同時に読めるように
        let hash = hash_file(path).ok();
        lock(&self.cache).insert(path.to_path_buf(), hash);
        hash
    }
}

fn hash_file(path: &Path) -> std::io::Result<u64> {
    let mut file = File::open(path)?;
    let mut hasher = Fnv64::default();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.write(&buf[..n]);
        total += n as u64;
    }
    hasher.write(&total.to_le_bytes());
    Ok(hasher.finish())
}

/// 指紋を記録の綴りにする。
pub fn spell(fingerprint: u64) -> String {
    format!("{fingerprint:016x}")
}

/// 開いた記録。
pub struct State {
    path: PathBuf,
    previous: HashMap<String, Record>,
    /// 書き足し先。`--dry-run` では開かない
    file: Mutex<Option<File>>,
    /// 書き足しに失敗したときの理由。1 度失敗したら以降は書かない
    failure: Mutex<Option<String>>,
}

impl State {
    /// 記録を読み、（`--dry-run` でなければ）詰め直して書き足せる形で開く。
    ///
    /// **1 件も処理する前に呼ぶ。** 記録の置き場所に書けないことを数百点の後で
    /// 知っても、そこまでの記録は残らない。
    pub fn open(path: &Path, dry_run: bool) -> Result<State> {
        let previous = match std::fs::read(path) {
            Ok(bytes) => parse(path, &bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
            Err(e) => {
                return Err(Error::new(
                    ErrorCode::StateInvalid,
                    format!("記録 {} を読めません: {e}", path.display()),
                ));
            }
        };
        let file = if dry_run {
            None
        } else {
            Some(rewrite(path, &previous)?)
        };
        Ok(State {
            path: path.to_path_buf(),
            previous,
            file: Mutex::new(file),
            failure: Mutex::new(None),
        })
    }

    /// 前回この出力先を書き終えているか（指紋を問わない）。
    ///
    /// 書き終えた記録がある出力先は、`--force` が無くても上書きしてよい。
    /// そのファイルは kiri が前回この記録の下で書いたものだからである。
    pub fn knows(&self, output: &str) -> bool {
        self.previous.contains_key(output)
    }

    /// 飛ばしてよい記録を返す。指紋が一致し、書いたファイルが同じ大きさで
    /// 全部残っているときだけ。
    pub fn unchanged(&self, output: &str, fingerprint: u64) -> Option<&Record> {
        let record = self.previous.get(output)?;
        if record.fingerprint != spell(fingerprint) {
            return None;
        }
        if record.status != "ok" && record.status != crate::commands::batch::REJECTED {
            return None;
        }
        let intact = record
            .files
            .iter()
            .all(|f| std::fs::metadata(&f.path).is_ok_and(|m| m.is_file() && m.len() == f.bytes));
        intact.then_some(record)
    }

    /// 書き終えた項目を 1 行足す。失敗した項目と `--dry-run` では何もしない。
    pub fn record(&self, fingerprint: u64, item: &BatchItemReport) {
        if item.status == "error" {
            return;
        }
        let Some(result) = item.result.as_ref() else {
            return;
        };
        let mut file = lock(&self.file);
        let Some(handle) = file.as_mut() else {
            return;
        };
        let record = Record {
            output: item.output.clone(),
            fingerprint: spell(fingerprint),
            status: item.status.to_string(),
            // 組んだ 1 枚も「書いたファイル」に入れる。消えていれば飛ばさない
            files: result
                .output_files()
                .into_iter()
                .chain(item.compose.iter().flat_map(|c| c.output_files()))
                .map(|(path, bytes)| FileRecord { path, bytes })
                .collect(),
            result: result.to_json(),
            compose: item.compose.as_ref().map(|c| c.to_json()),
        };
        let written = serde_json::to_string(&record)
            .map_err(|e| e.to_string())
            .and_then(|mut line| {
                line.push('\n');
                // 1 行を 1 回で書く。途中で止まっても壊れるのは最後の 1 行だけになる
                handle.write_all(line.as_bytes()).map_err(|e| e.to_string())
            });
        if let Err(e) = written {
            *file = None;
            *lock(&self.failure) = Some(e);
        }
    }

    /// 書き足しに失敗していれば、それを言う警告。
    pub fn warning(&self) -> Option<Warning> {
        let reason = lock(&self.failure).clone()?;
        Some(
            Warning::new(
                WarningCode::StateNotSaved,
                format!(
                    "記録 {} へ書き足せなくなったので、それ以降に書き終えた項目は記録していません: {reason}",
                    self.path.display()
                ),
            )
            .with_hint(
                "成果物は正しく書かれています。記録の無い項目は次の実行でやり直しになるだけです。\
                 記録の置き場所の空きと権限を確かめてください",
            )
            .with_data("state", self.path.display().to_string()),
        )
    }
}

fn parse(path: &Path, bytes: &[u8]) -> Result<HashMap<String, Record>> {
    let invalid = |why: &str| {
        Error::new(
            ErrorCode::StateInvalid,
            format!("{} は kiri batch の記録として読めません（{why}）", path.display()),
        )
        .with_hint(
            "--state には kiri batch が書いた記録のパスを渡します。別のファイルを指していないか確かめ、\
             記録が壊れているなら消して流し直してください（全項目がやり直しになります）",
        )
    };
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(first) = lines.next() else {
        // 空のファイルは「記録がまだ無い」と同じ
        return Ok(HashMap::new());
    };
    let header: Header =
        serde_json::from_str(first).map_err(|_| invalid("1 行目が記録の見出しではない"))?;
    if header.kiri_batch_state != FORMAT {
        return Err(invalid(&format!(
            "書式の版 {} はこの kiri が読める版 {FORMAT} ではない",
            header.kiri_batch_state
        )));
    }
    let mut records = HashMap::new();
    for line in lines {
        // 書きかけで止まった行は捨てる（その項目はやり直しになるだけ）
        if let Ok(record) = serde_json::from_str::<Record>(line) {
            records.insert(record.output.clone(), record);
        }
    }
    Ok(records)
}

/// 記録を 1 出力 1 行へ詰め直し、書き足せる形で開く。
///
/// 一時ファイルへ書いてから置き換える。途中で止まっても、前の記録か詰め直した
/// 記録のどちらかが丸ごと残る。
fn rewrite(path: &Path, records: &HashMap<String, Record>) -> Result<File> {
    let failed = |e: std::io::Error| {
        Error::new(
            ErrorCode::StateWriteFailed,
            format!("記録 {} を書けません: {e}", path.display()),
        )
    };
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(failed)?;
        }
    }
    // 並びを決めておく（同じ記録から同じファイルができるように）
    let mut sorted: Vec<&Record> = records.values().collect();
    sorted.sort_by(|a, b| a.output.cmp(&b.output));
    let mut text = serde_json::to_string(&Header {
        kiri_batch_state: FORMAT,
    })
    .expect("見出しは必ず綴れる");
    text.push('\n');
    for record in sorted {
        if let Ok(line) = serde_json::to_string(record) {
            text.push_str(&line);
            text.push('\n');
        }
    }
    crate::image_io::save::write_atomically(path, text.as_bytes()).map_err(failed)?;
    OpenOptions::new().append(true).open(path).map_err(failed)
}

/// 毒された鍵もそのまま使う。中身は「書き足し先」と「キャッシュ」で、
/// 他の項目の panic の途中で止まっても壊れた状態にはならない。
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_matches_the_published_vectors() {
        // http://www.isthe.com/chongo/src/fnv/test_fnv.c の FNV-1a 64
        let hash = |s: &str| {
            let mut h = Fnv64::default();
            h.write(s.as_bytes());
            h.finish()
        };
        assert_eq!(hash(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(hash("a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(hash("foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn fields_are_length_prefixed() {
        let mut a = Fnv64::default();
        a.field(b"ab").field(b"c");
        let mut b = Fnv64::default();
        b.field(b"a").field(b"bc");
        assert_ne!(a.finish(), b.finish());
    }

    #[test]
    fn a_torn_last_line_is_dropped_and_later_lines_win() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let line = |fp: &str| {
            format!(
                r#"{{"output":"o.png","fingerprint":"{fp}","status":"ok","files":[],"result":{{}}}}"#
            )
        };
        let text = format!(
            "{{\"kiri_batch_state\":1}}\n{}\n{}\n{{\"output\":\"x.png\",\"finger",
            line("aaaa"),
            line("bbbb")
        );
        let records = parse(&path, text.as_bytes()).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records["o.png"].fingerprint, "bbbb");
    }

    #[test]
    fn a_file_that_is_not_a_state_is_refused() {
        let path = Path::new("spec.json");
        let err = parse(path, br#"{"items": []}"#).unwrap_err();
        assert_eq!(err.code, ErrorCode::StateInvalid);
        let err = parse(path, b"{\"kiri_batch_state\":99}\n").unwrap_err();
        assert_eq!(err.code, ErrorCode::StateInvalid);
        assert!(parse(path, b"").unwrap().is_empty());
    }
}
