# 30. Phase 49: 切り抜いた商品ごとに、batch の spec から 1 枚を組む（`compose`）

節番号は分割前のまま変えていない。どの節がどの文書にあるかは
[実装計画](../implementation-plan.md) の索引で引く。

バナーや見出し画像を商品の数だけ作るとき、これまでは `kiri batch` で切り抜いた後に
`kiri compose` を商品の数だけ呼んでいた。そのたびに layout をコピーし、商品の
`source` と見出しの `lines` を書き換える。エージェントにとっては「同じ構図に違う
商品と文字を入れる」だけの作業に、ファイルの複製と N 回の呼び出しと N 個の結果の
突き合わせが要っていた。しかも batch の `--state`・項目ごとの失敗の隔離・`--jobs` の
並列が compose の側には無い。

この段で、batch の spec の最上位に `compose` を足した。ひな形を 1 つ書けば、項目を
切り抜き終えたその場で、**切り抜いた出力を名指しの画像の層へ差し込み、項目ごとの
違いを層の `id` で引いて上書きした spec** を、単体の `kiri compose` と同じ道で組む。
使い方は [kiri batch](../commands/06-batch.md#切り抜いた商品ごとに-1-枚を組むcompose)。

## 30.1 形

```json
{
  "compose": [
    { "name": "banner", "layout": "layouts/banner.json", "subject": "subject",
      "output": "out/{stem}_banner.jpg", "fail_on": "default" }
  ],
  "items": [
    { "input": "p1.jpg", "output": "out/p1.png",
      "compose": { "banner": { "layers": { "heading": { "lines": ["春の新作"] } } } } },
    { "input": "p2.jpg", "output": "out/p2.png", "compose": { "banner": false } }
  ]
}
```

- ひな形（最上位の `compose[]`）は `name` / `layout` / `output` が必須で、`subject`
  （切り抜きを差し込む画像の層の `id`）と、`kiri compose` のフラグにあたる `profile` /
  `fail_on` / `quality` / `effort` / `background` / `flatten` を書ける
- 項目は `compose.<name>` に `false`（組まない）か `{"layers": {...}, "output": "..."}`
  を書く。`layers` は層の `id` で引いて、書いたキーだけを上書きする（`null` は消す）
- 結果は `results[].compose[]` に、`kiri compose --json` の結果を 1 枚ずつ入れる

## 30.2 決めたこと

- **ひな形は `defaults` ではなく最上位に置いた。** 項目の設定（切り抜きの指定）とは
  別のもので、`defaults` に置くと「項目が丸ごと置き換える」継承の規約に乗る。
  項目ごとに違うのは文字や出力先の一部だけなので、ひな形を名前で引いて差分を書く形にした
- **差分は層の `id` で引く。** 置換子（`{{title}}` のような文字列の埋め込み）は採らなかった。
  layout のどの値にでも書けるぶん、綴り違いの置換子が黙って文字として描かれる。
  `id` で引けば、無い層は `hint` 付きで断れ、書けないキーは compose 自身の検査
  （`SPEC_UNKNOWN_FIELD`）がそのまま断る
- **組むのは単体の `kiri compose` と同じ 1 本である。** `commands::compose::run` から
  読む段だけを外し（`run_spec`）、batch は項目ごとに組み立てた spec を `compose::parse`
  に通して渡す。層の検査も測りも `--fail-on` も食い違わない
- **spec の誤りは 1 枚も切り抜く前に断る。** ひな形の誤りも、項目ごとの上書きの誤りも、
  全項目ぶんを組み立てて `compose::parse` に通すところまで先に済ませる
  （`set` を 1 バイトも読む前に断るのと同じ理由）。字体と素材が読めるかは組むときに
  しか分からないので、そちらは項目ごとの失敗になる
- **書く先の重なりも先に断る**（`SIDE_OUTPUT_CONFLICT`）。`output` に `{stem}` を
  書き忘れると、全項目が同じ 1 枚を上書きし合い、最後の 1 枚だけが残る
- **パスの基準は書いた場所で決まる。** layout の中は layout の場所、項目の上書きに
  書いた `source` / `font.path` と差し込む切り抜きは batch の spec の場所を基準に解き、
  絶対パスで layout へ書き込む
- **組めなかった 1 枚がある項目は失敗に数える。** 頼まれた成果物が揃っていないので
  `succeeded` にも `--manifest` にも入れず、`--state` にも記録しない（次の実行で
  切り抜きからやり直す）。切り抜きの `result` は残し、項目の `error` には最初に
  失敗した 1 枚の `error` を入れる。不合格は、切り抜きか組んだ 1 枚のどれかが触れたら
  項目を `rejected` にする
- **`--dry-run` では組まない**（`status: "planned"`）。差し込む切り抜きがまだ書かれて
  いない。書く先と spec の検査までは本番と同じに通る
- **`--state` は組んだ 1 枚まで含めて記録する。** 指紋には上書き後の layout、
  ひな形の値、差し込んだ切り抜き以外の素材と `font.path` の字体の中身が入る。
  記録の書式の版は上げていない——足したのは任意の `compose` 欄だけで、
  前の版の記録もそのまま読める

## 30.3 やらないこと

- **`--preview` / `--free-regions` / `--size-range` をひな形に書けるようにはしない。**
  どれも 1 枚の構図を決めるための道具で、layout を決める段で単体の `kiri compose` を使う
- **切り抜かずに組むだけの batch は作らない。** 切り抜き済みの素材を並べる用途は、
  単体の `kiri compose` を素材ごとに呼べば足りる。batch の spec は「入力を切り抜く」が
  前提の形で、そこを外すと `input` / `output` の意味が項目ごとに変わる
- **組んだ 1 枚から派生は作らない**（単体の compose と同じ。要るなら `convert` / `resize`）

## 30.4 限界

- **family だけで指した字体（システムの字体）は `--state` の指紋に入らない。** 字体を
  入れ替えても前回の 1 枚を返すので、入れ替えた後は記録を消すか `font.path` で指す
- **字体は 1 枚ごとに開き直す。** 単体の `kiri compose` と同じ道を通すためで、
  同じ字体を全項目で使い回してはいない。数百点で字体を開く時間が目立つようなら、
  開いた字体を項目の間で共有するのが次の手になる
- 組むのは切り抜きの**主の出力**（`output`）だけを差し込む。派生（`derive` / `sizes`）を
  差し込みたい場合は、項目の上書きで `source` を書く（`subject` を外したひな形で）
