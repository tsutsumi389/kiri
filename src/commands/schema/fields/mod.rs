//! 結果の値の読み方（`kiri schema` の `fields`）。
//!
//! 表は値の種類ごとにファイルを分けてある。**並びは `kiri schema` の出力の並び**なので、
//! 足すときは置き場所だけでなく `fields` の並びも見ること。

mod analysis;
mod batch;
mod compose;
mod finish;
mod inspect;
mod lint;
mod mask;
mod settings;

use crate::report::FieldEntry;

/// 結果の値の読み方。
///
/// **警告が出ていない値をどう読むか**を配るための表である。しきい値は実装の
/// 定数をそのまま置く——`0.10` と書き写した瞬間に、較正で定数を動かしたときに
/// 嘘になる。
pub(super) fn fields() -> Vec<FieldEntry> {
    let mut out = analysis::entries();
    out.extend(settings::entries());
    out.extend(finish::entries());
    out.extend(mask::entries());
    out.extend(lint::entries());
    out.extend(batch::entries());
    out.extend(mask::touches_edge());
    out.extend(compose::entries());
    out.extend(inspect::entries());
    out
}
