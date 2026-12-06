# 29. Phase 48: 引数の誤りも `--json` なら JSON で返す

節番号は分割前のまま変えていない。どの節がどの文書にあるかは
[実装計画](../implementation-plan.md) の索引で引く。

kiri の契約は「`--json` なら stdout は成功でも失敗でも JSON」である。Phase 45 で
panic を塞いだあと、**この約束を破る失敗は引数の段だけ**になっていた。綴り違いの
オプション、読めない値、足りない引数は clap が先に検証し、kiri のエラー型を通らない。
`--json` を付けても stdout は空のまま exit 2 で終わり、説明は stderr の英文だけだった。
`errors[]` のどの code にも対応しないので、エージェントは「stdout が空で 2 なら
stderr を読む」という例外の分岐を書くしかなかった（[26. Phase 45](26-phase-45.md) の 26.8）。

この段で、`--json` を付けた実行では引数の誤りも `ErrorReport` で返すようにした。

## 29.1 何を返すか

```
$ kiri cutout product.jpg -o out.png --tolerence 20 --json
{ "schema_version": 2, "error": { "code": "UNKNOWN_ARGUMENT",
  "message": "unexpected argument '--tolerence' found",
  "hint": "'--tolerance' のことではありませんか。使い方: kiri cutout [OPTIONS] --output <OUTPUT> <INPUT>。オプションの綴り・既定値・受け付ける値は kiri schema cutout --brief --json が返します" } }
```

新しい code は 5 つで、どれも exit 2（`Argument`）に置いた。

| code | clap の種類 |
|---|---|
| `UNKNOWN_ARGUMENT` | 知らないオプション、余分な位置引数 |
| `UNKNOWN_COMMAND` | サブコマンドの綴り違い |
| `MISSING_ARGUMENT` | 必須の引数・サブコマンドが無い |
| `ARGUMENT_CONFLICT` | 同時に使えないオプションの組 |
| `INVALID_ARGUMENT_VALUE` | 値が読めない・値域の外・値の個数違い |

`hint` には、clap が見つけた近い綴り（オプション・サブコマンド・値）、受け付ける値の
一覧、落ちたコマンドの使い方の 1 行、`kiri schema <command> --brief --json`（コマンドが
分からなければ `--summary`）を、この順で入れる。

## 29.2 値の誤りは、専用の code があればそれを名乗る

`--angle sideways` は `INVALID_ARGUMENT_VALUE` ではなく `INVALID_ANGLE` を返す。
spec（`kiri batch`）では同じ値の誤りに専用の code が付くのに、CLI では付かない、
という食い違いがカタログに 6 か所書かれていた（「spec 経由でのみこの code で、CLI では
clap が code 無しの exit 2 で断る」）。エージェントは「この code ならこの項目を直す」で
分岐を書くので、入口によって code が変わると同じ分岐が 2 本要る。

対応は `cli::arg_error::VALUE_CODES` の表 1 つに置いた（20 項目）。`--angle` /
`--bbox` / `--fg-seed` / `--fg-polygon` / `--bg-polygon` / `--canvas` / `--background` /
`--shadow-color` / `--width` / `--height` / `--fill-ratio` / `--quality` / `--effort` /
`--max-bytes` / `--derive` / `--rotate` / `--fail-on` / `--profile` / `--format` /
`--formats`。表の綴りが実在するオプションであることは単体試験が見ている。

## 29.3 決めたこと

- **exit code は変えない。** 新しい 5 つも、表で引く既存の code も、すべて 2 である。
  「2 なら引数の誤り」と読んでいる呼び出し側の分岐はそのまま通る
- **`--json` は clap に解かせる前に、引数の並びから探す。** 解けなかったから聞いて
  いるので、解いた結果は無い。`--json` は global なのでどこに置いてもよく、`--` より
  後ろは値（ファイル名）なので数えない
- **`--json` を付けない実行は何も変えない。** clap の文面が stderr に出る。人が読む
  場面で、clap より良い文面を自前で組む理由が無い
- **`message` は clap の文面のままにした（英語）。** 値を読む関数（`parse_bbox` など）が
  返す日本語の理由は clap の文面の中に入っており、自前で組み直すとそれが落ちる。
  付けない実行の stderr とも同じ文になる。kiri の言葉は `hint` に書く
- **`--help` と `--version` は `--json` を付けても文面のまま**（exit 0）。失敗では
  ないうえ、機械向けのヘルプは `kiri schema` が既に持っている
- **専用の code を持たない値（`--tolerance` など）に `INVALID_SETTING` を借りない。**
  あちらは「spec の設定値」と名乗っており、CLI の綴りの誤りまで含めると意味が広がる
- **`ErrorBody` の形は変えていない。** どのオプションで落ちたかを別のキーで返す案も
  あったが、専用の code（29.2）と `message` で足りるので、契約の形を増やさなかった。
  `schema_version` も 2 のまま
- clap が今後足すかもしれない種類と、clap 自身の書き出しの失敗は、これまでどおり
  clap の作法で出す（JSON にはならない）

## 29.4 届かないもの

- **巻き戻らない落ち方**（Phase 45 の 26.8）は引き続き JSON にならない
- `--tolerance -1` のように負の数をハイフン付きで渡すと、clap はそれを値ではなく
  知らないオプションとして読む。返る code は `UNKNOWN_ARGUMENT` で、`hint` に
  `=` でつなぐ書き方（`--tolerance=-1`）を添える。clap 自身の助言（`-- -1`）は
  位置引数向けで、オプションの値には効かないので使わない
