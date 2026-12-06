# 24. Phase 43: 大きくなりすぎたファイルを、挙動を変えずに分ける

節番号は分割前のまま変えていない。どの節がどの文書にあるかは
[実装計画](../implementation-plan.md) の索引で引く。

Phase 42 までで、`src` の 3 つのファイルが 2,600〜4,000 行に育っていた。**どれも段を
足すたびに末尾へ継ぎ足してきた結果で、1 つのファイルに別々の仕事が並んでいる。**
`kiri cutout` の実行の流れ（`run_in_set`）を読むには、色合わせ・救済・規格の上書き・
キャンバス配置・空間の指示を 4,000 行の中で行き来することになる。

この段は**機能を 1 つも足さない。** 中身を動かさずに置き場所だけを変え、成果物・結果
JSON・`--help`・`kiri schema` が 1 バイトも動かないことを確かめる。

## 24.1 対象と分け方

着手時に 2,500 行を超えていた `src` のファイルのうち、**別々の仕事が 1 つに並んでいる**
3 つを選んだ。

| 元のファイル | 行数 | 分けた後 |
|---|---|---|
| `src/commands/cutout.rs` | 4,020 | `src/commands/cutout/` の 11 ファイル（最大 713 行） |
| `src/commands/schema.rs` | 3,255 | `src/commands/schema/` と `schema/fields/` の 9 ファイル（最大 568 行） |
| `src/cli.rs` | 2,650 | `src/cli/` の 7 ファイル（最大 689 行） |

**`commands/cutout/`** — 根（`mod.rs`）には入口の `run` と、実行の流れを組む
`run_in_set` だけを残し、そこから呼ばれる仕事を 1 つずつ出した。

| ファイル | 中身 |
|---|---|
| `mod.rs` | `run` / `run_in_set`（実行の流れ） |
| `colour.rs` | セットの色合わせ（`ColourTask` / `ColourProbe` / `colour_proxy`）と色の正規化の報告 |
| `rescue.rs` | `--auto` と `--optimize` の救済（モデルへの昇格、採らなかったときの警告） |
| `hints.rs` | 警告に付ける次の一手（`guide_hints`）と `--edge-repair` の報告 |
| `profile_args.rs` | 規格を引数へ当て、上書きを報せる（派生の形式と寸法の警告を含む） |
| `layers.rs` | 影と反射の層 |
| `tilt.rs` | 傾きの補正（`--rotate`） |
| `canvas.rs` | 中身の外接矩形とキャンバスへの配置 |
| `placement.rs` | 入力の画素が最終画像のどこへ置かれたかの対応づけ |
| `side_outputs.rs` | プレビューとデバッグ用マスク |
| `constraints.rs` | 空間の指示（bbox・点・多角形・マスク・trimap）の解決 |

子のモジュール名は、根が使っている `crate::profile` と `crate::transform::rotate` に
ぶつからないよう `profile_args` と `tilt` にした。

**`commands/schema/`** — 2,750 行あった `fields()`（結果の値の読み方の表）が本体で、
これを値の種類ごとに `schema/fields/` へ分けた（`analysis` / `settings` / `finish` /
`mask` / `lint` / `batch` / `compose`）。**表の並びはそのまま `kiri schema` の出力の
並び**なので、`fields/mod.rs` が元と同じ順に連結する。`mask.touches_edge` だけは元の
表で `set.*` と `results[].*` の後ろにあったので、`mask.rs` の別の関数にして同じ位置で
連結している。散文に定数を差し込む `LazyLock` は、使う表の側（`lint.rs` と
`compose.rs`）へ移した。

**`cli/`** — 根には `Cli` と `Command`、および小さいコマンド（info / convert / resize /
rotate / model / schema）の引数を残した。`compose.rs` / `lint.rs` /
`cutout.rs`（cutout と batch）/ `options.rs`（複数のコマンドが共有する組）/
`help.rs`（cutout の長い説明の文面）/ `parse.rs`（値の読み取りと、それが返す型）に分けた。

## 24.2 決めたこと

- **外から見える道は 1 本も変えない。** `crate::cli::CutoutArgs` や
  `kiri::commands::cutout::resolve_bbox` のように、他のモジュールと試験が使っている
  名前は根から `pub use` で出し直した。呼ぶ側のコードは 1 行も変えていない
- **見える範囲は必要な分だけ広げる。** 子へ出した関数・型・フィールドは、兄弟から
  使われるものだけを `pub(super)` にした。外へ出ていなかったものが外へ出ることはない
- **単体試験は、試している関数と同じファイルへ移した。** `commands/cutout.rs` の
  35 本は 6 つの子へ、`cli.rs` の 22 本は `parse.rs` と根へ分かれた。本数は変わらない
- **`--help` に出る文面（引数の doc コメント）には触れない。** ファイル名を指す
  コメントは `cli/` や `commands/cutout/` へ直したが、clap が `--help` に使う doc
  コメントの中の `cli.rs` はそのまま残した（直すと `--help` が動く）
- 切り分けは手で写さず、項目の境界を機械的に切り出して移した。中身の行は 1 行も
  書き換えていない（`use` と、見える範囲の `pub(super)` を除く）

## 24.3 確かめたこと（2026-12-06）

着手時の main（f289acc）と分けた後の版を、どちらも `--release` で建てて比べた。

1. **`kiri schema` が一致する。** 全体（`--json` / `--brief` / `--summary`）と、
   10 コマンドそれぞれの絞り込み（既定と `--brief`）がバイト一致した
2. **`--help` と `-h` が一致する。** 根と 10 コマンド、`model list` のすべて
3. **成果物が一致する。** リポジトリの実写の背景 3 枚に、既定・`--auto`・
   `--optimize`・キャンバスと影と反射・`--rotate auto`・`--profile` と色の正規化・
   bbox と `--edge-repair auto` とプレビュー・点と多角形と派生とデバッグ用マスク・
   matting の切り替えの 9 通りを当て、書き出した 21 本の画像がバイト一致した。
   結果 JSON は `elapsed_ms` を除いて一致し、`info` と `kiri lint` の結果も一致した
4. **試験が通る。** `cargo test --profile ci-test` は分ける前も後も 1,525 本が通り、
   失敗 0・無視 23 だった。試験の名前の集合も、モジュールの道が変わった単体試験を
   除いて一致する。`cargo fmt --check` が通り、`cargo clippy --all-targets` は着手前から
   出ている `src/cutout/subject.rs` の 1 件だけだった

## 24.4 受け入れ条件

1. §24.3 の 1〜3 がすべてバイト一致（`elapsed_ms` を除く）
2. `cargo test --profile ci-test` の通過数が着手時と同じ（1,525 本、失敗 0、無視 23）
3. 他のモジュールと試験のコードに差分が無い（コメントを除く）
4. `cargo fmt --check` が通り、clippy に新しい警告が出ない

## 24.5 やらないこと

- **`tests/cli.rs`（17,972 行）は分けていない。** 本体ではなく試験で、統合試験の
  ファイルを分けると試験の crate の数が変わり、ビルドの時間が動く。分けるなら
  `tests/cli/main.rs` の下へモジュールとして並べる形になるが、別の段で測ってから決める
- `src/cutout/` の 2,000 行台のファイル（`floodfill.rs` / `diagnostics.rs` /
  `refine.rs` / `mod.rs` / `background.rs`）は、1 つのアルゴリズムが 1 ファイルに
  収まっている形で、仕事が並んでいるわけではない。この段の対象から外した
- `run_in_set` そのもの（650 行）は割っていない。実行の流れを 1 箇所で読めることを
  優先した。段ごとの関数へ割るのは、変数の受け渡しが増える割に読みやすくならない
