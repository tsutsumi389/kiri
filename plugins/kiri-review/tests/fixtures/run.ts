/**
 * テストで `process.run` に答える偽の kiri。
 *
 * `kiri crop` は、読んだ画像（`source` が答える寸法。書いた画像なら書いた寸法）から、渡した枠と `--fit` の
 * とおりの寸法の結果 JSON を返す。`kiri compare` は `compare` に渡した標準出力を返す。ほかのコマンド
 * （mkdir / cp / touch / rm / find / sips / osascript）は何もせずに成功する。
 */
export type Size = { w: number; h: number; alpha?: boolean }

export type Run = { exitCode: number; stdout: string; stderr: string; isStdoutTruncated: boolean; isStderrTruncated: boolean }

const done = (stdout = ''): { value: Run } =>
  ({ value: { exitCode: 0, stdout, stderr: '', isStdoutTruncated: false, isStderrTruncated: false } })

/** sips の `-g` の出力の形（`pixelWidth: 800\n  pixelHeight: 600\n  hasAlpha: yes`）でも寸法を渡せる */
function sizeOf(v: Size | string): Size {
  if (typeof v !== 'string') return v
  return {
    w: Number(v.match(/pixelWidth:\s*(\d+)/)?.[1]),
    h: Number(v.match(/pixelHeight:\s*(\d+)/)?.[1]),
    alpha: /hasAlpha:\s*yes/.test(v),
  }
}

export function fakeKiri(source: (path: string) => Size | string, compare: () => string = () => '{"missing":0,"leak":0,"regions":[]}') {
  const written = new Map<string, Size>()
  return (argv: readonly string[]): { value: Run } => {
    if (argv[0] !== 'kiri') return done()
    if (argv[1] === 'compare') return done(compare())
    if (argv[1] === 'convert') return done('{"outputs":[]}')
    if (argv[1] !== 'crop') return done()
    const src = argv[2] ?? ''
    const s = written.get(src) ?? sizeOf(source(src))
    const flag = (name: string) => {
      const i = argv.indexOf(name)
      return i < 0 ? undefined : argv[i + 1]
    }
    const rect = flag('--rect')?.split(',').map(Number)
    const rw = rect === undefined ? s.w : (rect[2] ?? 0) - (rect[0] ?? 0) + 1
    const rh = rect === undefined ? s.h : (rect[3] ?? 0) - (rect[1] ?? 0) + 1
    const W = Number(flag('--width') ?? rw)
    const H = Number(flag('--height') ?? rh)
    let w = W
    let h = H
    if (flag('--fit') !== 'exact') {
      const k = Math.min(W / rw, H / rh)
      w = Math.max(1, Math.round(rw * k))
      h = Math.max(1, Math.round(rh * k))
    }
    const out = flag('-o') ?? ''
    // 拡大（zoom-*.jpg）は、元画像の縮小と同じ寸法で答える。sips を使っていたころの偽物がそう答えていて、
    // 拡大の上をドラッグした座標を確かめるテストはその形で書いてある（座標は拡大の範囲から戻すので、寸法には依らない）
    if (/\/zoom-[a-z]+\.jpg$/.test(out)) {
      const k = Math.min(640 / s.w, 640 / s.h)
      w = Math.round(s.w * k)
      h = Math.round(s.h * k)
    }
    written.set(out, { w, h })
    return done(JSON.stringify({
      source: { width: s.w, height: s.h },
      outputs: [{ path: out, width: w, height: h }],
      crop: { rect: rect ?? [0, 0, s.w - 1, s.h - 1], source_has_alpha: s.alpha === true, checker: argv.includes('--checker') },
    }))
  }
}
