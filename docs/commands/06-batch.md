# kiri batch

> [README](../../README.md) › [コマンド別ドキュメント](README.md) › kiri batch

仕様ファイルに従って複数の画像を一括処理する。**AI エージェントから使う際の本命はこれ。**

```
$ kiri batch spec.json
  out/p1.avif  1000x1000  4.0 KB
! out/p2.avif  1000x1000  4.9 KB
  out/p3.avif  1000x1000  4.2 KB
x broken.jpg  失敗

4 件中 3 件成功、1 件失敗、1 件に警告  (387 ms)
```

```json
{
  "defaults": {
    "canvas": "1000x1000",
    "fill_ratio": 0.85,
    "format": "avif",
    "tolerance": 12
  },
  "items": [
    { "input": "p1.jpg", "output": "out/p1.avif" },
    { "input": "p2.jpg", "output": "out/p2.avif", "tolerance": 6 },
    { "input": "p3.jpg", "output": "out/p3.avif", "bbox": [200, 150, 1100, 1600] }
  ]
}
```

`defaults` は全項目に適用され、項目側の指定が優先される。指定できるキーは `cutout` の
オプションと対応する（`bbox` / `normalized` / `fg_seeds` / `trimap` / `alpha_trimap` / `fg_mask` /
`bg_mask` / `fg_polygons` / `bg_polygons` / `tolerance` / `border` /
`cleanup` / `feather` / `despill` / `refine` / `matting` / `smooth_contour` /
`reclassify` / `background_model` / `segment` / `model_path` / `optimize` / `auto` /
`color_convert` / `edge_threshold` /
`step_tolerance` / `shadow_tolerance` / `shadow` / `shadow_offset` / `shadow_blur` /
`shadow_color` / `shadow_opacity` / `reflect` / `reflect_height` / `reflect_opacity` /
`reflect_gap` / `seal` / `rotate` / `canvas` / `fill_ratio` /
`format` / `quality` / `effort` / `max_bytes` / `background` / `flatten` /
`derive` / `sizes` / `formats` / `naming`）。

最上位に書けるのは `defaults` / `items` と、セット全体を 1 つの基準で揃える
[`set`](#セット内でスケールと余白を揃えるset)、切り抜いた商品ごとに 1 枚を組む
[`compose`](#切り抜いた商品ごとに-1-枚を組むcompose) の 4 つだけである（`set` は
[色と露出](#セット内で色と露出を揃えるsetmatch_color)も揃えられる）。

`trimap` / `alpha_trimap` / `fg_mask` / `bg_mask` は画像のパスで、`input` と同じく
**仕様ファイルの場所**を基準に解決する。`fg_polygons` / `bg_polygons` は `[[x1,y1,x2,y2,...], ...]` で、
1 つの配列が 1 つの多角形になる。

`edge_threshold` は CLI と同じく「書かない」と「`8` と書く」を区別する。書かなければ
背景のテクスチャに応じて自動調整され、書けばその値に従う。

`optimize` を `true` にすると、その項目で探索が走る（[探索を kiri に任せる](05-4-guidance.md#探索を-kiri-に任せる--optimize)）。
**同じ項目に書いた `tolerance` / `bbox` / `background_model` は探索の軸から外れる**
——CLI で明示したときと同じ規約で、spec では「書いたかどうか」がそのまま明示に
あたる。1 件が数秒から十数秒になるので、数百点に一律で付ける値ではない。

**素材が混ざっているなら `auto` を `defaults` に書く**（[警告が出たときだけ任せる](05-4-guidance.md#警告が出たときだけ任せる--auto)）。
既定の切り抜きに致命か品質の警告が出た項目だけが探索と解き直しへ昇格し、きれいに
切れる項目は 1 バイトも変わらない。`auto` は `"optimize": true` / `"edge_repair": "off"`
と併記できない——継承の後で見るので、`defaults` に `auto` を書いた spec で項目が
`"optimize": true` を書くと、その項目は `SPEC_INVALID` で落ちる。項目だけ自分で
指定するときは `"auto": false` を並べて書く。逆に `defaults` が `optimize` /
`edge_repair` を書いている spec の項目で `auto` を使うときは、`"optimize": false` /
`"edge_repair": "auto"` を並べる（`"edge_repair": "auto"` は `auto` がやることと
同じなので、併記してよい）。

`max_bytes` は**数値でも文字列でも書ける**（`"max_bytes": 500000` と `"max_bytes": "500k"` は
同じ意味になる。数値は常にバイト数で、単位を付けたいときだけ文字列にする）。読めない値
——0、小数、単位の綴り違い——はその項目を `INVALID_MAX_BYTES` で落とす。黙って無視すると、
上限が効かないまま数百点が仕上がる。**1 件の失敗で全体は止まらない**ので、その実行の
終了コードは他の失敗と同じ 4 になる（[サイズの上限に収める](03-output.md#サイズの上限に収める--max-bytes)）。

`rotate` は**数値でも文字列でも書ける**（`90` / `"90"` / `"auto"`）。`auto` は
`cutout --rotate auto` と同じで、CLI と同じパーサを通る
（[傾きを測って直す](05-5-finishing.md#傾きを測って直す--rotate-auto)）。読めない値はその項目を
`INVALID_ROTATE` で落とす——黙って 0 度へ落とすと、水平出しを頼んだつもりの項目が
回らないまま数百点に混ざる。**1 件の失敗で全体は止まらない**ので、その実行の
終了コードは他の失敗と同じ 4 になる。

`segment` は `cutout --segment` と同じ 3 値（`off` / `auto` / `isnet`）で、
`model_path` は `trimap` などと同じく仕様ファイルの場所を基準に解決する。
**モデルは全項目で 1 度だけ読み、推論は 1 本ずつ通す**ので、`--jobs` を
上げてもモデルのぶんのメモリは増えない。ただし**時間は並べられない**
（1 件あたり 1.3 秒がそのまま積む）ので、数百点に一律で付ける値ではない。
混ざった素材なら `auto` を `defaults` に書けば、色で解ける画像は素通りする
（[意味の事前知識](05-4-guidance.md#意味の事前知識モデルに何を聞くか)）。

`matting` と `background_model` と `segment` は綴りを検査する。未知の値を既定へ
落とすと、その項目だけ黙って別の設定で処理され、数百点を回した後に仕上がりを
見るまで気づけない。

`derive` / `sizes` / `formats` / `naming` は項目ごとに派生を組む
（[複数のサイズと形式](03-output.md#複数のサイズと形式をまとめて書く--derive)）。`derive` は
`--derive` と同じキーを持つオブジェクトの配列で、値は数値でも文字列でも書ける。

```json
{
  "defaults": { "sizes": [400, 800, 1600], "formats": ["avif", "jpeg"] },
  "items": [
    { "input": "p1.jpg", "output": "out/p1.png" },
    { "input": "p2.jpg", "output": "out/p2.png",
      "derive": [
        { "width": 1600, "format": "jpeg", "quality": 82, "max_bytes": "500k", "role": "hero" },
        { "width": 400, "format": "avif", "role": "thumb" }
      ] }
  ]
}
```

`derive` と `sizes` / `formats` の同時指定は `INVALID_DERIVATION` でその項目を落とす
（CLI と同じ排他）。未知のキーと読めない値も同じ code になる。

`fail_on` は `--fail-on` とまったく同じ書式の文字列で書く
（[合否を exit code で返す](05-6-verify.md#合否を-exit-code-で返す--fail-on)）。読めない値は
`INVALID_FAIL_ON` でその項目を落とす。

```json
{
  "defaults": { "fail_on": "default" },
  "items": [
    { "input": "p1.jpg", "output": "out/p1.png" },
    { "input": "p2.jpg", "output": "out/p2.png", "fail_on": "default,halo_ratio>0.05" }
  ]
}
```

条件に触れた項目は `results[].status` が `"rejected"` になり、`BatchReport` の
`rejected` に数えられる。**`result` は通常どおり入る**（`CutoutReport` が
`compliance` を持つ）。

- **`rejected` はこの版で加わったキーで、`fail_on` を書かない実行でも常に出る**
  （そのときは必ず 0）。`total` / `succeeded` / `failed` と同じく数え上げの一部なので、
  条件を書いたときだけ現れる形にはしていない
- **`succeeded` の定義は変えていない。** 不合格でも処理は成功しており、成果物は
  書かれている。`succeeded` を「書けた件数」として読んでいるなら、それは今も正しい
- 実行全体の終了コードは **1 件でも不合格なら 5**。ただし **`failed > 0` の 4 が
  優先する**——両方あるときに 5 を返すと、成果物が 1 つも無い項目があることが
  番号から消え、「見れば分かる結果」として扱われてしまう
- 人間向けの出力では不合格の行に `R` が付く（警告の `!` とは別の印である）

## セット内でスケールと余白を揃える（`set`）

同じ商品を距離を変えて撮った数枚、あるいは 1 回の撮影で撮った数十点は、
**1 枚ずつ `fill_ratio` を決めても並べたときに揃わない。** 占有率は
「外接矩形がキャンバスの何割か」なので、縦長と横長が混ざると高さがばらつく。
`set` は揃える基準を**セット全体で 1 つ**決める。

```json
{
  "set": { "align": "height", "fill_ratio": 0.85 },
  "defaults": { "canvas": "1000x1000", "format": "jpeg" },
  "items": [
    { "input": "near.jpg", "output": "out/near.jpg" },
    { "input": "far.jpg",  "output": "out/far.jpg" }
  ]
}
```

`set` は**最上位に置く**（`defaults` の隣ではない）。揃える相手は「このセットの
全点」で、1 点だけを見ても決まらないためである。`defaults` に置けば項目側で
上書きできる形になり、「自分だけ別の基準で揃える」という意味を持たない指定が
書けてしまう。

- **`align: "height"`** — 全点の商品の**出力上の高さ**を共通の `T × キャンバス高`
  にする。撮影距離の違いを正規化する側で、縦長と横長が混ざっていても高さが揃う
- **`align: "bbox"`** — 外接矩形を共通の枠 `(T × 幅, T × 高さ)` に長辺基準で
  収める。はみ出さないことを優先する側で、**全点で `fill_ratio` に `T` を書いたのと
  同じ結果**になる

`align` は必須で、綴りを外したら `INVALID_SET` で断る。未知の値を既定へ落とすと、
頼んだのと別の基準でセット全体が揃い、仕上がりを並べて見るまで気づけない。

**`fill_ratio` は省けるのが普通の使い方である。** 省くと `kiri` が全点の
占有率を測り、その**中央値**を目標 `T` にする。「このセットにとって自然な大きさ」を
自分で決めなくてよいのが狙いで、どちらで決まったかは結果の `set.source`
（`"specified"` / `"median"`）が言う。

測るのは切り抜きの前に 1 度だけで、**切り抜きは回さない**（背景の見立てと
一緒に返る主体の外接矩形だけを見る）。増えるのは decode 1 回ぶんである。
`fill_ratio` を書いた実行では**測ること自体を省く**——中央値を採る相手がいない。
読めない画像と主体を検出できない画像は材料から外れ、**1 点も測れなければ
`set` は効かず `SET_NOT_MEASURED`** が出る（そのとき各項目は自分で解決した
`fill_ratio` のまま処理される。個々の失敗は `results[]` が言う）。

```json
"set": { "align": "height", "fill_ratio": 0.3401, "source": "median", "measured": 24, "clamped": 2 }
```

**点ごとに実際に効いた占有率は `set.fill_ratio` ではない。** そちらは
`results[].result.canvas.fill_ratio` が返す——`height` 揃えでは横長の点ほど
大きな占有率を要求するためである。

### 横長の商品は上限で止まる（`SET_SCALE_CLAMPED`）

占有率は 1.0 を超えられない。正方のキャンバスで高さを `T × 高さ` にすると、
横幅は `T × 高さ × (商品の横 / 商品の縦)` を要求するので、**縦横比が `1/T` を
超える横長では必ずキャンバスの幅を越える**（`T = 0.85` なら 1.18:1 から）。

これは異常ではなく物理である。`kiri` は黙って「高さが揃った」ことにせず、
占有率を 1.0 で止めて `SET_SCALE_CLAMPED` を出す。`data` には要求した占有率・
使った 1.0・**実際に得た高さと目標の差**（`height_shortfall`）が入るので、
数 px の不足なのか半分しか無いのかを結果だけで分けられる。止まった件数は
`set.clamped` が数える。

1000x1000 のキャンバスに `T = 0.85` で揃えたときの実測では、縦横比 1.5:1 の商品で
高さが目標より 40px 足りず、2.0:1 で 243px、2.4:1 で 346px 足りない。
`T = 0.7` なら止まり始めるのは 1.43:1 からで、2.4:1 での不足は 196px に縮む。

横長を多く含むセットでは、`canvas` を横長にするか、`fill_ratio` を下げるか、
`align` を `bbox` にする。

### 優先順位

**明示指定 > `set` > `profile` > 既定** の 1 本である。

- `defaults` か項目に `fill_ratio` を書いた spec に `set` を足すと、spec を
  読んだ時点で `INVALID_SET` で断る。どちらを消すかは書いた人にしか決められない
  ので、黙ってどちらかを勝たせない（**成果物は 1 つも書かれない**）
- `profile` の占有率は `set` が上書きする。上書きしたことは
  `PROFILE_OVERRIDDEN` が言い、`data.by` が `"set"` と名乗る
- `set` があるのに `canvas` が（spec からも `profile` からも）取れない項目は
  `INVALID_SET` でその項目が落ちる。`set` はキャンバス上の占有率の話なので、
  canvas 無しでは意味を持たない。**1 件の失敗で全体は止まらない**ので、その
  実行の終了コードは他の失敗と同じ 4 になる

`--jobs` を変えても `T` は 1 ビットも動かない（測った値を並べ替えてから中央を
採るので、順序に依らない）。`--dry-run` でも測りは走る。

## セット内で色と露出を揃える（`set.match_color`）

同じ商品を角度を変えて撮った数枚は、露出や色温度が 1 枚ずつ少し違う。並べると
「同じ商品なのに色が違って見える」。`set.match_color` は**商品の画素だけ**を測り、
基準の 1 枚へ残りを寄せる。

```json
{
  "set": { "match_color": "apply" },
  "defaults": { "format": "png" },
  "items": [
    { "input": "front.jpg", "output": "out/front.png" },
    { "input": "side.jpg",  "output": "out/side.png" },
    { "input": "back.jpg",  "output": "out/back.png" }
  ]
}
```

| キー | 値 | 意味 |
|---|---|---|
| `set.match_color` | `off`（既定） / `measure` / `apply` | `measure` は測って報告するだけで画素を動かさない。`apply` は寄せてよいと判断できた項目だけを寄せる |
| `set.color_reference` | 項目の `input` と同じ綴り / `auto` | 基準にする項目。書かないか `auto` なら **kiri がセットの真ん中の項目を選ぶ**（下の「基準の選び方」） |

`align` と一緒に書いてもよいし、`match_color` だけでもよい（そのときは `canvas` も
要らない）。**書かなければ結果 JSON も出力も 1 バイトも変わらない。**

- **測るのは商品の中まで不透明な画素だけ**である。背景も、縁の半透明の画素も、
  白へ飛んだ画素も黒へ潰れた画素も統計に入れない。背景は「寄せてよいか」の
  裏づけにだけ使う
- **基準は 1 画素も動かさない。** 残りの項目へ掛けるのはチャンネルごとのゲイン
  （線形光）で、ゲインでは消えない階調の違い（トーンカーブ）があるときだけ、指数を
  1 つ足した写像 `gain × v^γ` を掛ける（下の「階調の違い」）。彩度は触らない。
  切り抜いた後、回転とキャンバスの前に掛かる
- `--white-balance auto` / `--exposure auto`（[前処理](05-1-preprocess.md)）とは
  役が違う。あちらは**背景を物差しに 1 枚ずつ**絶対的に正し、こちらは**商品どうしを
  相対的に**揃える。両方書けば、正規化した後の画素を測って揃える

### 基準の選び方

`set.color_reference` を書かなければ、kiri が基準を選ぶ。**ほかの項目を最も多く寄せられ、
ほかの項目との色差の和が最も小さい 1 点**——セットの真ん中にいる項目である。色違いの
1 枚や、露出の外れた 1 枚が先頭にあっても、それを基準に全点を見送ったり、全点を
その 1 枚へ引き寄せたりしない。

- 選ぶための測定は**切り抜かずに**行う（全点を読み込んで背景を推定し、背景から遠い
  画素を商品と見なして測る）。切り抜きは 1 度しか回らない。選んだ基準は本番の
  切り抜きの後で測り直す
- 全点が互いに色違いで、どの候補にも寄せられる項目が無いセットは、先頭を基準にする
  （`reference_source: "first"`）
- 先頭を基準にしたいなら、先頭の input を名指しする

### 階調の違い

露出と色温度の違いはチャンネルごとのゲインで消えるが、**階調（コントラスト、
トーンカーブ）の違いは明るさによって要る倍率が変わる**ので消えない。ゲインが
背景と食い違うか残差を残すとき、指数を足した写像 `v' = gain × v^γ`（線形光、γ は
0.8〜1.25）が背景とも合い、残差を半分以下にするなら、そちらを当てる。当てた指数は
`gamma` が返す（ゲインだけなら 1）。色違い・濃淡違いの商品は、この写像でも背景と
食い違うので寄せない。測定は [Phase 41](../phases/22-phase-41.md) にある。

### 寄せない条件（`MATCH_COLOR_SKIPPED`）

**誤って揃えるより、揃えない。** 色違いの商品（赤と青、濃紺と紺）を同じ色へ
塗り替えるのは、ばらついたまま出すより悪い。次のどれかに当たった項目は
1 画素も動かさず、`MATCH_COLOR_SKIPPED` が `data.reason` で理由を言う。

| `reason` | 何が起きたか | 次の一手 |
|---|---|---|
| `gain_out_of_range` | 要る補正が露出 ±1.25 段、色かぶり 1.75 倍を超える | 色違いならセット（spec）を分ける。同じ商品なら撮り直す |
| `background_disagrees` | 商品が求める補正と、背景が求める補正が食い違う（log2 で 0.07 超。階調の写像でも合わない）。色違い・濃淡違い・見えている面の違い | 同上。同じ商品なら `set.color_reference` で基準を選び直す |
| `background_unusable` | 背景が白く飛んでいる（253 以上）か暗すぎて、撮影条件の違いを裏づけられない | 背景を飛ばさずに撮った素材を使う |
| `poor_fit` | ゲインを掛けても色差が減らない | 照明の質が違う。撮り直す |
| `would_clip` | 寄せた後に白へ飛んでいる画素が、基準の飛びを 2% 超える | 明るいほうを基準にしない（`set.color_reference`） |
| `no_material` | 商品の標本が足りない | 切り抜きを直す |

**背景の裏づけが要るのは、商品の画素だけでは分けられないからである。** 露出が
半段違う同じ商品と、半段ぶん濃い色違いは、商品の画素では同じ形の差になる。
違うのは背景で、撮影条件が変わったなら背景も同じだけ動いている。そのため
**同じ背景の前で撮ったセットにしか効かない**（白く飛ばした背景では補正しない）。
しきい値と測定は [Phase 39](../phases/20-phase-39.md) にある。

### 結果

セットの集計は `set.match_color`、項目ごとの値は `results[].result.match_color` が返す。

```json
"set": {
  "match_color": {
    "mode": "apply", "reference": "set/remote_red_a.png",
    "reference_source": "auto",
    "reference_selection": { "compatible": 3, "measured": 8 },
    "measured": 7, "applied": 3, "skipped": 4, "mismatched": 3,
    "delta_e_before": { "max": 31.6, "mean": 9.47 },
    "delta_e_after":  { "max": 31.6, "mean": 6.63 }
  }
}
```

```json
"match_color": {
  "role": "item", "reference": "set/remote_red_a.png",
  "status": "applied", "reason": null,
  "delta_e_before": 4.47, "delta_e_after": 0.04,
  "gain": [0.9119, 1.002, 1.1357], "gamma": 1.0, "exposure_stops": -0.0728,
  "estimate": { "gain": [0.9119, 1.002, 1.1357], "gamma": 1.0, "exposure_stops": -0.0728,
                "cast": 1.2454, "residual_before": 4.02, "residual": 0.11,
                "background_disagreement": 0.0083,
                "tone": { "gamma": 0.9973, "gain": [0.9076, 0.989, 1.1252], "residual": 0.09,
                          "background_disagreement": 0.0126, "chosen": false } },
  "clipped_ratio": 0.0, "source_clipped_ratio": 0.0163,
  "shift": { "mean": 3.88, "p95": 6.0, "max": 28.38 }
}
```

- `delta_e_before` / `delta_e_after` は基準との色差（商品の平均色どうしの ΔE76）で、
  `after` は**書き出す画素で測り直した値**である。`status` は `reference` /
  `applied` / `no_change`（差が 1.0 未満で直すものが無い） / `skipped` /
  `measured` / `not_measured`
- `estimate` は当てたかどうかに関わらず出るので、見送られた理由を数で確かめられる。
  `estimate.tone` は階調の写像で突き合わせた結果で、`chosen` が `true` なら
  `estimate` のほかの数もその写像のもの
- `reference_source` は基準の出所（`specified` / `auto` / `first`）。`reference_selection`
  は自動で選んだときの見込み（選んだ項目へ寄せられると見込んだ項目の数と、測れた数）で、
  切り抜かずに測った値で数えたもの
- `shift` は商品の画素が**読み込んだ画像から出力までに**どれだけ動いたか（画素ごとの
  ΔE76）。切り抜き（縁の色抜き）と色合わせの両方を含むので、基準でも 0 とは限らない
- 色差が 2.0 を超えたまま残った項目には `SET_COLOR_MISMATCH` が出る（`measure` の
  項目と、`apply` でも寄せなかった項目）。門にするなら `fail_on` へ
  `match_color_delta_e>2` を書く
- 基準の項目が失敗したか測れなければ、色は測りも揃えもせず、実行全体に
  `SET_COLOR_NOT_MEASURED` が 1 つ出る（残りの項目は普通に処理する）
- 基準を先に 1 枚処理し、残りを並列に回す（自動で選ぶときは、その前に全点を
  切り抜かずに測る）。`--jobs` にもスレッド数にも結果は依らない

**マニフェストは実行全体で 1 つ**なので、spec のキーではなく `kiri batch --manifest`
で渡す。数百点が同じパスへ順に書けば、最後の 1 件だけが残る目録になってしまう。

| オプション | 既定値 | 説明 |
|---|---|---|
| `--base-dir DIR` | 仕様ファイルの場所 | 相対パスの基準ディレクトリ |
| `--jobs N` | CPU数 | 同時に処理する画像の枚数。スレッド数ではない |
| `--manifest PATH` | — | 書いたものを列挙する JSON。成功した項目だけが載る |
| `--force` | | 全項目で上書きを許可する |
| `--dry-run` | | 1 件も書き出さずに全項目の結果だけ返す |

**1件の失敗で全体を止めない。** 数百点を回すバッチでは、失敗を報告しつつ残りを処理し
切るほうが有用なため。失敗があった場合は終了コード 4 で知らせ、詳細は `results[]` に入る。
結果の並びは仕様ファイルの順序を保つ（並列実行でも）。

**仕様の誤りは黙って無視しない。** 綴り違いのキーがあればエラーにして候補を示す。
無視すると「指定したはずの設定が効いていない」という最も気づきにくい失敗を生むため。

```
$ kiri batch spec.json --json
{
  "error": {
    "code": "SPEC_UNKNOWN_FIELD",
    "message": "items[0] に未知のキー 'tolerence' があります",
    "hint": "'tolerance' の綴り違いではありませんか"
  }
}
```

## 途中から再開する・変えた項目だけ流し直す（`--state`）

`--state` に記録のファイルを渡すと、**入力と設定が前回から変わっていない項目を飛ばす。**
数百点の途中で止まった実行も、同じコマンドを流し直せば続きから処理する。

```
$ kiri batch spec.json --state run.state
  out/p1.avif  1000x1000  4.0 KB
  ...
（300 件目で止まる）

$ kiri batch spec.json --state run.state
= out/p1.avif  1000x1000  4.0 KB  (前回のまま)
  ...
  out/p301.avif  1000x1000  4.4 KB

500 件中 500 件成功、0 件失敗、0 件不合格、3 件に警告、300 件は前回のまま  (41203 ms)
```

記録は項目を書き終えるたびに 1 行足される（JSON Lines）。止まった瞬間に書きかけだった
項目は記録に無いので、次の実行でやり直しになる。失敗した項目も記録しないので、
素材や設定を直して流し直せば、**失敗した項目と直した項目だけ**が処理される。

**飛ばす条件**は、次の全部が前回と同じで、前回書いたファイルが同じ大きさで全部残っていること。

| 見るもの | 備考 |
|---|---|
| 入力画像の中身 | 更新時刻は見ない。複製や展開で時刻だけ動いた素材は飛ばす |
| `trimap` / `alpha_trimap` / `fg_mask` / `bg_mask` / `model_path` の中身 | 指示として読む画像とモデルも入力である |
| `defaults` を重ねた後の項目の設定 | `defaults` を変えれば、それを継ぐ項目は全部やり直し |
| 出力先のパス | |
| kiri の版 | 版を上げたら全部やり直す（切り抜きの中身が変わりうる） |
| `set` の目標（`align` と占有率） | 下の「セットとの関係」 |
| `set.match_color` の基準 | 同上 |

飛ばした項目は `results[]` に**前回の結果**をそのまま返し、`skipped: true` を添える。
`status` は前回のもの（`ok` か `rejected`）で、`succeeded` / `rejected` / `with_warnings` も
飛ばした項目を前回の結果で数える——数え上げは「この実行で何をしたか」ではなく
「セットが今どうなっているか」を言う。飛ばした件数は最上位の `skipped` にある
（`--state` を渡さない実行では常に 0 で、項目に `skipped` のキーは現れない）。
`--manifest` には飛ばした項目も載る。

**上書きの規約。** 前回この記録の下で書き終えた出力先は、`--force` が無くても上書きする
（設定を変えた項目を流し直すたびに `--force` を要ると、変えていない項目の保護まで外す
ことになる）。記録に無い既存のファイルは、これまでどおり `--force` が無ければ
`OUTPUT_EXISTS` で断る。

**記録そのもの。**

- 無ければ作る。記録でないファイル（spec など）を渡すと、1 件も処理する前に
  `STATE_INVALID`（exit 3）で断る。置き場所に書けなければ `STATE_WRITE_FAILED`（exit 1）
- 実行の途中で書き足せなくなったら、処理は続けて `STATE_NOT_SAVED` を実行全体の警告で言う。
  成果物は正しい。記録に無い項目が次にやり直しになるだけである
- 開くときに 1 出力 1 行へ詰め直すので、何度流しても項目数ぶんの行に収まる。
  1 項目あたり 2KB 前後（結果 JSON を持つため）
- `--dry-run` は記録を読んで飛ばす項目を答えるが、記録には書かない
- `--manifest` と同じパスは `SIDE_OUTPUT_CONFLICT` で断る

**画像は名前を付け替えて書く。** この版から、kiri はどのコマンドでも出力を同じ
ディレクトリの一時ファイル（`.名前.kiri-番号.tmp`）へ書いてから出力先の名前へ付け替える。
途中で止まっても、出力先の名前で先頭だけの壊れた画像が残ることはない（一時ファイルが
残ることはある）。

### セットとの関係

`set` で揃えるセットは、**揃えの基準が変われば全点をやり直す。**
古い基準で書いた項目を飛ばすと、揃えたはずのセットに 2 つの基準が混ざるためである。

- **`set.align`。** 目標の占有率 T が指紋に入る。`set.fill_ratio` を書いていれば T は
  動かないので、1 枚を差し替えてもやり直しはその 1 枚だけ。書いていなければ T は
  測った中央値で、差し替えた 1 枚で中央値が動けば全点がやり直しになる
  （動かなければその 1 枚だけ）。**差し替えが多いカタログでは `set.fill_ratio` を書く**
- **`set.match_color`。** 基準の項目の指紋が他の全点の指紋に入る。基準を差し替えれば
  全点、基準以外を差し替えればその項目だけ。基準を自動で選ぶ spec では、差し替えた 1 枚で
  選ばれる基準が変わることもあり、そのときは全点になる
- **pass 1（寸法を測る段）と基準の自動選択で測った値は記録に残し、前回と同じ入力と
  設定の項目は画像を読まずにそこから決め直す。** 測り直すのは、入力か設定を変えた項目
  だけである。全点が前回のままなら、`set` のある spec の流し直しも画像を 1 枚も読まない
- 基準を飛ばした実行でも、処理する項目が残っていれば基準の署名が要る。署名は基準を
  切り抜いたときに記録へ残してあるので、切り抜き直さない（記録に無ければ、書き出さずに
  1 度切り抜いて取り直し、記録へ書き足す）
- 測った値の分だけ記録は太る。色を揃える spec では 1 項目およそ 10KB（基準の候補を
  選ぶための色の見立て。大きさを揃えるだけなら 1 項目 100 バイトほど）。`set` の無い
  spec の記録は変わらない

### 測った値

2000×2000 の JPEG 60 点、`canvas` 1000×1000 の PNG、4 コアの Xeon。

| 実行 | 時間 |
|---|---:|
| 初回（記録なし） | 10.6 秒 |
| 同じ spec を流し直す（60 点を飛ばす） | 0.0 秒 |
| 1 点の入力を差し替えて流し直す | 0.3 秒 |
| 5 秒で `kill -9` した後に流し直す（27 点を飛ばし、33 点を処理） | 5.5 秒 |
| `set`（`align: bbox` + `match_color: apply`）初回 | 12.7 秒 |
| 同じ `set` の spec を流し直す | 0.03 秒（記録に測った値を持たせる前は 2.1 秒） |
| 基準でない 1 点を差し替える（中央値は動かず、59 点を飛ばす） | 0.5 秒（同じく 2.8 秒） |

`set` の 2 行は Phase 52 で測り直した値で、素材は同じ形の合成（2000×2000 の JPEG
60 点）だが、画像そのものは上の行と別である。

## 切り抜いた商品ごとに 1 枚を組む（`compose`）

バナーや見出し画像を商品の数だけ作るなら、最上位の `compose` にひな形を書く。
**項目を切り抜き終えたその場で、切り抜いた出力を商品の層へ差し込んだ 1 枚を
[`kiri compose`](08-compose.md) と同じ道で組む。** 1 枚ずつ `kiri compose` を呼び、
そのたびに layout をコピーして素材のパスと文字を書き換える必要が無くなる。

```json
{
  "defaults": { "canvas": "1000x1000", "format": "png" },
  "compose": [
    { "name": "banner", "layout": "layouts/banner.json", "subject": "subject",
      "output": "out/{stem}_banner.jpg", "fail_on": "default" }
  ],
  "items": [
    { "input": "p1.jpg", "output": "out/p1.png",
      "compose": { "banner": { "layers": { "heading": { "lines": ["春の新作", "リネンシャツ"] } } } } },
    { "input": "p2.jpg", "output": "out/p2.png",
      "compose": { "banner": { "layers": { "heading": { "lines": ["定番", "コットンパンツ"] } } } } },
    { "input": "p3.jpg", "output": "out/p3.png", "compose": { "banner": false } }
  ]
}
```

```
$ kiri batch spec.json
  out/p1.png  1000x1000  412.0 KB
  out/p1_banner.jpg  1280x670  98.1 KB  (compose banner)
  out/p2.png  1000x1000  388.3 KB
  out/p2_banner.jpg  1280x670  95.7 KB  (compose banner)
  out/p3.png  1000x1000  401.9 KB
```

`layout` は普通の compose の spec である。**その中の素材とフォントのパスは、
今までどおり layout の場所を基準に解く。** `subject` に名指した画像の層は `source` を
書かなくてよい（書いても項目ごとに切り抜きの出力へ差し替わる）。

### ひな形（最上位の `compose[]`）

| キー | 必須 | 意味 |
|---|---|---|
| `name` | ○ | `items[].compose` が引く名前。spec の中で重ねられない |
| `layout` | ○ | compose の spec。`input` と同じく仕様ファイルの場所を基準に解く |
| `output` | ○ | 書く先。`{stem}`（項目の `output` の stem）と `{name}` を置換する |
| `subject` | | 切り抜きの出力を `source` に差し込む画像の層の `id`。省けば何も差し込まない |
| `profile` | | `kiri compose --profile` と同じ（`note`）。cutout の `profile` とは別の表 |
| `fail_on` | | `kiri compose --fail-on` と同じ書式。cutout の `fail_on` とは指標が別 |
| `quality` / `effort` / `background` / `flatten` | | `kiri compose` の同名のフラグと同じ |

ひな形は何本でも並べられ、全項目について全部を組む（`{name}` を `output` に入れれば、
ひな形ごとに別の名前になる）。

### 項目ごとの違い（`items[].compose`）

鍵はひな形の `name` で、値は次のどちらか。書かなければひな形のまま組む。

- `false`——この項目では組まない
- `{"layers": {...}, "output": "..."}`——どちらも省ける

`layers` は**層の `id` で引いて、書いたキーだけを上書きする**（文字の `lines` や
`size`、図形の `color`、画像の `rect` など、その層に書けるキーなら何でも）。`null` を
書けばキーを消す（layout の既定に戻す）。`output` はひな形の `output` より強い。

- 上書きに書いた `source` と `font.path` は、**batch の spec の場所**を基準に解く
  （`input` と同じ）。layout の場所ではない
- `id` と `type` は書き換えられない。`subject` の層の `source` も書けない
  （その項目の切り抜きが入る場所である）
- 層の検査は単体の `kiri compose` と同じ関門を通る。書けないキーは
  `SPEC_UNKNOWN_FIELD`、値の誤りは `SPEC_INVALID`

### 1 枚も切り抜く前に断るもの

ひな形と項目ごとの上書きは、**全項目ぶんを組み立てて検査するところまで、1 枚も
切り抜く前に済ませる。** 項目を処理しながら見つけると、同じ 1 つの誤りが項目数ぶんの
失敗になって返り、しかも切り抜きの時間を払った後になる。どれも exit 3（`SPEC_*`）か
exit 2 で、何も書かない。

| 誤り | code |
|---|---|
| 無い層の `id` を引いた・`subject` が無い層か画像でない層・`id` / `type` を書き換えた | `SPEC_INVALID` |
| 無いひな形の名前・ひな形や上書きに書けないキー・層に書けないキー | `SPEC_UNKNOWN_FIELD` |
| `layout` が読めない / JSON でない | `SPEC_UNREADABLE` / `SPEC_INVALID_JSON` |
| `output` に `{stem}` / `{name}` 以外の置換子 | `SPEC_INVALID` |
| 書く先が他の 1 枚か、どれかの項目の `output` と重なる | `SIDE_OUTPUT_CONFLICT` |
| 書く先の拡張子から形式が分からない | `UNKNOWN_OUTPUT_FORMAT` |
| `profile` / `fail_on` / `quality` / `effort` / `background` の値 | `UNKNOWN_PROFILE` / `INVALID_FAIL_ON` / `INVALID_QUALITY` / `INVALID_EFFORT` / `INVALID_COLOR` |
| 最上位の `compose` が無いのに項目が `compose` を書いた | `SPEC_INVALID` |

**字体が見つかるかと素材が読めるかは、組むときにしか分からない**ので、項目ごとの
失敗になる（`FONT_NOT_FOUND` など）。

### 結果

項目ごとに `results[].compose[]` が付く。並びはひな形の並びで、`false` で組まなかった
ひな形は載らない。**spec に `compose` が無い実行と、切り抜きに失敗した項目では
キーごと現れない。**

```json
"compose": [
  { "name": "banner", "output": "out/p1_banner.jpg", "status": "ok",
    "result": { "schema_version": 2, "spec": "layouts/banner.json", "canvas": { ... },
                "output": { "path": "out/p1_banner.jpg", ... }, "layers": [ ... ], ... } }
]
```

| `status` | 意味 |
|---|---|
| `ok` | 組んで書いた。`result` は `kiri compose --json` の結果そのもの |
| `rejected` | 組んで書いたが、ひな形の `fail_on` に触れた（`result.compliance` が言う） |
| `error` | 組めなかった。`error` が理由を言う。書いていない |
| `planned` | `--dry-run`。組まず、書く先だけを返す（差し込む切り抜きがまだ書かれていないため） |

**項目の `status` は、組んだ 1 枚まで含めた項目全体の結果である。**

- 組めなかった 1 枚が 1 つでもあれば、項目は `error` になり `failed` に数える。
  切り抜きの `result` は残し、項目の `error` には最初に失敗した 1 枚の `error` が入る。
  頼まれた成果物が揃っていないので `succeeded` には数えず、`--manifest` にも載せない
- 失敗が無く、切り抜きか組んだ 1 枚のどれかが不合格なら `rejected`（exit 5）
- `with_warnings` は、組んだ 1 枚の警告も数える

テキスト出力では、組んだ 1 枚が切り抜きの行の後に `(compose <name>)` を添えて並ぶ。
印（`R` / `!` / `x`）は組んだ 1 枚ごとに付く。

### `--state` との関係

組んだ 1 枚も項目の一部として記録し、飛ばした項目は前回の `compose` をそのまま返す。
指紋には次が加わり、どれかが動けばその項目を**切り抜きから**やり直す。

- 上書きを当てた後の layout（layout のファイルを書き換えた・上書きを変えた）
- ひな形の `name` / `output` / `profile` / `fail_on` / `quality` / `effort` / `background` / `flatten`
- 差し込んだ切り抜き以外の素材と、`font.path` で指した字体のファイルの中身

**family だけで指した字体（システムの字体）は見ない。** 字体を入れ替えても飛ばすので、
入れ替えた後は記録を消すか、`font.path` でファイルを指す。組んだ 1 枚が消えていれば、
その項目はやり直しになる。

### 組まないもの

- `kiri compose` の `--preview` / `--free-regions` / `--size-range` はひな形に書けない。
  どれも 1 枚の構図を決めるための道具で、数百点に一律で付けるものではない。
  layout を決める段で `kiri compose` を直接使う
- 組んだ 1 枚から派生（`derive` / `sizes`）は作らない。単体の compose と同じく、
  要るなら `kiri convert` / `kiri resize` へ渡す
- 切り抜かずに組むだけの batch は無い。切り抜き済みの素材を並べるなら、
  `kiri compose` を素材ごとに呼ぶ

## AIエージェントからの使い方

想定している流れはこう。

0. `kiri schema --json` で呼び方と code の意味を引く（初回のみ）
1. AI が対象画像を `kiri info` で確認し、仕様 JSON を書き出す。
   `uniformity` が低い画像では `subject.confidence` を見て、`high` なら
   `subject.normalized_bbox` をその項目の `bbox` に入れる
2. `kiri batch spec.json --json` で一括処理する
3. 結果の `failed` / `rejected` / `with_warnings` と各項目の
   `mask.foreground_ratio` を検証する。`fail_on` を書いておけば、**終了コードだけで
   「見るべき件があるか」が分かる**（4 なら失敗、5 なら不合格）。
   **`with_warnings` とテキスト出力の `!` 印は、素材の出来の警告（`SOURCE_BLURRY` /
   `SOURCE_LOW_EFFECTIVE_RESOLUTION` / `SOURCE_JPEG_BLOCKING` / `OUTPUT_UPSCALED`）でも
   数える**——切り方に問題が無くても、素材がぼけていれば数が増える。切り方の警告と
   分けたいときは各項目の `warnings[].code` で仕分ける（終了コードは変わらない。
   素材の出来は `fail_on` に明示したときだけ合否に入る）
4. 失敗した項目だけ `tolerance` や `bbox` を調整して再実行する。
   **探索は `--dry-run` で回す**（成功している他の項目の成果物を壊さないため）。
   **最初から `--state` を付けておく**と、spec を直して同じコマンドを流すだけで、
   直した項目と失敗した項目だけが処理される（[`--state`](#途中から再開する変えた項目だけ流し直す--state)）
5. それでも直らない項目は `kiri cutout --preview` で画像を見て判断する。
   数値ノブで動かないなら**空間で教える**——`fg_polygons` / `bg_polygons` /
   `trimap` は spec からも渡せる

`batch` は既定でプレビューを書き出さない。数百点を回す通常の経路では JSON だけで
完結すべきで、全件で画像を吐けば無駄な I/O になるためである。プレビューは
**救済フェーズの道具**として `cutout` 側にある。

全件の座標を AI が出す必要はない。単色背景では自動判定が成立するため、AI の仕事は
「結果を見て、うまくいかなかった数枚を救済する」ことに絞られる。
