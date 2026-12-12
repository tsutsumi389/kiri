import { expect, mock, test } from 'claude-code/testing'

type File = { w: number; h: number; b64: string }

const ok = (stdout = '') =>
  ({ value: { exitCode: 0, stdout, stderr: '', isStdoutTruncated: false, isStderrTruncated: false } })
const fail = (stderr: string) =>
  ({ value: { exitCode: 1, stdout: '', stderr, isStdoutTruncated: false, isStderrTruncated: false } })

test('読み込みが重なっても、縮小画像と寸法が別の画像と混ざらない', async ($, on) => {
  const clock = mock.clock(on)
  // kiri crop が書く先を、本物のファイルのように持つ
  const files = new Map<string, File>([
    ['/w/a.png', { w: 800, h: 600, b64: 'QUFB' }],
    ['/w/b.png', { w: 600, h: 800, b64: 'QkJC' }],
  ])
  let delayed = false

  on('fs.stat', (_$, e) =>
    ({ value: { kind: 'file', size: 1, mtimeMs: 1, isLink: false, realPath: `/w/${(e as { path: string }).path.split('/').at(-1)}` } }) as never)
  on('fs.read', (_$, e) => {
    const f = files.get((e as { path: string }).path)
    return { value: { base64: f?.b64 ?? '' } } as never
  })
  on('process.run', async (_$, e) => {
    const [cmd, sub, src = '', ...args] = e.argv
    if (cmd !== 'kiri') return ok()
    if (sub !== 'crop') return fail(`想定外: ${e.argv.join(' ')}`)
    const f = files.get(src)
    if (f === undefined) return fail(`${src} がありません`)
    // 最初の画像の縮小を書くところで待たせ、その間に次の読み込みを走らせる
    if (src === '/w/a.png' && !delayed) {
      delayed = true
      await clock.sleep(100)
    }
    const box = Number(args[args.indexOf('--width') + 1])
    const k = Math.min(box / f.w, box / f.h)
    const out = { w: Math.round(f.w * k), h: Math.round(f.h * k), b64: f.b64 }
    const dest = args[args.indexOf('-o') + 1] ?? ''
    files.set(dest, out)
    return ok(JSON.stringify({ source: { width: f.w, height: f.h }, outputs: [{ path: dest, width: out.w, height: out.h }], crop: { source_has_alpha: false } }))
  })
  on('ui.open', () => ({ value: { isPlaced: true } }) as never)

  const pa = $.command.run({ command: 'kiri-review', args: 'a.png' } as never)
  await clock.settle()
  const pb = $.command.run({ command: 'kiri-review', args: 'b.png' } as never)
  await clock.settle()
  await clock.advance(100)
  const [ra, rb] = await Promise.all([pa, pb])

  expect(ra.text).toContain('/w/a.png（800×600）')
  expect(rb.text).toContain('/w/b.png（600×800）')

  // あとから頼んだ b.png が、b.png 自身の縮小画像と寸法で残る
  const ui = await $.ui.mount({ plugin: 'kiri-review', surface: 'desktop', component: 'Pane', requestId: 'kiri-review',
    props: { title: 'kiri review', isFocused: false, bodyColumns: 80 } as never })
  expect(await ui.find({ type: 'Text', text: /^b\.png · 600×800/ })).toBeDefined()
  const svg = await ui.find({ type: 'Svg' })
  const source = String((svg as { props?: { source?: unknown } } | undefined)?.props?.source ?? '')
  expect(source).toContain('viewBox="0 0 480 640"')
  expect(source).toContain('base64,QkJC')
  await ui.unmount()
})
