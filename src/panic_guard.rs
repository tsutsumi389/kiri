//! panic を `INTERNAL_ERROR` に変える関門。
//!
//! kiri の契約は「`--json` なら stdout は成功でも失敗でも JSON」である。ところが
//! Rust の panic は既定では stdout に何も書かずに exit 101 で終わる。エージェントは
//! 空の stdout を JSON として読めず、101 という表に無い番号を受け取る——**契約の
//! 外へ落ちる唯一の道**がこれだった。
//!
//! # 何をするか
//!
//! - [`catch`] は処理を `catch_unwind` で囲み、panic を
//!   [`ErrorCode::InternalError`] の [`Error`] に変える。`main` は
//!   コマンド全体を、`batch` と `lint`（複数入力）は 1 項目ずつをこれで囲む。
//!   1 枚の素材が kiri の不具合を踏んでも、**その項目だけが `status: "error"`
//!   で落ち、残りは処理し切る**（batch の「1 件の失敗で全体を止めない」が
//!   panic にも及ぶ）
//! - [`install`] は panic の位置（ファイルと行）を拾う hook を足す。位置は
//!   `catch_unwind` の payload には載らないので、hook で控えておかないと
//!   `message` に出せない。既定の hook はそのまま呼ぶので、stderr の出力と
//!   `RUST_BACKTRACE` はこれまでどおり効く
//!
//! # 届かないもの
//!
//! 囲めるのは**巻き戻る panic だけ**である。スタックの溢れ、確保の失敗、
//! panic の最中の panic はプロセスを abort させ、どの関門も通らない。
//! `Cargo.toml` の `[profile.*]` に `panic = "abort"` を書くとこの関門は
//! 丸ごと無効になる（試験がそれを見張る）。

use std::any::Any;
use std::cell::RefCell;
use std::panic::{self, AssertUnwindSafe};

use crate::error::{Error, ErrorCode, Result};

thread_local! {
    /// このスレッドで最後に起きた panic の位置。
    ///
    /// **スレッドごとに持つ。** batch は項目を並列に回すので、1 つの大域の
    /// 置き場だと、2 つの項目が同時に panic したときに位置が入れ替わる。
    /// rayon の作業スレッドで起きた panic は呼び出し側のスレッドへ運ばれるが、
    /// そのときは位置がここに無い——位置を言わずに中身だけを返す
    static LOCATION: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// panic の位置を控える hook を足す。**プロセスで 1 度だけ呼ぶ**（`main` の先頭）。
///
/// ライブラリとして組み込む側は呼ばなくてよい。呼ばなければ `message` に
/// 位置が付かないだけで、[`catch`] はそのまま働く。
pub fn install() {
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()));
        LOCATION.with(|slot| *slot.borrow_mut() = location);
        previous(info);
    }));
}

/// `f` を囲み、panic を [`ErrorCode::InternalError`] に変える。
pub fn catch<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_value(f).and_then(|r| r)
}

/// [`catch`] の、`Result` を返さない処理のための形。
///
/// batch の pass 1（測るだけで失敗を報告しない段）が使う。そこでの panic は
/// 「測れなかった」と同じに扱い、本当の失敗は pass 2 がその項目で報告する。
pub fn catch_value<T>(f: impl FnOnce() -> T) -> Result<T> {
    // 前の panic の位置を持ち越さない。rayon から運ばれた panic は位置を
    // 持たないので、残っていると**別の panic の位置**を言ってしまう
    LOCATION.with(|slot| slot.borrow_mut().take());
    panic::catch_unwind(AssertUnwindSafe(f)).map_err(|payload| {
        let location = LOCATION.with(|slot| slot.borrow_mut().take());
        internal_error(payload.as_ref(), location.as_deref())
    })
}

/// panic の中身から [`Error`] を組む。
fn internal_error(payload: &(dyn Any + Send), location: Option<&str>) -> Error {
    let what = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("（panic の中身が文字列ではない）");
    let message = match location {
        Some(at) => format!("kiri の内部で処理が中断しました（panic）: {what}（{at}）"),
        None => format!("kiri の内部で処理が中断しました（panic）: {what}"),
    };
    Error::new(ErrorCode::InternalError, message).with_hint(
        "kiri 自身の不具合です。同じ入力と引数で回し直すと、多くは同じところで落ちます。\
         入力を変えて避けられる場合もありますが、message（panic の中身と位置）と入力を\
         添えて報告してください",
    )
}

/// 試験のためだけに panic を起こさせる環境変数。
///
/// **`debug_assertions` を有効にした build でしか読まない。** 配布する
/// release build では、この名前を設定しても何も起きない。値を含むパスの
/// 画像を読み込もうとした時点で panic する（[`inject`]）。
pub const KIRI_TEST_PANIC: &str = "KIRI_TEST_PANIC";

/// [`KIRI_TEST_PANIC`] が `path` を指していれば panic する。
///
/// 画像の読み込みの入口（`image_io::load::load_with`）から呼ぶ。そこは
/// info / convert / cutout / batch / lint のどれもが通るので、1 か所で全部の
/// 経路を試せる。
pub fn inject(path: &std::path::Path) {
    #[cfg(debug_assertions)]
    if let Some(needle) = std::env::var_os(KIRI_TEST_PANIC) {
        let needle = needle.to_string_lossy();
        if !needle.is_empty() && path.to_string_lossy().contains(needle.as_ref()) {
            panic!("{KIRI_TEST_PANIC} が {} で panic させた", path.display());
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_with_a_string_literal_becomes_an_internal_error() {
        let e = catch::<()>(|| panic!("壊れた")).unwrap_err();
        assert_eq!(e.code, ErrorCode::InternalError);
        assert!(e.message.contains("壊れた"), "{}", e.message);
        assert!(e.hint.is_some());
    }

    #[test]
    fn a_formatted_panic_keeps_its_message() {
        let n = 7;
        let e = catch::<()>(|| panic!("{n} 番目で壊れた")).unwrap_err();
        assert!(e.message.contains("7 番目で壊れた"), "{}", e.message);
    }

    #[test]
    fn a_non_string_payload_is_still_reported() {
        let e = catch::<()>(|| std::panic::panic_any(42_u32)).unwrap_err();
        assert_eq!(e.code, ErrorCode::InternalError);
        assert!(e.message.contains("文字列ではない"), "{}", e.message);
    }

    /// 囲んだ処理の `Ok` と `Err` は素通しする。関門が変えるのは panic だけ。
    #[test]
    fn ordinary_results_pass_through() {
        assert_eq!(catch(|| Ok(3)).unwrap(), 3);
        let e = catch::<()>(|| Err(Error::new(ErrorCode::EmptyImage, "空"))).unwrap_err();
        assert_eq!(e.code, ErrorCode::EmptyImage);
    }

    /// rayon の作業スレッドで起きた panic も、呼び出し側で捕まる。
    ///
    /// cutout の中は rayon で並列に回っているので、panic の大半はここを通る。
    #[test]
    fn a_panic_inside_rayon_is_caught_by_the_caller() {
        use rayon::prelude::*;
        let e = catch(|| {
            let v: Vec<u32> = (0..64u32)
                .into_par_iter()
                .map(|i| {
                    if i == 40 {
                        panic!("40 で壊れた")
                    } else {
                        i
                    }
                })
                .collect();
            Ok(v.len())
        })
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::InternalError);
        assert!(e.message.contains("40 で壊れた"), "{}", e.message);
    }

    /// `panic = "abort"` はこの関門を丸ごと無効にする。**書いたらここで落とす。**
    #[test]
    fn no_profile_aborts_on_panic() {
        let manifest = include_str!("../Cargo.toml");
        for line in manifest.lines() {
            let line = line.split('#').next().unwrap_or("").replace(' ', "");
            assert!(
                !line.starts_with("panic="),
                "Cargo.toml が panic の扱いを変えている: {line}"
            );
        }
    }
}
