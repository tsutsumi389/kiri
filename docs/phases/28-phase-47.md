# 28. Phase 47: 依存の基準を CI で機械に守らせる

節番号は分割前のまま変えていない。どの節がどの文書にあるかは
[実装計画](../implementation-plan.md) の索引で引く。

Cargo.toml は依存について基準を立てている。**C 依存を持ち込まない**（`cargo tree -e normal`
に `*-sys` が現れない）、**素性の知れたものだけを引く**。ところがこれを守っていたのは
依存を足す人の目だけで、CI は何も見ていなかった。依存の側で起きること——保守の終了、
脆弱性の公表、推移的に入ってくるライセンス——は、kiri のコードを 1 行も変えなくても
起きる。

この段で、その基準を CI に見させるようにした。入れてみると**既に 1 件当たっていた**
（28.2）。

## 28.1 見るもの

`.github/workflows/deps.yml` に 2 つのジョブを置いた。

| ジョブ | 見るもの | 設定 |
|---|---|---|
| `cargo-deny` | RustSec の勧告（脆弱性・保守終了・取り下げ）、ライセンス、版指定のワイルドカード、取得元 | `deny.toml` |
| `no C dependencies` | normal の依存の木に、許していない `*-sys` が無いこと | ワークフローに直書き |

決めたこと:

- **ci.yml と分けて、週 1 回の定期実行を足す。** 勧告は kiri の側が何も変えなくても
  後から出る。push と PR だけで回すと、手の止まっている間に出た勧告に次の PR まで
  気づけない。定期実行を ci.yml に足すと切り抜きの検査まで毎週回るので、別の
  ワークフローにした
- **サードパーティの action を使わない。** ci.yml と同じ理由で、cargo-deny は
  `cargo install --locked --version 0.22.3` で建てる。建てるのに 1 分半かかるので、
  建てたバイナリだけを版を鍵にしてキャッシュに載せる。勧告のデータベースは載せない
  （古い勧告で通ってしまう）
- **見る target を 5 つに絞る**（x86_64 / aarch64 の Linux と macOS、x86_64 の Windows）。
  絞らないと `cfg(fuzzing)` や wasm 向けの依存まで木に入り、rav1e が fuzzing のときだけ
  引く `libfuzzer-sys`（C++ の libFuzzer を建てる）を「引いている」ことになる。
  実際にはどの target でも建たない
- **feature は全部を有効にして見る。** `segment` は既定で無効だが、有効にして配る
  ことはありうる。`*-sys` の検査は既定と全部の両方で回す
- **`*-sys` の検査は cargo-deny ではなく `cargo tree` で行う。** cargo-deny の禁止
  リストはクレート名にワイルドカードを書けないので、「`-sys` で終わるもの全部」を
  言えない。ビルドスクリプトを持つクレートを許可リストで縛る道も試したが、今の木で
  31 個あり（serde・libc・proc-macro2 など）、C と関係の無いものばかりなので見送った

## 28.2 既に当たっていたもの: ttf-parser の保守終了

cargo-deny を初めて回すと、勧告で 1 件落ちた。

- RustSec 2026-0192（unmaintained）: 作者が `ttf-parser` の保守を終えると告げた。
  代わりに挙がっているのは `skrifa`（Google Fonts の fontations）

`ttf-parser` は kiri が直接引いていた。`compose` で、字体がその文字のグリフを
持つか（`FONT_GLYPHS_MISSING`）、ascent の比（1 行目の天を枠の上端へ合わせる）、
可変フォントの wght 軸の範囲（`FONT_WEIGHT_UNAVAILABLE`）を読むためである。

**勧告を黙らせずに `skrifa` へ差し替えた。** 理由は 3 つある。

1. **木に新しく入るものが無い。** resvg 0.48 の usvg が `skrifa` 0.44 を既に引いて
   いた（usvg 自身がもう `ttf-parser` から移っている）。差し替えで `ttf-parser` が
   木から 1 つ消え、足したものは無い
2. MSRV は 1.85 で kiri と同じ、`-sys` も無い。既定の feature を切って `std` だけに
   すれば、usvg が有効にしているものと同じになる
3. 描くのは usvg なので、**グリフの有無を描く側と同じ部品で見る**ことになる

挙動が変わっていないことは、差し替える前に両方を並べて確かめた。手元（Linux）の
システムの字体 111 face で、ascent・units per em・wght 軸の範囲、U+0020〜U+30FF の
各文字のグリフの有無を比べ、**食い違いは 0** だった。

`skrifa` の ascent は、hhea の ascender が 0 のときに OS/2 へ落ちる条件が
「ascender と descender が両方 0」で、`ttf-parser` の「ascender が 0」より狭い。
hhea の ascender だけが 0 で descender が 0 でない字体は壊れた字体で、手元には
無かった。その場合は ascent の比が 0 になり、1 行目が少し上へ寄る。

## 28.3 ライセンス

許すのは寛容型だけで、実際に要るものだけを並べた: MIT、Apache-2.0、BSD-2-Clause、
BSD-3-Clause、Zlib、Unicode-3.0。`OR` で選べるもの（`r-efi` の LGPL など）は、許した
側を選んで通る。

**MPL-2.0 だけはクレートを名指しして許した**（`dyn-eq`。tract-core が引き、`segment`
のときだけ木に入る）。ファイル単位の弱いコピーレフトで、改変せずに使うかぎり kiri
の側に義務は生じない。ただし MPL-2.0 を全体で許すと、次に入ってくる MPL の
クレートが検討されずに通る。

## 28.4 `*-sys` の検査で通すもの

normal の木に現れる `-sys` は、target と feature の組み合わせで 2 つだけだった。
どちらも `build = false`（ビルドスクリプトを持たず、C を建ても繋ぎもしない）の、
Rust だけで書かれた束縛である。

- `linux-raw-sys`: Linux のシステムコールの定数と型。`segment` を有効にしたときに
  tract → safetensors → tempfile → rustix から入る。**既定の build の Linux には
  現れない**
- `windows-sys`: Win32 API の宣言。Windows の target でだけ現れる

Cargo.toml の「`cargo tree -e normal` に `*-sys` が現れない」は、手元の macOS で
既定の feature を見た言い方で、Linux の `segment` と Windows では厳密には
成り立っていなかった。上の 2 つは C を持ち込まないので基準の趣旨には反しない。
検査はこの 2 つだけを名指しで通し、ほかの `-sys` が 1 つでも現れたら落ちる。

## 28.5 警告に留めたもの

同じクレートの版違いは 7 件ある（`syn` 2 と 3、`thiserror` と `thiserror-impl` の
1 と 2、`roxmltree`、`miniz_oxide`、`itertools`、`pastey`）。どれも上流が
別々の版を引いているためで、kiri の側からは消せない。落とさず、ログに出すだけにした。

## 28.6 確かめたこと

1. `cargo deny --locked check` が手元で通る（advisories・bans・licenses・sources の
   4 つとも ok、版違いの警告のみ）
2. `*-sys` の検査が手元で通り、許可から `windows-sys` を外すと Windows の 2 通りで
   落ちる
3. `cargo test --profile ci-test` が通る。`compose` と `compose_font` は
   字体を必須にして（`KIRI_REQUIRE_FONT=1`）回した
4. `cargo fmt --check`、`cargo clippy --profile ci-test --all-targets`（既定と
   `segment`）、MSRV（`cargo +1.85 check --all-targets`）が通る

## 28.7 届かないもの・やらないこと

- **勧告が出た日に PR が落ちる。** 勧告は kiri の変更と無関係に出るので、関係の
  無い PR が赤くなることがある。そのときは依存を上げるか、`deny.toml` の
  `[advisories] ignore` に ID と理由を書いて黙らせる。理由の無い ignore は置かない
- **ビルド時のツールは見ていない。** rav1e と tract-linalg は build 依存の `cc` で
  アセンブリを建てる（x86_64 では NASM）。生成物が C ライブラリを引くわけでは
  ないので、`*-sys` の検査は normal の木だけを見る
- `cargo-audit` は入れていない。勧告の検査は cargo-deny が同じデータベースで行う
