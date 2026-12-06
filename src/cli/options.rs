//! 複数のコマンドが共有する引数の組（色の扱い・モデル・出力）。

use std::path::PathBuf;

use clap::Args;

use crate::image_io::derive::{DERIVE_KEYS, DeriveSpec};
use crate::image_io::naming::DEFAULT_TEMPLATE;
use crate::image_io::{DEFAULT_EFFORT, DEFAULT_QUALITY, OutputFormat};
use crate::segment::SegmentMode;

use super::parse::{parse_hex_color, parse_max_bytes};

/// 入力の色の扱い。読み込みを伴うコマンドすべてで同じものを使う。
#[derive(Args, Debug, Default, Clone)]
pub struct ColorOpts {
    /// 埋め込み ICC を解釈せず、画素の値をそのまま使う
    ///
    /// 既定では Display P3 や AdobeRGB を sRGB へ変換する
    #[arg(long)]
    pub no_color_convert: bool,
}

impl ColorOpts {
    pub fn to_load_options(&self) -> crate::image_io::LoadOptions {
        crate::image_io::LoadOptions {
            convert_color: !self.no_color_convert,
            ..Default::default()
        }
    }
}

/// セグメンテーションモデルの使い方。`info` と `cutout` で同じものを使う。
///
/// **片方にしか無いと、`info` の助言と `cutout` の挙動が食い違う。**
/// `info --segment isnet` が返す矩形はモデルが見たものなので、同じモデルを
/// 使わない `cutout` に渡しても前提が揃わない。
#[derive(Args, Debug, Default, Clone)]
pub struct SegmentOpts {
    /// セグメンテーションモデルを粗マスクの供給源として使うか
    ///
    /// ヘルプの本文は `segment_long_help` に置く。既定が off であることと
    /// 時間が桁で変わることは、指定の前に知っていないと選びようがない
    #[arg(
        long,
        value_enum,
        default_value_t = SegmentMode::Off,
        long_help = segment_long_help()
    )]
    pub segment: SegmentMode,

    /// モデルの ONNX ファイルを直接指す
    ///
    /// 未指定なら $KIRI_MODEL_DIR > $XDG_CACHE_HOME/kiri/models >
    /// OS 既定のキャッシュの順に探す。置き場所と取得手順は kiri model list が返す
    #[arg(long, value_name = "PATH")]
    pub model_path: Option<PathBuf>,
}

/// `--segment` の長いヘルプ。
///
/// **AI エージェントは `--help` を読んで判断する**ので、「既定では走らない」
/// 「走らせると桁で遅くなる」「モデルは別途取得する」の 3 つをここで言う。
/// どれも指定の前に知っていないと選びようがない。
fn segment_long_help() -> String {
    format!(
        "セグメンテーションモデルを粗マスクの供給源として使う（既定 off）。\n\
         off  … モデルを触らない。成果物の画素は 1 バイトも変わらない\
         （報告 JSON には subject.source / settings.segment / settings.segment_ran の\
         3 つが増える。schema_version は据え置き）。\n\
         auto … 色では解けないと kiri 自身が判断したときだけ走らせる\
         （NOT_SEPARABLE になるか subject.confidence が low のとき）。\
         走ったかどうかは settings.segment_ran に出る。\n\
         isnet… 常に走らせる。\n\
         モデルの出力は原寸の確率マップに伸ばしてからトライマップに落とし、\
         Phase 2 の確定前景／確定背景として既存の経路へ流す。**輪郭の位置は\
         モデルではなく今までどおり色とマッティングが決める。**\n\
         --trimap などの空間的な指示と重なったら、利用者の指示が勝つ\
         （CONSTRAINT_CONFLICT にはならない）。\n\
         1024x1024 の推論は M4 Pro で 1.2 秒、ピーク RSS は 0.4GB 増える\
         （f16 で走らせている）。\
         既定の切り抜きとは桁が違うので、必要な画像にだけ付けること。\n\
         モデルのファイルは同梱していない。取得手順は kiri model list が返す。\
         この build に segment 機能が無ければ {} で断る。",
        crate::error::ErrorCode::SegmentUnavailable.as_str()
    )
}

/// 出力に関する共通オプション。convert と resize で同じものを使う。
#[derive(Args, Debug, Clone)]
pub struct OutputOpts {
    /// 出力先。拡張子から形式を推論する
    #[arg(short, long)]
    pub output: PathBuf,

    /// 出力形式。未指定なら出力先の拡張子から推論する
    #[arg(long, value_enum)]
    pub format: Option<OutputFormat>,

    /// 品質 (0-100)。既定は実写で商品領域の PSNR が 40 dB（視覚的無損失の目安）に最も近づく値。バイトを詰めるなら --max-bytes
    #[arg(long, default_value_t = DEFAULT_QUALITY)]
    pub quality: f32,

    /// AVIF のエンコード速度 (1-10)。小さいほど高品質・低速
    #[arg(long, default_value_t = DEFAULT_EFFORT)]
    pub effort: u8,

    /// 出力の上限バイト数。品質を梯子状に落として収める (例 500k)
    #[arg(long, value_parser = parse_max_bytes, long_help = MAX_BYTES_HELP)]
    pub max_bytes: Option<u64>,

    /// 透過を保持できない形式へ出力する際の合成色 (例 #FFFFFF)
    #[arg(long, value_parser = parse_hex_color, default_value = "#FFFFFF")]
    pub background: [u8; 3],

    /// 透過を残さず --background の色で塗り潰す
    #[arg(long)]
    pub flatten: bool,

    /// 書き出す派生を 1 本ずつ指定する。複数回指定できる (例 width=1600,format=jpeg,quality=82)
    ///
    /// ヘルプの本文は `DERIVE_HELP` に置く。キーの一覧と継承の規則は、
    /// 指定の前に知っていないと「書いたのに効かない」に気づけない
    #[arg(
        long,
        value_name = "SPEC",
        value_parser = parse_derive,
        conflicts_with_all = ["sizes", "formats"],
        long_help = derive_long_help()
    )]
    pub derive: Vec<DeriveSpec>,

    /// 幅の並び。--formats との直積で派生を組む (例 400,800,1600)
    #[arg(
        long,
        value_name = "WIDTHS",
        value_delimiter = ',',
        value_parser = clap::value_parser!(u32).range(1..),
        long_help = PRODUCT_HELP
    )]
    pub sizes: Vec<u32>,

    /// 形式の並び。--sizes との直積で派生を組む (例 avif,jpeg)
    #[arg(
        long,
        value_name = "FORMATS",
        value_delimiter = ',',
        value_parser = format_name_parser(),
        long_help = PRODUCT_HELP
    )]
    pub formats: Vec<OutputFormat>,

    /// 派生の名前の付け方。既定 {stem}_{width}.{ext}
    ///
    /// ヘルプの本文は `NAMING_HELP` に置く。置換子の綴りと、--output を
    /// ディレクトリとして読まないことは、指定の前に知っていないと選びようがない
    #[arg(long, value_name = "TEMPLATE", long_help = naming_long_help())]
    pub naming: Option<String>,

    /// 書いたものを列挙する JSON の出力先
    #[arg(long, value_name = "PATH", long_help = MANIFEST_HELP)]
    pub manifest: Option<PathBuf>,

    /// 出力先が既に存在する場合に上書きする
    #[arg(long)]
    pub force: bool,

    /// 書き出さずに結果だけ返す
    #[arg(long, long_help = DRY_RUN_HELP)]
    pub dry_run: bool,
}

/// `--formats` の値を読む。**候補を clap に持たせる**ために
/// `PossibleValuesParser` を通す。
///
/// 自前の `value_parser` にすると `kiri schema` の `accepts` が空になり、
/// **綴りを外したときに exit 2 で落ちる項目の候補を、呼ぶ前に
/// 知る手段が無くなる**。`jpg` を候補へ入れているのは `--derive` の `format` と
/// `OutputFormat::from_name` に合わせたためで、`{ext}` の綴りとも揃う
fn format_name_parser() -> impl clap::builder::TypedValueParser<Value = OutputFormat> {
    use clap::builder::TypedValueParser;
    clap::builder::PossibleValuesParser::new(["avif", "png", "jpeg", "jpg", "webp"])
        .map(|name| OutputFormat::from_name(&name).expect("候補は from_name が読める綴りだけ"))
}

/// `k=v,k=v` を 1 本の派生指定として読む。
///
/// **CLI と spec は同じ関門（`DeriveSpec::set`）を通す。** 片方だけ緩いと、
/// spec 経由でだけ綴り違いのキーが黙って無視され、数百点を書き出した後に
/// 仕上がりで気づくことになる。
///
/// ここが返す誤りは clap が受けて exit 2 になり、`--json` なら
/// `cli::arg_error` が `INVALID_DERIVATION` を名乗らせる（`--max-bytes` の
/// `INVALID_MAX_BYTES` と同じ前例）。spec 経由では `commands::batch` が同じ code を被せる
pub fn parse_derive(s: &str) -> Result<DeriveSpec, String> {
    let mut spec = DeriveSpec::default();
    for pair in s.split(',') {
        let pair = pair.trim();
        if pair.is_empty() {
            return Err(format!(
                "'{s}' に空の項目があります（key=value をカンマで並べてください）"
            ));
        }
        let (key, value) = pair
            .split_once('=')
            .ok_or_else(|| format!("'{pair}' は key=value の形ではありません（例 width=1600）"))?;
        spec.set(key.trim(), value.trim())?;
    }
    if spec == DeriveSpec::default() {
        return Err("--derive に空の指定は書けません".to_string());
    }
    Ok(spec)
}

/// `--max-bytes` の長いヘルプ。
///
/// **AI エージェントは `--help` を読んで判断する**ので、「収まらなかったときに
/// 何が起きるか」をここで言い切る。書式（`500k`）だけを言って規約を書かないと、
/// 成果物が消えたと読んで再実行するか、警告を無視して上限超過のまま配信する。
const MAX_BYTES_HELP: &str = "出力の上限バイト数。10 進の整数に単位を付けられる。\n\
     単位は k / kb = 1,000、m / mb = 1,000,000、kib = 1,024、mib = 1,048,576。\
     **k と kb は 1000 進である**——「500KB まで」のような十進で書かれた規約に対して、\
     解釈の誤りが上限を破る向きへずれないようにしている。2 の冪が要るなら kib / mib と書く。\
     小数は受けない（1.5m ではなく 1500k）。\n\
     収まらなければ品質を**固定の梯子** 85 / 75 / 65 / 55 / 45 / 35 / 25 に沿って落とす。\
     降りるのは --quality より小さい段だけで、最初に収まった段で止め、\
     QUALITY_REDUCED が落とした事実と着地点を言う（既定の --quality 90 なら降りる段は \
     85 から下の 7 つで、要求品質そのものを入れて最大 8 回のエンコードになる）。\n\
     **段が時刻にもタイムアウトにも依存しない**ので、同じ入力からは毎回同じ \
     outputs[].quality_used と outputs[].attempts が出る。\n\
     下限まで降りても届かなければ、**要求品質のものをそのまま書いて** \
     MAX_BYTES_UNREACHABLE を出す。成果物は残り、終了コードも変わらない\
     （data.smallest_bytes が最小で何バイトまで縮んだかを言う）。\
     kiri resize で寸法を落とすほうへ進むための値である。\n\
     PNG と WebP は無損失で品質を持たないので効かない。1 回のエンコードで収まらなければ\
     段を降りずに MAX_BYTES_UNREACHABLE を出す（quality_used は null、attempts は 1）。\n\
     **--optimize と併せても時間は積にならない。** 探索はマスクの指標で候補を選び、\
     エンコードするのは決まった 1 枚だけなので、掛かる時間は探索 + 最大 8 回の\
     エンコードの**和**である。24.5MP の AVIF は 1 段あたり数秒かかるので、\
     その数秒 × 段数が探索の後ろに足されると見ればよい。\n\
     --dry-run でも実際にエンコードするので、bytes / quality_used / attempts は\
     見積もりではなく実測値である";

/// `--derive` の長いヘルプ。キーの一覧は定数から組む。
///
/// **AI エージェントは `--help` を読んで判断する**ので、「省いたキーが何を継ぐか」
/// 「寸法を書かなければリサイズしないこと」「`--sizes` / `--formats` とは
/// 混ぜられないこと」の 3 つをここで言う。どれも指定の前に知っていないと、
/// 書いたつもりの設定が効いていないことに結果を見るまで気づけない。
///
/// キーの綴りを直書きしないのは `edge_threshold_help` と同じ理由である——
/// `DERIVE_KEYS` を動かしたときにヘルプだけが古い一覧を語ると、それがそのまま
/// 誤った指定になる。
fn derive_long_help() -> String {
    format!(
        "書き出す派生を 1 本ずつ指定する。複数回指定でき、書いた順が outputs[] の順になる。\n\
         書式は key=value をカンマで並べたもの\
         （例 --derive 'width=1600,format=jpeg,quality=82,max_bytes=500k'）。\n\
         指定できるキー: {}。\n\
         width / height … 出力寸法(px)。**どちらも書かなければリサイズしない**\
         （最終画像をそのまま書く）。片方だけなら縦横比を保つ。\n\
         fit … 両方書いたときの当てはめ方（contain / cover、既定 contain）。\n\
         allow_upscale … 元画像より大きくすることを許す（true / false、既定 false）。\
         許した拡大は UPSCALED が言い、許していない拡大は UPSCALE_NOT_ALLOWED で断る。\n\
         format … avif / png / jpeg / jpg / webp。quality … 0-100。effort … 1-10。\
         max_bytes … --max-bytes と同じ書式（500k など）。\n\
         role … この派生の役目を表す自由な短い文字列。outputs[].role に出て、\
         --naming の {{role}} で名前にも使える。\n\
         **省いたキーは --format / --quality / --effort / --max-bytes を継ぐ。**\
         format を省いて --format も無ければ --output の拡張子から決まる。\n\
         --sizes / --formats とは併用できない。組み立て方が 2 つ混ざると\
         「どちらが勝つか」という覚える規則が増えるためで、直積が欲しいなら\
         そちらだけを使う。\n\
         **書き始める前に全派生のパスを決めて検査する。** 同じパスになる 2 本が\
         あれば OUTPUT_NAME_COLLISION で断り、ファイルは 1 つも書かない",
        DERIVE_KEYS.join(" / ")
    )
}

/// `--sizes` / `--formats` の長いヘルプ。2 つで 1 つの指定なので文面も共有する。
const PRODUCT_HELP: &str = "--sizes と --formats の直積で派生を組む糖衣\
     （例 --sizes 400,800,1600 --formats avif,jpeg で 6 本）。\n\
     **並びは size が外、format が内**である——400.avif / 400.jpg / 800.avif …\
     の順に並び、その順が outputs[] の添字（{index}）になる。\n\
     --sizes だけなら形式は 1 つ（--format か --output の拡張子で決まったもの）、\
     --formats だけなら幅は最終画像のまま（リサイズしない）。\n\
     縦横比は保ち、拡大はしない。元より大きい幅を書くと UPSCALE_NOT_ALLOWED で\
     断る——拡大が要るなら --derive の allow_upscale を使う。\n\
     --derive とは併用できない";

/// `--naming` の長いヘルプ。既定のテンプレートは定数から組む。
///
/// **AI エージェントは `--help` を読んで判断する**ので、「`--output` を
/// ディレクトリとして読まないこと」をここで言い切る。ディレクトリのつもりで
/// 渡されると、書かれる場所が指定と 1 段ずれる。
fn naming_long_help() -> String {
    format!(
        "派生のファイル名の付け方。置換子は {{stem}} / {{index}} / {{width}} / \
         {{height}} / {{ext}} / {{role}} の 6 つ。\n\
         {{stem}} は --output のファイル名から拡張子を除いたもので、**書き出し先の\
         ディレクトリも --output の親になる**。--output をディレクトリとしては\
         読まない——そう読むと「出力先が既にあれば --force が要る」という \
         OUTPUT_EXISTS の規約と両立しない。\n\
         {{index}} は 0 起点の通し番号（outputs[] の添字と一致する）。\
         {{width}} / {{height}} はその派生が実際に書き出す寸法。\
         {{ext}} は形式の拡張子で avif / png / jpg / webp（outputs[].format は従来どおり \
         \"jpeg\" のまま）。\n\
         {{role}} を書いたのに役目を持たない派生があれば INVALID_NAMING_TEMPLATE で\
         断る。未知の置換子と閉じていない括弧も同じで、どれも書き始める前に断る。\n\
         **明示したら派生が 1 本でも適用する**（予測可能性を優先した）。明示せずに\
         派生が 2 本以上なら既定の {DEFAULT_TEMPLATE} が効き、明示せずに 1 本なら \
         --output をそのまま使う"
    )
}

/// `--manifest` の長いヘルプ。
pub(super) const MANIFEST_HELP: &str = "書いたものを列挙する JSON の出力先。\n\
     { schema_version, kiri_version, items: [{ input, outputs: [...] }] } の形で、\
     outputs[] は結果 JSON とまったく同じ要素である。\n\
     **時刻も所要時間も入れない。** 同じ入力からは同じバイト列が出るので、\
     成果物と並べて版管理できる。\n\
     convert / resize / rotate / cutout では items は必ず 1 要素。batch では\
     成功した項目 1 件につき 1 要素で、失敗した項目があれば MANIFEST_PARTIAL が\
     「成功分だけを載せた」ことを言う。\n\
     tmp ファイルへ書いてから rename するので、途中で失敗しても半端な JSON は\
     残らない。書けなければ MANIFEST_WRITE_FAILED（exit 1）。\n\
     --dry-run では書かない（1 バイトも書かない約束を崩さない）。パスが既に\
     あれば他の出力と同じく DRY_RUN_OUTPUT_EXISTS で知らせる";

/// `--dry-run` の長いヘルプ。
///
/// **AI エージェントは `--help` を読んで判断する**ので、「何が書かれないか」
/// だけでなく「何は書かれるか」を書いておかないと、プレビューまで出ないものと
/// 思い込んで `--dry-run` を諦める。上書き検査の扱いも同様で、本出力と付随出力で
/// 規約が違うことを言わないと、2 周目で `OUTPUT_EXISTS` に当たって止まる。
const DRY_RUN_HELP: &str = "書き出さずに結果だけ返す。成果物は 1 バイトも変わらない。\n\
     エンコードまでは実際に行うので、outputs[].bytes は見積もりではなく実測値である。\n\
     --preview と --debug-mask は書き出す。本出力は成果物だが、この 2 つは検証用の\
     付随物であり、「本番を壊さずに目で確かめる」ことこそ dry-run の用途であるため。\n\
     本出力の上書き検査はしない（書かないので壊しようがない）。ただし本番実行に \
     --force が要る場合は DRY_RUN_OUTPUT_EXISTS で先に知らせる。\n\
     --preview / --debug-mask は実際に書くので検査は残る。同じ検証パスへ繰り返し\
     書くなら --force を添える（dry-run と併せた --force は本出力を書かないので安全）";
