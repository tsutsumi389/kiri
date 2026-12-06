//! `kiri cutout` のオプションの長い説明（`--help` に出る文面）。
//!
//! 規格の一覧や定数は実装から差し込む。文面に数を書き写さない。

use crate::compliance::{DEFAULT_TOKEN, FAIL_ON_METRICS};
use crate::cutout::DEFAULT_EDGE_THRESHOLD;
use crate::cutout::constraints::{
    ALPHA_BACKGROUND, ALPHA_FOREGROUND, MASK_THRESHOLD, TRIMAP_BACKGROUND, TRIMAP_FOREGROUND,
};
use crate::profile::{self, PROFILE_NAMES};

/// `--shadow` の長いヘルプ。
///
/// **AI エージェントは `--help` を読んで判断する**ので、「消す側のノブと名前が
/// 並ぶこと」「px@1000 の基準が最終画像の長辺であること」「下地・影・商品の
/// 順序」の 3 つをここで言う。どれも指定の前に知っていないと出来上がりを
/// 予想できず、結果を見てから気づくのでは 1 往復を無駄にする。
pub(super) fn shadow_long_help() -> String {
    "切り抜いたアルファから落ち影を合成する（既定 off）。\n\
     off  … 何も足さない。成果物の画素は --shadow を足す前と 1 バイトも変わらない\
     （報告 JSON には settings.shadow が増える。schema_version は据え置き）。\n\
     synth… 商品のアルファを --shadow-offset ぶんずらし、--shadow-blur の σ で\
     ぼかしたものを --shadow-color で塗り、--shadow-opacity を掛けて商品の下に敷く。\n\
     **--shadow-tolerance とは向きが逆である。** あちらは実写に写っている影を\
     背景として消す側で、こちらは消した後のアルファから影を作り直す側になる。\
     合成なら商品ごとに影の向きと濃さが揃うので、EC の「影つき」の納品に使える。\n\
     --shadow-offset と --shadow-blur は長辺 1000px 換算で指定する。基準は\
     **最終画像の長辺**で、--canvas があればキャンバスの長辺、無ければ --rotate まで\
     済ませた画像の長辺になる（--rotate を渡さなければ元画像の長辺と同じ。任意角で\
     回すと外接矩形は必ず元より大きくなる）。\
     実際に効いた px は結果の shadow.offset / shadow.blur に出る。\n\
     出力の寸法は変わらない。影が画像（またはキャンバス）の外へ出る分は切り、\
     切ったことを shadow.clipped が言う。--canvas の配置は影なしと同じで、\
     影のぶん商品を小さくはしない。\n\
     shadow.blur には**要求した σ ではなく箱型の幅が実現する σ** が出る。\
     σ が小さすぎて幅が 1 に落ちるときは 0.0 で、ぼかしていないのに σ を\
     名乗ることはない。--shadow-blur の上限は 1000（px@1000 で最終画像の\
     長辺いっぱい。これ以上広げると影は一様に 0 まで薄まる）。\n\
     --flatten と併せると「下地 → 影 → 商品」の順に重なる（--reflect on を\
     併せるなら「下地 → 影 → 反射 → 商品」で、影は最下層のままである）。\
     透過を保てる形式（PNG / WebP / AVIF）では影も半透明のアルファとして残る。\n\
     mask ブロックの統計と診断値は影を足す前の商品だけで測る"
        .to_string()
}

/// `--edge-repair` の長いヘルプ。
pub(super) fn edge_repair_long_help() -> String {
    "輪郭の警告が名指した区間だけ、境界を解き直す（既定 off）。\n\n\
     off … 何もしない。成果物も結果 JSON も、この指定を足す前と 1 バイトも変わらない。\n\
     auto … 1 回目の切り抜きで CONTOUR_ROUGH か RIM_CONTAMINATED が出たら、その \
     data.regions の周りだけ、1 回目の輪郭の内側に不明の帯（長辺 1000px 換算で 6px）を\
     置いたトライマップで 2 回目を切り、区間の中だけ 2 回目の画素に差し替える。\
     区間の外は 1 回目の画素のまま、継ぎ目は重みを滑らかに変えて混ぜる。\
     2 回目の分だけ時間がかかる（直す区間があれば切り抜きがおよそ 2 倍）。\n\
     切り抜きそのものが外れているときは解き直さない——HALO_REMAINS / \
     BBOX_RECOMMENDED / NOT_SEPARABLE / FOREGROUND_TOO_SMALL / FOREGROUND_TOO_LARGE / \
     SUBJECT_TOUCHES_EDGE のどれかが出ていれば、帯を解き直しても直らない。\
     結果の edge_repair ブロックが、直した窓と前後の指標、見送った理由を言う"
        .to_string()
}

/// `--reflect` の長いヘルプ。
///
/// **影と何が違うのかを最初に言う。** 名前は `--shadow` と並ぶが、影は
/// アルファだけを使って色を塗る段で、こちらは画素を写す段である。そこを
/// 知らずに `--reflect-color` を探す往復が起きるのがいちばん惜しい。
/// px@1000 の基準と合成順を書くのは `shadow_long_help` と同じ理由で、
/// どちらも指定の前に知っていないと出来上がりを予想できない。
pub(super) fn reflect_long_help() -> String {
    "切り抜いた商品の鏡像を下に敷く（既定 off）。艶のある台に映った反射の見た目になる。\n\
     off … 何も足さない。成果物の画素は --reflect を足す前と 1 バイトも変わらない\
     （報告 JSON には settings.reflect が増える。schema_version は据え置き）。\n\
     on  … 商品のアルファの下端を基準線にして、そこから上の画素を上下反転で \
     --reflect-height ぶん写し、--reflect-opacity から足元の 0 へ線形に薄めて\
     商品の下に敷く。--reflect-gap を渡すとそのぶん商品と反射のあいだを空ける。\n\
     **影とは写すものが違う。** --shadow は最終アルファを --shadow-color で塗るが、\
     こちらは商品の画素（RGB も）をそのまま写す——台に映るのは商品の色である。\
     色を指定するノブは無い。ぼかしや遠近の変形も入れない（design.md 4.16）。\n\
     --reflect-height と --reflect-gap は長辺 1000px 換算で指定する。基準は\
     **最終画像の長辺**で、--canvas があればキャンバスの長辺、無ければ --rotate まで\
     済ませた画像の長辺になる（--shadow-offset と同じ基準）。実際に効いた px は結果の \
     reflect.height / reflect.gap に出る——ただし**敷いた行数ではない**ので、\
     占めた範囲は reflect.bounds で読むこと。\n\
     出力の寸法は変わらない。反射が画像（またはキャンバス）の外へ出る分は切り、\
     切ったことを reflect.clipped が言う。--canvas の配置は反射なしと同じで、\
     反射のぶん商品を小さくはしない。**写せる行は基準線より上にある分だけ**なので、\
     商品より高い反射を頼んでも足りない行は空のままである。\n\
     --shadow と併せると「下地 → 影 → 反射 → 商品」の順に重なる。\
     反射の材料は商品だけで、影を写した反射にはならない。\n\
     mask ブロックの統計と診断値は反射を敷く前の商品だけで測る"
        .to_string()
}

/// `--white-balance` の本文。**既定 off の理由を最初に言う。**
pub(super) fn white_balance_long_help() -> String {
    "背景を無彩色とみなして白点を正す（既定 off）。\n\
     off  … 当てない。出力画像も結果 JSON も 1 バイト変わらない\
     （color ブロックごと現れない）。\n\
     auto … 背景から白点 W を測り、輝度を変えない von Kries の対角ゲイン\
     g_c = Y / W_c を線形 RGB へ掛ける。W は照明場の格子セルの中央値\
     （1 色モデルでは外周の中央値そのもの）で、どちらから測ったかは\
     color.source が言う。\n\
     **既定 off の理由。** 1 枚の画像からは「色のある背景」と「色かぶりした\
     中性背景」を区別できない。青い背景紙に白点を当てれば背景は灰色になり、\
     商品の色は青の補色へ転ぶ。中性度の門はその事故を狭めるだけで、無くせない。\n\
     **当てない条件が 3 つある。** 背景の彩度（Lab の C*）が上限を超える\
     （reason=not_neutral）、合成ゲインが 2 段を越える（gain_out_of_range）、\
     当てると白飛びする画素が増えすぎる（would_clip）。どれも\
     WHITE_BALANCE_SKIPPED で理由と数を返す。\n\
     **切り抜きより前に掛かる。** 以降のすべて（背景の見立て・subject・\
     --optimize の探索・切り抜き・診断）は正された画素で測り直される。\n\
     --exposure とは段が別で、片方だけ落ちることがある（色かぶりは直ったが\
     露出はそのまま、など）。実際に掛かった合成ゲインは color.gain に出る。\n\
     **--no-color-convert と併せると、門は入力の色空間のまま測る。** Display P3 の\
     素材を素通しした実行では C* も L* も P3 の数になり、中性度と明度の判定が\
     sRGB のときと変わる。これは既存の ΔE 経路（--tolerance など）と同じ前提だが、\
     **この段は画素そのものを書き換える唯一の段**なので、併用するなら結果の\
     color ブロックを確かめること"
        .to_string()
}

/// `--exposure` の本文。
pub(super) fn exposure_long_help() -> String {
    "背景をグレーカードとみなして露出を正す（既定 off）。\n\
     off  … 当てない。出力画像も結果 JSON も 1 バイト変わらない。\n\
     auto … 背景の輝度 Y を狙いの明度（L*）へ運ぶスカラー k を線形 RGB へ掛ける。\
     狙いは固定の定数で、純白ではなく少し下に置いてある（背景のノイズで\
     白飛びの門を踏まないため）。実際に掛けた段数は color.exposure_stops に出る。\n\
     **白を狙った面だと言えるときだけ当てる。** 背景の L* が下限を下回れば\
     EXPOSURE_SKIPPED（reason=not_light）で当てない——暗いグレーや色紙を白まで\
     持ち上げるのは正規化ではなく別の絵にすることである。\n\
     合成ゲインが 2 段を越える（gain_out_of_range）、当てると白飛びする画素が\
     増えすぎる（would_clip）ときも当てない。\n\
     **--white-balance と合わせて 1 回の対角ゲインになる。** 合成で初めて門を\
     越えたときは、**実際に門を押し出している段**を諦める——白飛びなら持ち上げて\
     いる側（露出が暗くする側なら白点のほう）、範囲なら越えている向きへ押している側。\
     どちらが落ちたかは WHITE_BALANCE_SKIPPED / EXPOSURE_SKIPPED が言う"
        .to_string()
}

/// `cutout --rotate` の長いヘルプ。
///
/// **`kiri rotate` を後段に繋ぐのと同じではない。** 1 本の実行に畳むことで、
/// 回転が四隅に作る透過の余白を外周に持たない順序（切り抜き → 回転 →
/// キャンバス → 影）が構造として決まる。エージェントは順序を知らなくても
/// 間違えようがなくなる。
pub(super) fn cutout_rotate_long_help() -> String {
    "切り抜いた後に時計回りへ回す角度(度)。負値は反時計回り。既定 0（回さない）。\n\
     360 を超える値や負値は [0, 360) へ正規化し、実際に効いた角度は \
     rotate.angle が返す。90 度単位だけは画素を補間し直さない\
     （rotate.resampled が false）。\n\
     **順序は「切り抜き → 回転 → --canvas → --shadow / --reflect」で固定である。** \
     kiri rotate で先に回してから cutout へ流すと、回転が四隅に作った透過の\
     余白が画像の外周に乗り、背景推定がそれを背景色の標本として数える。\n\
     mask / background / subject の座標は**回す前**のものである（どれも\
     「切り抜きがどう決まったか」を語る値で、回転はその後の配置にすぎない）。\n\
     --canvas と併せると、回した後の外接矩形が中央へ載る。\n\
     auto は subject.level_rotation（主体の最小外接矩形が軸に揃う角度）を\
     そのまま適用する。**効くのは subject.confidence が high で、かつ \
     level_rotation が測れたときだけ**で、そうでなければ 0 度のまま \
     ROTATE_AUTO_SKIPPED で報せる（data.reason が no_subject / low_confidence / \
     not_measurable / not_rectangular のどれかを言う）。丸いものや正多角形はどの角度でも外接矩形の\
     面積が変わらないので測れない側に入る。\n\
     **形が矩形から遠いものも回さない。** 最小外接矩形が向きを語るのは形が矩形に\
     近いときだけで、円に取っ手が 1 本生えるだけで答えは輪郭の量子化で決まる\
     （水平に置いたフライパンに -21.7 度を high で返す）。subject.level_fill_ratio\
     （凸包が最小外接矩形をどれだけ埋めるか。円は π/4≈0.785 が上限）が 0.85 未満なら\
     not_rectangular で見送る。\n\
     **分解能は 0.1〜0.5 度で、0.5 度を下回る差を有意と読んではならない。** \
     主体は長辺 250px へ縮めてから測るので、輪郭の量子化がそのまま角度の誤差になる。\n\
     回転だけを行う kiri rotate では、同じ値を --angle で渡す（あちらに auto は\
     無い。切り抜きを通らないので subject を測っていない）。"
        .to_string()
}

/// `--edge-threshold` のヘルプ。既定値は `DEFAULT_EDGE_THRESHOLD` から組む。
///
/// この項目の既定値は clap の `default_value_t` に置けない。「未指定」と
/// 「8 を明示」を区別する必要があり、値は `Option` のまま下流へ渡すためである。
/// そのぶん既定値はヘルプの文言としてしか現れず、直書きすると定数を動かした
/// ときにヘルプだけが古い値を語り続ける。**AI エージェントは `--help` を読んで
/// 判断する**ので、その嘘は「指定しなくても 8 が効く」という誤った前提を
/// そのまま行動へ変える。定数から組み立てて食い違いを構造的に無くす。
pub(super) fn edge_threshold_help() -> String {
    format!(
        "1px あたりの輝度変化がこの値を超える輪郭でフィルを止める（既定 \
         {DEFAULT_EDGE_THRESHOLD:.0}、自動調整あり）。0 で無効"
    )
}

/// 上の長い版。自動調整の条件まで説明する。
pub(super) fn edge_threshold_long_help() -> String {
    format!(
        "1px あたりの輝度変化がこの値を超える輪郭でフィルを止める（既定 \
         {DEFAULT_EDGE_THRESHOLD:.0}）。0 で無効。淡い色の商品が背景ごと消えるのを防ぐ。\n\
         未指定なら、外周の勾配 p50 が {DEFAULT_EDGE_THRESHOLD:.0} 以上のときに限り、\
         p90 の 1.5 倍まで自動で引き上げる（不織布・段ボールのような\
         ざらついた背景で、堤防が背景の中で壁になるのを避けるため）"
    )
}

/// `--optimize` の長いヘルプ。候補の数と縮小の寸法は定数から組む。
///
/// **AI エージェントは `--help` を読んで判断する**ので、「何を試すか」「明示した
/// 値は探索されない」「時間が何倍になるか」の 3 つをここで言う。どれも指定の前に
/// 知っていないと選びようがない。
pub(super) fn optimize_long_help() -> String {
    use crate::cutout::optimize::{FINALISTS, SEARCH_LONG_EDGE, SEARCH_TOLERANCES};
    let tolerances: Vec<String> = SEARCH_TOLERANCES
        .iter()
        .map(|t| format!("{t:.0}"))
        .collect();
    format!(
        "tolerance / bbox / background-model の組を kiri 自身が総当たりして、指標で選ぶ\
         （既定 off）。\n\
         試すのは tolerance {} × bbox「無し / subject.normalized_bbox」× \
         background-model「auto / flat」の最大 {} 通り。\
         主体の信頼度が low なら bbox は「無し」だけ、auto が 1 色を選んだ画像では \
         background-model も 1 通りになる。\n\
         **明示した値は探索しない。** --tolerance 30 --optimize は「30 に固定して\
         残りの軸を探す」の意味になる。--cleanup や --feather のような他のノブは\
         全候補へ同じものを渡す。\n\
         長辺 {SEARCH_LONG_EDGE}px へ縮めた画像で全候補を境界処理抜きに回し、\
         上位 {FINALISTS} つだけを原寸で回す。致命的な警告も品質の警告も出ない\
         候補に当たった時点で打ち切るので、多くの画像では原寸は 1 回で済む\
         （24.5MP で 10 秒台）。\n\
         試した全候補とその指標は結果 JSON の optimize.candidates[] に、\
         選ばれた設定は optimize.chosen と settings に出る。2 位のほうが目的に\
         合うなら、その候補の値を明示指定へ写せばよい。**stage が search の\
         候補の halo_ratio / contour_roughness / rim_contamination / \
         touches_edge は参考値**で、順位には使っていない（境界処理を抜くと\
         候補ごとに違う倍率で膨らむため）。\n\
         どの候補にも致命的な警告が残ったら {} で報せる。",
        tolerances.join(" / "),
        2 * SEARCH_TOLERANCES.len() * 2,
        crate::warning::WarningCode::OptimizeNoCleanCandidate.as_str(),
    )
}

/// `--fail-on` の長いヘルプ。指標と演算子の綴りは実装から組む。
///
/// **AI エージェントは `--help` を読んで判断する**ので、「何が既定の条件か」
/// 「測れなかったら落ちること」「不合格でも結果 JSON は返ること」の 3 つを
/// ここで言う。どれも指定の前に知っていないと、返ってきた exit 5 を
/// 「処理が失敗した」と読んで成果物を捨てることになる。
///
/// 指標の一覧を直書きしないのは `derive_long_help` と同じ理由である——
/// `Metric` を動かしたときにヘルプだけが古い一覧を語ると、それがそのまま
/// 誤った指定になる。
pub(super) fn fail_on_long_help() -> String {
    use crate::compliance::{calibrated_gate_codes, flag_metrics, operators};
    let codes: Vec<&str> = calibrated_gate_codes().iter().map(|c| c.as_str()).collect();
    // 真偽の指標は裸のトークンで書く。綴りも意味も `Metric` から配る
    let flags: Vec<String> = flag_metrics()
        .into_iter()
        .map(|(name, meaning)| format!("{name}（{meaning}）"))
        .collect();
    format!(
        "指標がこの条件に触れたら exit {} で返す（既定 off）。カンマ区切りで、\n\
         {DEFAULT_TOKEN} / <指標><演算子><値> / 真偽の指標の 3 種類を混ぜて書ける\n\
         （例 --fail-on '{DEFAULT_TOKEN},halo_ratio>0.05'）。\n\
         指標は結果 JSON の mask.* と quality.* のキーそのまま: {}。\n\
         quality.*（素材の出来）は {DEFAULT_TOKEN} に入らないので、見るなら明示する\n\
         （例 blurred_share>0.25）。キャンバスを使わない実行では output_scale が無く、測れない扱いになる。\n\
         演算子は {}。**これに触れたら不合格**である\
         （halo_ratio>0.10 は「0.10 を超えたら落とす」）。\n\
         **発火しえない条件は断る**（halo_ratio>1.0 は割合が 1 を超えないので\
         永久に落ちない）。1 ちょうどを落とすなら halo_ratio>=1.0 と書く。\n\
         真偽の指標は裸のトークンで書く: {}。**= は付けない**——\
         向きを選べる形にすると、唯一意味のある向きがどちらか読めなくなる。\n\
         {DEFAULT_TOKEN} は既定の合格条件で、次の警告のいずれかが出たら不合格にする: {}。\
         これは --optimize が「きれい」と呼ぶ較正済みの集合に、測れなかった指標を\
         足したものである。**同じ問いに 2 つの答えを持たせない**ためにこの集合を使う。\n\
         **{DEFAULT_TOKEN} と明示が同じ指標に当たったら明示が勝つ**\
         （--tolerance を明示したときに探索の軸から外れるのと同じ規約）。\
         **勝つのは指標ごとである**——{DEFAULT_TOKEN},foreground_ratio>0.9 は \
         FOREGROUND_TOO_SMALL の検査も一緒に置き換える（同じ指標の二重指定は\
         断るので、書き足して取り戻すことはできない）。\n\
         **測れなかった指標（null）は不合格**である。separability の null は\
         「前景が無い」、halo_ratio の null は「測る境界が無い」で、どちらも\
         黙って合格を出してよい状態ではない。status で fail と区別して名乗る。\n\
         **不合格でも結果 JSON は通常どおり全部返る**（outputs[] も mask も \
         background もある）。処理は成功していて成果物も存在するので、\
         exit {} は「やり直せば直る失敗」ではなく「人が見る対象」である。\
         判定の内訳は compliance.checks[] に、評価したものが全部（pass も）出る\
         （{DEFAULT_TOKEN} では 1 つの指標が複数の行を持つので、**一意なのは code のほう**）。",
        crate::error::ErrorKind::Compliance.exit_code(),
        FAIL_ON_METRICS.join(" / "),
        operators().join(" / "),
        flags.join(" / "),
        codes.join(" / "),
        crate::error::ErrorKind::Compliance.exit_code(),
    )
}

/// `--profile` の長いヘルプ。名前の一覧も版も表から組む。
///
/// **AI エージェントは `--help` を読んで判断する**ので、「何を決める指定か」
/// 「明示した値とどちらが勝つか」「これは書く側だけで、合否は別に見ること」の
/// 3 つをここで言う。どれも指定の前に知っていないと、profile を渡した実行の
/// 結果を読み違える。
///
/// 一覧を直書きしないのは `derive_long_help` と同じ理由である——表へ 1 つ
/// 足したときにヘルプだけが古い一覧を語ると、それがそのまま誤った指定になる。
pub(super) fn profile_long_help() -> String {
    format!(
        "規格の複合指定に名前を付けたもの（既定 off）。指定できるのは {}。\n\
         profile が決めるのは --canvas / --fill-ratio / --format / --background / \
         --flatten / --max-bytes の 6 つで、値は規格の表から計算する。\
         表そのもの（条件・出典の URL・版）は kiri schema の profiles[] が配り、\
         効いた profile は結果の settings.profile が名前と版で言う。\n\
         **優先順位は「明示指定 > profile > 既定」の 1 本だけ**である。\
         明示した項目は profile より強く、上書きが起きた項目ごとに {} が\
         「profile が求めた値」と「実際に効いた値」を並べて出る\
         （--profile {} --format png のように、規格の中で選び直すための形である）。\n\
         **形式だけは --output の拡張子も明示指定として数える**ので、優先順位は\
         「--format > --output の拡張子 > profile > 既定」の 4 段になる。\
         -o out.png --profile {} が .png という名前のファイルに JPEG を書かないための\
         決めで、拡張子と中身が食い違うファイルは outputs[].path が嘘をつくことになり、\
         配信側も他のツールも拡張子で形式を判断する。profile の形式で書くなら\
         拡張子をそちらへ揃えること（押しのけたことは同じ {} が言う）。\n\
         **cutout にしかない。** profile は占有率（--fill-ratio と --canvas）を含む\
         複合指定で、convert / resize / rotate には占有率を実現する手段が無い。\
         半分だけ効く指定は「指定したのに効かない」を作るので、受け付けない。\n\
         **これは書く側だけである。** 出来上がったファイルが規格を満たしているかは \
         kiri lint が同じ表を見て答える。profile で書いたものが同じ profile の lint で\
         落ちないよう、占有率は下限ちょうどではなく少しだけ余裕を取ってある。\n\
         **規格は変わる。** 版は kiri がその規格を写し取った時点であり、\
         古い kiri が古い規格で合格を出すことは避けられない。\
         settings.profile.revision で鮮度を判断すること。",
        profile_list(),
        crate::warning::WarningCode::ProfileOverridden.as_str(),
        PROFILE_NAMES[0],
        PROFILE_NAMES[0],
        crate::warning::WarningCode::ProfileOverridden.as_str(),
    )
}

/// ヘルプに並べるプリセットの一覧（名前・版・要約）。
pub(super) fn profile_list() -> String {
    profile::ALL
        .iter()
        .map(|p| format!("{}（{}、{}）", p.name, p.revision, p.summary))
        .collect::<Vec<_>>()
        .join(" / ")
}

/// `--trimap` のヘルプ。しきい値は `constraints.rs` の定数から組む。
///
/// `edge_threshold_help` と同じ理由で直書きしない。**AI エージェントは
/// `--help` を読んで判断する**ので、しきい値を動かしたときにヘルプだけが
/// 古い値を語ると、渡されるトライマップがそのまま古い規則で塗られる。
pub(super) fn trimap_help() -> String {
    format!(
        "確定前景(輝度 {TRIMAP_FOREGROUND} 以上)と確定背景(輝度 {TRIMAP_BACKGROUND} 以下)を\
         表すグレー画像。その間は不明で何も強制しない"
    )
}

pub(super) fn trimap_long_help() -> String {
    format!(
        "{}\n不明の帯（その間の輝度）には何の指示も無いものとして、いつもどおり色と\
         連結性で決める。",
        trimap_help(),
    ) + &image_constraint_notes()
}

/// `--alpha-trimap` のヘルプ。しきい値は `constraints.rs` の定数から組む。
pub(super) fn alpha_trimap_help() -> String {
    format!(
        "切り抜き済み画像のアルファを指示として読む。{ALPHA_FOREGROUND} 以上を確定前景、\
         {ALPHA_BACKGROUND} 以下を確定背景、その間（半透明＝境界）は不明"
    )
}

pub(super) fn alpha_trimap_long_help() -> String {
    format!(
        "{}\n--trimap が輝度で読むのに対し、こちらはアルファだけを読む。切り抜き済みの PNG を\
         そのまま渡せる入口で、半透明の境界がそのまま matting の作業領域になる。\
         同じファイルを --trimap に渡すと輝度で読まれ、黒い商品が確定背景になって指示が\
         裏返るので、入口を取り違えないこと。\n\
         アルファを持たない画像（JPEG など）を渡すと全画素が確定前景になる。\
         それを防ぐため、半透明も透明も 1 画素も無いファイルは CONSTRAINT_ALL_OPAQUE で断る。",
        alpha_trimap_help(),
    ) + &image_constraint_notes()
}

/// `--fg-mask` / `--bg-mask` の短いヘルプ。しきい値は定数から組む。
pub(super) fn mask_help(role: &str) -> String {
    format!("輝度 {MASK_THRESHOLD} 以上の画素を{role}にするマスク画像")
}

/// `--fg-mask` / `--bg-mask` の長いヘルプ。
pub(super) fn mask_long_help(role: &str) -> String {
    format!(
        "{}。白く塗った領域が指示になる。\n\
         トライマップと違って「不明」を表せないので、部分的に教えたいときはこちらを使う。",
        mask_help(role)
    ) + &image_constraint_notes()
}

/// 画像で渡す指示（トライマップ・マスク）に共通の注意書き。
///
/// **指定の前に知っていないと選びようがないことだけを書く。** 寸法・アルファ・
/// 衝突のどれも、渡してから結果を見て気づくのでは遅い。同じ文面を 3 つの入口へ
/// 配るのは、どれか 1 つしか読まなかったエージェントが取り違えないためである。
fn image_constraint_notes() -> String {
    "\n寸法は EXIF を適用した後の入力画像と一致していなければならない\
     （kiri info が返す width/height）。違えば MASK_SIZE_MISMATCH で断る。\
     自動では拡縮しない——黙って伸ばせば境界がずれる。\n\
     EXIF Orientation は適用しない。マスクは生の画素として読む。回転を持つ\
     画像を渡すと MASK_ORIENTATION_IGNORED で報せるので、向きを適用済みの\
     マスクを渡すこと。\n\
     アルファは見ない。1 チャンネルのグレーとして読み、RGB なら輝度を使う。\n\
     可逆形式（PNG か lossless の WebP）で渡すこと。JPEG のリンギングは、黒く塗ったはずの場所へ\
     小さな値を散らす。\n"
        .to_string()
        + shared_constraint_notes()
}

/// `--fg-polygon` / `--bg-polygon` の長いヘルプ。
pub(super) fn polygon_long_help(role: &str) -> String {
    format!(
        "内部を{role}にする多角形。x1,y1,x2,y2,... とカンマ区切りで並べる\
         （3 点以上、値は偶数個）。複数回指定すればいくつでも置ける。\n\
         内部の判定は偶奇規則。自己交差した部分は穴になる。\n\
         --normalized を付けると各値を 0.0-1.0 として解釈する。\n\
         画像の外へ出た部分は捨てるが、面ごと捨てはしない。頂点が 1px はみ出した\
         だけで指示が消えるほうが害が大きいためである。負の座標も範囲外の座標も\
         書ける（bbox の外側を帯で囲む指示が端でも書けるようにするため）。\n\
         --normalized のときだけ、|値| が 2.0 を超えたら画素座標を渡した誤りと\
         みなして INVALID_POLYGON で断る。\n"
    ) + shared_constraint_notes()
}

/// すべての空間的な指示に共通の注意書き。
fn shared_constraint_notes() -> &'static str {
    "トライマップ・マスク・多角形・--fg-seed は併用できる（和を取る）。\
     同じ画素が確定前景と確定背景の両方になったら CONSTRAINT_CONFLICT で断る。\
     黙ってどちらかを選ぶと、指示が効いていないことに気づけないためである。\n\
     確定前景は bbox の外側に勝ち、面積フィルタにも消されずに不透明で残る\
     （商品の輪郭と重ねればそこは硬い縁になる）。確定背景とは重ねられない\
     （CONSTRAINT_CONFLICT）。確定背景はフィルの種にもなるので、商品に\
     囲まれて外周から届かない背景もここで消せる。\n\
     渡した指示が 1 画素も塗らなければ CONSTRAINT_EMPTY で報せる"
}
