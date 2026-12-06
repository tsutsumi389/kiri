# 26. Phase 45: panic しても JSON を返す

節番号は分割前のまま変えていない。どの節がどの文書にあるかは
[実装計画](../implementation-plan.md) の索引で引く。

kiri の契約は「`--json` なら stdout は成功でも失敗でも JSON」である。ところが
`main.rs` に panic を受け止める場所が無く、`src` には `unwrap` / `expect` が
約 580 か所ある。どれか 1 つでも踏むと、**stdout は空のまま exit 101 で終わっていた。**
エージェントは空の stdout を JSON として読めず、101 という表に無い番号を受け取る。
`kiri batch` では 1 項目の panic が実行全体を落とし、それまでに書いた数百点の報告も
消えた。

この段はそこを塞ぐ。あわせて、自前で書いたパーサ（埋め込み ICC と AVIF の箱）を
壊れた入力で叩く試験を足した。その試験が、panic ではなく **abort** で落ちる入力を
1 つ見つけたので、それも塞いだ（26.3）。

## 26.1 panic を `INTERNAL_ERROR` に変える

新しい module `panic_guard` に 2 つの入口を置いた。

- `catch` は処理を `catch_unwind` で囲み、panic を `INTERNAL_ERROR` の `Error` に変える。
  `main` はコマンド全体（`dispatch`）をこれで囲み、`ErrorReport` を返して **exit 1** で
  終わる
- `install` は panic の位置（ファイル:行:列）を控える hook を足す。位置は
  `catch_unwind` の payload に載らないので、hook で拾わないと `message` に出せない。
  既定の hook はそのまま呼ぶので、stderr への出力とバックトレースの指定はこれまでどおり効く

```json
{ "schema_version": 2, "error": { "code": "INTERNAL_ERROR",
  "message": "kiri の内部で処理が中断しました（panic）: ...（src/...:123:45）",
  "hint": "kiri 自身の不具合です。..." } }
```

決めたこと:

- **exit code は新しく足さない。** `INTERNAL_ERROR` は一般エラー（1）に置いた。
  番号を足すと、「0 以外は失敗」以外の読み方をしている呼び出し側の分岐が全部変わる。
  分けたい呼び出し側は code で分けられる
- **位置はスレッドごとに控える。** batch は項目を並列に回すので、大域の置き場 1 つだと
  2 項目が同時に panic したときに位置が入れ替わる。rayon の作業スレッドで起きた panic は
  呼び出し側へ運ばれるが、そのときは位置を持たないので、中身だけを返す
- **エラーを出す側は panic しない。** `emit_error` は `println!` をやめて `writeln!` の
  失敗を捨てる形にした。`println!` は読み手が先に閉じたパイプで panic し、そこは
  関門の外なので exit 101 に戻ってしまう
- **`Cargo.toml` に `panic = "abort"` を書くと関門は丸ごと無効になる。** 単体試験が
  `Cargo.toml` を読んで見張る

## 26.2 batch と lint は 1 項目ずつ囲む

`kiri batch` の各項目（pass 2 の切り抜き）と、`kiri lint` を複数の入力で回すときの
各ファイルを `catch` で囲んだ。panic した項目は他の失敗と同じ形
（`status: "error"`、`error.code: "INTERNAL_ERROR"`）で `results[]` に並び、
残りの項目は処理し切る。終了コードは他の項目の失敗と同じく 4 である。

`set` の pass 1（寸法を測るだけの段）と、`set.match_color` の基準を自動で選ぶために
測る段も囲んだ。この 2 つは読めない画像を「測れなかった」として黙って外す段なので、
panic も同じ扱いにした。その項目の失敗は pass 2 が報告する。

## 26.3 巨大な寸法を名乗る画像を、確保する前に断る

26.4 の試験で、704 バイトの WebP が **17GB の確保に失敗して abort** した。VP8X が
16711692 × 256 画素を名乗る壊れたヘッダである。abort は panic ではないので 26.1 の
関門にも捕まらず、stdout は空のまま終わる。

`image` は `ImageReader::decode` の経路では確保の上限を見るが、kiri は ICC と EXIF を
取るためにデコーダを直接使っており、そこでは見ない。そこで読み込みの入口
（`image_io::load`）で、**ヘッダが名乗る寸法をデコードの前に確かめる**ようにした。
上限は `MAX_INPUT_PIXELS` = 16384 × 16384（約 2.7 億画素）で、超えると
`INPUT_TOO_LARGE`（exit 3）で断る。

上限は実用の素材より十分に大きく取った。中判デジタルの 1.5 億画素も通る。
これを超える画像は、仮に正しくても切り抜きの作業域が数十 GB になり、どのみち通らない。

## 26.4 自前のパーサを壊れた入力で叩く

`src/fuzz.rs`（試験のときだけ組む）に、決まった手順で入力を壊す仕組みと 4 本の試験を置いた。

| 対象 | 種 | 既定の件数 |
|---|---|---:|
| `color::icc::interpret`（解釈が通れば `convert_pixel` まで） | sRGB と合成 ICC 5 種（Display P3 / sRGB v2 / Adobe RGB / DCI-P3 / ROMM） | 1 種 2 万件 |
| `image_io::avif_meta::probe` | kiri が書いた AVIF（不透明 / 透過） | 1 種 2 万件 |
| `image_io::heif::detect` | AVIF と HEIC の頭 | 1 種 2 万件 |
| `image_io::load::load`（読み込みの入口全体。`image` と `kamadak-exif` も通る） | ICC 付き JPEG、PNG、WebP | 1 種 1,000 件 |

壊し方は、全ての長さでの切り詰め（4KB 以下の種）、1〜8 バイトの書き換え、
4 / 2 バイトの欄を「効く値」（0、1、最大、長さ ±1 など）に変える、区間の削除と複製で、
これを 1〜3 回重ねる。乱数は種を固定した xorshift なので、落ちた試験は何度回しても
同じ入力で落ちる。落ちた入力の番号と先頭のバイト列を表明の文に出す。
長く回すときは `KIRI_FUZZ_CASES` で 1 種あたりの件数を上書きする。

**見たのは panic しないことだけ**で、壊れた入力を「解釈できない」と返すか、たまたま
読める形として返すかは問わない。

結果（2026-12-06、4 コアの Xeon）:

- ICC / AVIF / HEIF の判別は、1 種 50 万件（10 種、合わせて 500 万件）で panic 0。
  境界の扱いは既に `get` と `checked_*` で閉じてあった
- 読み込みの入口は 1 種 5,000 件の時点で 26.3 の abort を見つけた。直した後は 1 種 2 万件で panic 0

## 26.5 panic を試験で起こす

`KIRI_TEST_PANIC` に文字列を設定すると、そのパスを含む画像を読もうとした時点で
panic する。**`debug_assertions` を有効にした build でしか読まない**ので、配布する
release build では何も起きない（試験に使う `ci-test` は有効）。読み込みの入口に
置いたので、info / cutout / batch / lint のどの経路も 1 か所で試せる。

`tests/cli/panic.rs` が次を確かめる。

1. `info --json` の panic が `INTERNAL_ERROR` の JSON になり、exit 1 で終わる。
   `message` に中身と位置が載る
2. `--json` の無いときは stderr に出て、stdout は空
3. `cutout` の panic も JSON になり、成果物は書かれない
4. batch の 3 項目のうち 1 つが panic しても、残り 2 つは書かれ、exit 4。
   `--jobs 1`（プールを建てない経路）と既定の両方
5. `set.align` の pass 1 で panic した項目は「測れなかった」に数えられる（`measured` が 2）
6. `set.match_color` の基準選びで panic した項目は基準に選ばれない
7. `kiri lint` に 3 枚を渡し、1 枚が panic しても残り 2 枚は検査される

## 26.6 確かめたこと（2026-12-06）

1. `cargo test --profile ci-test` が通る。1,546 本、失敗 0、無視 23（着手時の 1,525 本に、
   単体 13 本と CLI 8 本を足した）
2. `cargo fmt --check` が通る。`cargo clippy --profile ci-test --all-targets` は
   着手前から出ている `src/cutout/subject.rs` の 1 件（手元の clippy 1.97 だけが出す）のみ
3. MSRV（`cargo +1.85 check --all-targets`）と、`debug_assertions` の無い
   `cargo check --release` が通る

## 26.7 受け入れ条件

1. `--json` の実行で panic が起きても、stdout は `INTERNAL_ERROR` の `ErrorReport` で、
   exit 1 になる
2. batch と lint（複数入力）で 1 項目の panic が他の項目を止めない
3. 自前のパーサの試験が、既定の件数で panic 0
4. 巨大な寸法を名乗る壊れた画像が abort せず `INPUT_TOO_LARGE` で返る

## 26.8 届かないもの・やらないこと

- **巻き戻らない落ち方は救えない。** 確保の失敗（26.3 で入口の 1 つは塞いだが、
  上限の内側でも作業域が足りなければ落ちる）、スタックの溢れ、panic の最中の panic は
  プロセスを abort させる。stdout は空のまま、exit はシグナルによる
- **`unwrap` / `expect` を減らす作業はしていない。** 約 580 か所の多くは試験と、
  不変条件を言い切る箇所である。どれが本当に踏まれうるかは、関門ができたいま
  `INTERNAL_ERROR` の報告から辿れる
- **`cargo fuzz`（libFuzzer）は入れていない。** nightly が要り、MSRV 1.85 の CI では
  回らない。決まった手順で壊す試験なら `cargo test` のまま回り、落ちた入力も再現できる
- 引数の書式や値域の誤りは、これまでどおり clap が stderr に出して exit 2 で終わる
  （JSON は返らない）。panic ではないので、この段の対象の外である（[29. Phase 48](29-phase-48.md) で `--json` なら JSON を返すようにした）
