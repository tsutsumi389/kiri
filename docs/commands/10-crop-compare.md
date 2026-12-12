# crop / compare

> [README](../../README.md) › [コマンド別ドキュメント](README.md) › crop / compare

切り抜きの出来を**人が目で確かめる**ための 2 つ。[kiri-review](../../plugins/kiri-review/README.md)
（kiri の出力をペインに出してコメントする mod）が、縮小・拡大・正解との差分をこれで作る。
OS の道具（macOS の `sips` / Quick Look / AppKit）に頼らないので、kiri が動く所なら
どこでも同じ画像になる。

## kiri crop

矩形を切り出し、必要なら寸法を合わせて書く。`--rect` を省けば画像全体。

```
$ kiri crop out.png --rect 370,255,629,599 --width 482 --height 640 --fit exact \
    --allow-upscale --checker -o zoom.jpg --json
```

| オプション | 既定値 | 説明 |
|---|---|---|
| `--rect X1,Y1,X2,Y2` | 画像全体 | 切り出す矩形。画素、**両端を含む**（`outputs[].source_rect` と同じ綴り）。EXIF の向きを適用した後の座標。画像からはみ出す矩形は詰めずに `INVALID_BBOX` で断る |
| `--width` / `--height` | — | 切り出した後の寸法。当てはめ方は `kiri resize` と同じ |
| `--fit` | `contain` | `contain` / `cover` / `exact` |
| `--allow-upscale` | | 切り出した範囲より大きくすることを許す（小さな範囲を拡大して見るとき） |
| `--checker` | | 透過を 8px の市松模様（白と薄い灰色）の上に重ね、不透明にする。`--flatten` とは一緒に使えない |

ほかに `kiri convert` と同じ書き出しのオプション（`--format` / `--quality` / `--background` /
`--flatten` / `--force` / `--dry-run` など、[出力の共通事項](03-output.md)）を受ける。透過を
単色の上に重ねるなら `--background '#ff00c8' --flatten`。

**はみ出しを詰めないのは、返した矩形を元の座標へ戻して使うからである。** 拡大の上で
選んだ範囲を元画像の画素へ戻すとき、kiri が黙って端で切り詰めていると、戻した位置が
実際の画素とずれる。

結果は `kiri convert` と同じ形に、`crop` のブロックが付く。

| キー | 意味 |
|---|---|
| `crop.rect` | 切り出した入力の矩形 `[x1, y1, x2, y2]`（両端を含む） |
| `crop.source_has_alpha` | 入力に不透明でない画素が 1 つでもあったか（`info` の `has_alpha` と同じ） |
| `crop.checker` | 市松模様の上に重ねたか |

入力の寸法は `source`（表示の向き）、書いた画像の寸法は `outputs[]` が言う。

## kiri compare

切り抜きの結果を正解アルファと突き合わせ、**欠け**（正解では商品なのに出力に無い）と
**漏れ**（正解では背景なのに出力にある）を測る。

```
$ kiri compare canvas.png --truth in.alpha.png \
    --source-rect 82,2073,4177,3398 --content-rect 75,362,924,636 \
    --region 206,363,441,377 -o diff.png --json
```

| オプション | 説明 |
|---|---|
| `--truth PATH` | 正解アルファ。入力画像と同じ寸法のグレースケールで、255 = 商品 |
| `--source-rect` | 正解（入力画像）のうち出力に写った矩形。cutout の結果の `outputs[].source_rect` をそのまま渡す |
| `--content-rect` | `source_rect` が写った出力の矩形。`outputs[].content_rect` をそのまま渡す |
| `--region X1,Y1,X2,Y2` | 誤差の太さを測る範囲（出力画像の画素、両端を含む）。何度でも渡せる |
| `-o PATH` | 差分の合成画像（PNG）。市松模様の上に出力を薄く敷き、欠けを赤、漏れを青で重ねる。省けば測るだけ |
| `--force` | `-o` の書き出し先が既にあれば上書きする |

正解は `source_rect` の範囲を `content_rect` へ拡縮して出力の上に置き、その外は背景と
みなす。`--rotate` で回した出力は `source_rect` を持たないので比べられない。

| キー | 意味 |
|---|---|
| `missing` / `leak` | 欠けと漏れ。正解の商品の面積に対する割合 |
| `truth_area` | 正解の商品が出力画像に占める割合 |
| `cell_px` | 太さを測った升の一辺（入力画像の px、およそ 32） |
| `regions[]` | `--region` ごとの `missing_px` / `leak_px`（入力画像の px）。画像の外の範囲は null |
| `output` | 合成画像を書いた先。書かなければ null |

**割合はアルファを重みに全画素を数える。** 縁の半透明も入るので、縁の帯を除いて
二値で数えるベンチ（`tests/common/mod.rs` の `measure_regions`）より大きめに出る。

**太さは升の平均の最大である。** 誤差を出力画像の升（入力画像でおよそ 32px 角）ごとに
平均し、範囲に掛かる升のうち最大の「平均 × 升の一辺」を入力画像の px で返す。輪郭が
まっすぐ升を横切っていれば、それがずれの幅になる。面積の割合と違って範囲の広さで
薄まらず、升の一辺で頭打ちになる。kiri-review は、指摘（`HALO_REMAINS` など）の
範囲ごとにこれを測り、当たりか外れかの見立てに使う。
