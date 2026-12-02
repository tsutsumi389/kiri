//! アロケータへの小さな窓。アロケータ本体はバイナリ側にある（`main.rs`）ので、
//! ライブラリの側からは、バイナリが登録した関数を呼ぶ形でしか頼めない。
//!
//! 使うのは「段の境目で、アロケータが取っておいた塊を手放す」ことだけである。
//! 切り抜きは 書き出し・画質の測定の前に呼ぶ。登録が無い（テストや、別の
//! アロケータで動かす組み込み先）なら何もしない。
//!
//! 24.5MP（`--tolerance 60`）、51 回の平均で、ピーク RSS は 371MB（棚を空けない版）
//! から 346MB へ下がり、壁時計は +0.7% だった（`docs/phases/19-phase-38.md` §19.6）。

use std::sync::OnceLock;

static TRIM: OnceLock<fn()> = OnceLock::new();

/// アロケータが使い回し用に抱えている塊を手放す関数を登録する。1 回だけ効く。
pub fn set_trim(f: fn()) {
    let _ = TRIM.set(f);
}

/// 登録があれば、抱えている塊を OS へ返す。**生きている確保には触れない。**
pub fn trim() {
    if let Some(f) = TRIM.get() {
        f();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static CALLS: AtomicUsize = AtomicUsize::new(0);

    fn count() {
        CALLS.fetch_add(1, Ordering::SeqCst);
    }

    /// 登録の前は何も起きず、後は呼ぶたびに届く。2 回目の登録は効かない。
    /// 切り抜きのテストも `trim` を呼ぶので、数は「少なくとも」で見る
    #[test]
    fn trim_calls_the_registered_hook_only() {
        trim();
        assert_eq!(CALLS.load(Ordering::SeqCst), 0, "登録の前に呼んだ");
        set_trim(count);
        trim();
        trim();
        let after_two = CALLS.load(Ordering::SeqCst);
        assert!(after_two >= 2);
        set_trim(|| panic!("2 回目の登録が効いた"));
        trim();
        assert!(CALLS.load(Ordering::SeqCst) > after_two);
    }
}
