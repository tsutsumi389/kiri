# 25. Phase 44: CLI の統合試験を節ごとのモジュールへ分ける

節番号は分割前のまま変えていない。どの節がどの文書にあるかは
[実装計画](../implementation-plan.md) の索引で引く。

Phase 43 は `src` の大きなファイルを分けたが、**`tests/cli.rs`（17,972 行・380 本）は
外した**（§24.5）。統合試験のファイルを分けると試験の crate の数が変わり、ビルドの
時間が動くので、測ってから決める、とした。この段はそれを測って決め、分ける。

この段も**機能を 1 つも足さない。** 試験の中身は 1 行も書き換えず、置き場所だけを
変える。

## 25.1 分け方

**試験の crate は 1 つのまま**にした。`tests/cli.rs` を `tests/cli/main.rs` へ置き換え、
節（元のファイルの `// --- ... ---` の区切り）ごとに子のモジュールへ出した。
Cargo は `tests/cli/main.rs` を `cli` という 1 つの試験として拾うので、
`cargo test --test cli` はそのまま通る。

ファイルを `tests/*.rs` へ並べる道（crate を 25 個にする道）は採らない。統合試験は
crate ごとに kiri と依存を結び直し、別のバイナリになるので、本数が増えるほど
リンクと起動の費用が積み上がる。

| モジュール | 行 | 本数 | 元の節 |
|---|---:|---:|---|
| `main.rs` | 180 | 0 | 共通の手助け（`kiri()` / `json_stdout` など）と、3 つ以上の節が使う手助け |
| `info.rs` | 575 | 13 | info / 色空間 |
| `convert.rs` | 495 | 10 | convert |
| `max_bytes.rs` | 520 | 11 | `--max-bytes`（Phase 19） |
| `outputs.rs` | 1,112 | 22 | 多派生出力とマニフェスト（Phase 20） |
| `contract.rs` | 243 | 9 | エラー処理 / 出力規約 |
| `resize_rotate.rs` | 482 | 17 | resize / rotate |
| `cutout.rs` | 442 | 9 | cutout |
| `constraints.rs` | 1,585 | 32 | 空間的な指示（トライマップ / マスク画像 / ポリゴン） |
| `canvas.rs` | 339 | 11 | キャンバス配置（Phase 4） |
| `shadow.rs` | 523 | 15 | 落ち影の合成（Phase 15） |
| `reflection.rs` | 927 | 19 | 反射の合成（Phase 25） |
| `batch.rs` | 366 | 15 | batch（Phase 5） |
| `preview.rs` | 898 | 25 | 検証用プレビューと診断値 |
| `defaults.rs` | 443 | 11 | 既定値の重複 |
| `dry_run.rs` | 305 | 8 | dry-run |
| `schema.rs` | 1,080 | 26 | schema |
| `fields.rs` | 1,140 | 13 | 値の読み方（fields） |
| `optimize.rs` | 623 | 12 | 探索を kiri に任せる（`--optimize`） |
| `auto.rs` | 276 | 5 | 1 手で最良の経路を通す（`--auto`） |
| `cutout_rotate.rs` | 1,073 | 23 | `cutout --rotate` / `--rotate auto`（Phase 23） |
| `fail_on.rs` | 861 | 16 | `--fail-on` / exit 5 |
| `profile.rs` | 2,007 | 27 | `--profile` / `kiri lint`（Phase 22） |
| `set.rs` | 643 | 11 | セット内のスケール・余白の統一（batch の `set`） |
| `webp.rs` | 724 | 15 | WebP |
| `lint_many.rs` | 187 | 5 | `kiri lint` をまとめて回す（Phase 40） |

並びは元のファイルの節の順で、隣り合う小さな節（info と色空間、エラー処理と出力規約、
resize と rotate、`--rotate` の 2 節）は 1 つにまとめた。いちばん大きい `profile.rs`
（2,007 行）は 1 つの節のまま残した。中で割る筋は試験の中身に踏み込むことになるので、
この段の外に置く。

## 25.2 決めたこと

- **子は `use super::*;` で根の手助けを使う。** 根の `use`（`Path` / `Value` /
  `common::...` など）も同じ glob で届くので、子ごとに `use` を書き並べない
- **節をまたぐ手助けの置き場所は、使う節の数で決める。** 定義した節の外の 3 つ以上の節が
  使うもの（`write_spec` / `run_batch` / `schema_json` / `convert_json` /
  `cutout_on_canvas` / `fields_of`）は根へ上げた。2 つまでのものは定義した節に残して
  `pub(crate)` にし、使う側が `use super::<節>::...;` で名指しする。どの節がどの節の
  手助けに頼っているかが、ファイルの頭で読める
- **`tests/common/` はそのまま共有する。** `tests/cli/main.rs` からは
  `#[path = "../common/mod.rs"]` で同じファイルを読む。他の統合試験は触れていない
- **試験の名前にモジュールの道が付く。** `cargo test` の出力は
  `profile::what_a_profile_writes_...` のようになる。名前の一部で絞る使い方
  （`cargo test --test cli lint`）はそのまま効く。`--exact` で全名を渡していたなら
  道を足す必要がある
- **切り分けは手で写さず、区切りの行で機械的に切り出した。** 中身の行は 1 行も
  書き換えていない（`use`、`pub(crate)`、rustfmt による折り返しを除く）。
  分ける前と後の行の多重集合を突き合わせ、差がそれだけであることを確かめた
- `src` と `tests/fixtures/README.md` のコメントで `tests/cli.rs` を指していた 6 箇所は、
  新しい置き場所へ直した。過去の段の記録（`docs/phases/`）は当時の名前のまま残す

## 25.3 ビルドの時間（2026-12-06）

**分けた方が速い。** 試験の crate だけを建て直す時間を、分ける前（main の 50a036d）と
後で 3 回ずつ測った。機械は Phase 42 と同じ 4 コアの Xeon（クラウド）、rustc 1.97.0。
依存と kiri 本体は建て終えた状態から、試験のファイルを `touch` してから
`cargo test --test cli --no-run` を回した。

| 測り方 | 分ける前 | 分けた後 | 差 |
|---|---:|---:|---:|
| `--profile ci-test`（CI と同じ。incremental なし） | 18.84 秒（18.10〜18.92） | 10.87 秒（10.29〜11.80） | **−42%** |
| dev、incremental なし（環境変数で切る） | 5.5 秒（5.27 / 5.80） | 3.83 秒（3.65〜3.97） | −30% |
| dev、incremental、試験を 1 本足す | 3.75 秒（3.73〜3.89） | 1.62 秒（1.59〜1.66） | **−57%** |

値は中央値（括弧は範囲）。dev・incremental なしの分ける前の 1 回目は、環境変数を
変えたことで kiri 本体まで建て直したので数えていない。incremental の行は、分ける前は
`tests/cli.rs` の末尾へ、分けた後は `tests/cli/lint_many.rs` の末尾へ試験を 1 本ずつ
足して測った。

**速くなった理由は LLVM の並列度である。** rustc は非 generic の項目をモジュールごとに
codegen unit へ振り分けてから、`codegen-units`（`ci-test` は 16）まで束ねる。
1 つのモジュールに 380 本が並んでいると、その大半が 1 つの unit に入り、LLVM の
最適化がその 1 本のスレッドで律速する。`-C save-temps` で unit ごとのオブジェクトを
出して確かめた。

| | unit の数 | 最大の unit | 合計 |
|---|---:|---:|---:|
| 分ける前 | 17 | 4.29 MB（合計の 61%） | 7.04 MB |
| 分けた後 | 17 | 0.88 MB（合計の 11%） | 7.74 MB |

合計は 10% 増えた（unit をまたぐ呼び出しのぶん、インライン化が減る）が、いちばん重い
1 本が 5 分の 1 になったので、4 コアでも壁時計は縮む。incremental の dev では、
変えたモジュールの unit だけを作り直せるようになったことが効いている。

**試験の実行時間は動かない。** 380 本の実行は分ける前も後も 17.3 秒だった
（`ci-test`、4 コア）。

## 25.4 確かめたこと（2026-12-06）

1. **本数と結果が一致する。** `cargo test --profile ci-test --test cli` は分ける前も後も
   379 本が通り、失敗 0・無視 1。試験の名前の集合は、モジュールの道を外すと一致した
2. **試験全体が通る。** `cargo test --profile ci-test` は分ける前（Phase 43 の記録）と
   同じ 1,525 本が通り、失敗 0・無視 23
3. `cargo fmt --check` が通る。`cargo clippy --profile ci-test --test cli -- -D warnings`
   は警告 0。`--all-targets` は着手前から出ている `src/cutout/subject.rs` の 1 件
   （手元の clippy 1.97 だけが出す）のみ
4. MSRV（`cargo +1.85 check --all-targets`）が通る

## 25.5 受け入れ条件

1. `cargo test --test cli` の通過・無視の数と、試験の名前の集合（モジュールの道を除く）が
   分ける前と一致する
2. 試験全体の通過数が着手時と同じ（1,525 本、失敗 0、無視 23）
3. `ci-test` での試験の crate のビルド時間が延びない
4. `cargo fmt --check` が通り、clippy に新しい警告が出ない

## 25.6 やらないこと

- **他の統合試験（`tests/compose.rs` の 4,089 行など）は分けていない。** いちばん
  大きい `compose.rs` でも `cli.rs` の 4 分の 1 で、ビルドの時間に効く大きさではない。
  効くかどうかは同じ測り方で確かめられる
- `src/cutout/` の 2,000 行台のファイルは、§24.5 と同じ理由で対象の外に置いたまま
- 試験の中身には手を入れていない（手助けの名前を揃える、似た試験をまとめる、など）。
  入れると「1 行も書き換えていない」と言えなくなり、分けたことの確かめが効かなくなる
