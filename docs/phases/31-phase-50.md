# 31. Phase 50: kiri-review の画像処理を kiri 自身で行う（`kiri crop` / `kiri compare`）

節番号は分割前のまま変えていない。どの節がどの文書にあるかは
[実装計画](../implementation-plan.md) の索引で引く。

[kiri-review](../../plugins/kiri-review/README.md)（kiri の出力をペインに出してコメントする mod）は、
ペインの縮小・指摘の拡大・コメントの切り抜き・正解アルファとの差分を、macOS の道具で作っていた。
縮小は Quick Look（`qlmanage`）と `sips`、透過のある画像と回転指定のある画像の切り抜きは
`osascript` の AppKit（JXA）、正解との差分は CoreImage（JXA）である。kiri 本体は Linux でも
動くのに、レビューだけは macOS でしか動かなかった。しかも JXA の 2 本（合わせて 170 行ほど）は
mod の中の文字列で、kiri の試験からは見えない。

この段で、kiri に「見るための画像」を作る 2 つのコマンドを足し、mod の画像処理をそれに置き換えた。
使い方は [crop / compare](../commands/10-crop-compare.md)。

## 31.1 足したもの

- **`kiri crop`** — `--rect x1,y1,x2,y2`（両端を含む。`outputs[].source_rect` と同じ綴り）を切り出し、
  `--width` / `--height` / `--fit` / `--allow-upscale`（`kiri resize` と同じ）で寸法を合わせ、
  `--checker` なら透過を 8px の市松模様の上に重ねる。書き出しは `kiri convert` と同じ
  `OutputOpts` で、結果は `ProcessReport` に `crop` ブロック（`rect` / `source_has_alpha` / `checker`）が付く
- **`kiri compare`** — 出力画像と正解アルファを `--source-rect` / `--content-rect` の写像で重ね、
  欠けと漏れ（正解の商品の面積に対する割合）、`--region` ごとの誤差の太さ（入力画像の px）を返す。
  `-o` で差分の合成画像（PNG）を書く。測り方は JXA のものをそのまま移した
  （アルファを重みに全画素、升はおよそ 32px 角で 2 の冪、太さは升の平均の最大 × 升の一辺）
- schema の `fields` に `crop.*` と compare の 7 項目を足し、`outputs[].*` の `appears_in` に crop を足した。
  `--rect` / `--source-rect` / `--content-rect` / `--region` の読めない値は `INVALID_BBOX`（exit 2）

## 31.2 決めたこと

- **はみ出す矩形は詰めずに断る。** mod は拡大の上で選んだ範囲を元画像の画素へ戻すので、kiri が
  黙って端で切り詰めると、戻した位置が実際の画素とずれる
- **単色の下地は新しいフラグにしない。** `--background` と `--flatten` がもう同じことをする。
  市松模様だけが新しいので `--checker` を足し、`--flatten` とは一緒に使えなくした
- **compare は `ProcessReport` ではない。** 読むのは 2 枚で、書くのは任意の 1 枚である。
  `outputs[]` の形に入れると、測った値の置き場が無い（`LintReport` / `ComposeReport` と同じ事情）
- **向きは kiri が当てる。** sips の寸法は回転前の画素なので、mod は Quick Look の縮小と比べて
  縦横の入れ替わりを推していた。kiri は EXIF の向きを当てて読み、`source` に表示の向きの寸法を
  返すので、推す処理ごと消えた
- **kiri が読めない形式だけ macOS の sips に残した。** HEIC / HEIF / AVIF / TIFF / GIF / BMP は
  kiri が読まない（HEVC のデコーダは pure Rust に無い）。mod はこれらを開くとき、macOS なら
  `sips` で写しを作ってから kiri に渡す（HEIC は回転の指定を残すため JPEG、ほかは PNG）。
  macOS 以外では、変えてから開くよう言って断る
- **クリップボードは画像処理ではないので kiri に入れない。** macOS は `osascript` のまま、
  無ければ PNG にして `wl-copy` か `xclip` を試す
- **mod の版を 0.2.0 に上げた。** PATH の kiri に `crop` / `compare` が要るので、古い kiri と
  組むと画像を開けない

## 31.3 結果

- mod から `qlmanage` と JXA（AppKit / CoreImage）が消えた。`sips` は kiri が読めない形式の
  写しを作るところだけに残り、`osascript` はクリップボードだけに残る
- `kiri compare` は 4000×5700 px の測りだけで約 0.45 秒、合成画像も書いて約 0.6 秒
  （Linux の 4 コア、升の段ごとに並列）。JXA は Mac で 0.3〜0.4 秒だった
- `kiri crop` の縮小（4000×5700 px を 640 px へ、市松模様）は約 0.2 秒、拡大（800 px 角を 640 px へ）は約 0.07 秒
- CLI の統合試験に `tests/cli/crop_compare.rs`（6 件）を足した

## 31.4 残っていること

- **HEIC の回転を Mac で確かめていない。** sips の JPEG 変換が EXIF の向きを残す前提で書いた。
  iPhone の縦撮り HEIC を開いて、縦に出ることを確かめる
- **Windows は扱っていない。** 写しと片付けに `cp` / `rm` / `find` / `mkdir` / `touch` を使っている
