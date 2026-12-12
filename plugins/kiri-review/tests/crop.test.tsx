import { describe, expect, test } from 'claude-code/testing'

import { CHECKER, cropArgv, cropCommand, cropRect, cropSize, promptFor, rectArg } from '../hooks/register'
import { fakeKiri } from './fixtures/run'

const IMG = { path: '/w/a.jpg', width: 800, height: 600 }
const PANE = { component: 'Pane', requestId: 'kiri-review' } as const
const PROPS = { title: 'kiri review', isFocused: false, bodyColumns: 80 }

describe('切り抜く範囲', () => {
  test('辺の 15% の余白を付け、画像の中に収める', async () => {
    expect(cropRect({ x0: 200, y0: 100, x1: 400, y1: 300 }, IMG)).toEqual({ x: 170, y: 70, w: 260, h: 260 })
    // 小さい範囲でも 16 px は付ける
    expect(cropRect({ x0: 100, y0: 100, x1: 110, y1: 120 }, IMG)).toEqual({ x: 84, y: 84, w: 42, h: 52 })
    expect(cropRect({ x0: 0, y0: 500, x1: 800, y1: 600 }, IMG)).toEqual({ x: 0, y: 484, w: 800, h: 116 })
  })
  test('長辺を 512–1568 px に収める', async () => {
    expect(cropSize(260, 130)).toEqual({ w: 512, h: 256 })
    expect(cropSize(1000, 800)).toEqual({ w: 1000, h: 800 })
    expect(cropSize(4000, 2000)).toEqual({ w: 1568, h: 784 })
  })
})

describe('切り抜きの手順', () => {
  const c = { x0: 200, y0: 100, x1: 400, y1: 300 }
  test('kiri crop で余白を付けた範囲を切り出し、長辺をそろえてマゼンタに重ねる', async () => {
    expect(cropCommand(IMG, '/w/a.jpg', c, '/c/1.png')).toEqual([
      'kiri', 'crop', '/w/a.jpg', '--rect', '170,70,429,329', '--width', '512', '--height', '512', '--fit', 'exact',
      '--allow-upscale', '--background', '#ff00c8', '--flatten', '-o', '/c/1.png', '--force', '--json',
    ])
  })
  test('矩形は両端を含む x1,y1,x2,y2 で渡す', async () => {
    expect(rectArg({ x: 0, y: 0, w: 800, h: 600 })).toBe('0,0,799,599')
  })
  test('市松模様は --checker、範囲を省けば全体、品質は最後に足す', async () => {
    expect(cropArgv('/w/a.png', undefined, { w: 640, h: 640 }, '/c/p.jpg', CHECKER, { quality: 70 })).toEqual([
      'kiri', 'crop', '/w/a.png', '--width', '640', '--height', '640', '--allow-upscale', '--checker',
      '--quality', '70', '-o', '/c/p.jpg', '--force', '--json',
    ])
  })
})

describe('プロンプト', () => {
  const img = { ...IMG, preview: '', previewWidth: 1, previewHeight: 1, thumb: '', thumbWidth: 1, thumbHeight: 1, mtimeMs: 0 }
  const list = [
    { id: 3, path: '/w/a.jpg', x0: 200, y0: 100, x1: 400, y1: 300, text: '縁にトゲ' },
    { id: 4, path: '/w/a.jpg', x0: 0, y0: 0, x1: 800, y1: 600, text: '全体に暗い' },
  ]
  test('切り抜きのある行にだけパスを添える', async () => {
    const text = promptFor([img], list, new Map([[3, '/c/3.png']]))
    expect(text).toContain('1. x 200–400, y 100–300 px（横 25–50%、縦 17–50%）: 縁にトゲ\n   切り抜き: /c/3.png（Read で開いて確認できます）\n2. 画像全体: 全体に暗い\n')
    expect(text).toContain('各辺 15% の余白')
  })
  test('切り抜きが無ければ座標だけ', async () => {
    const text = promptFor([img], list)
    expect(text).not.toContain('切り抜き')
  })
})

test('送るときにコメントごとの切り抜きを書き、失敗した行は座標だけにする', async ($, on) => {
  const ran: string[][] = []
  on('fs.stat', () => ({ value: { kind: 'file', size: 1, mtimeMs: 1, isLink: false, realPath: '/w/out.png' } }) as never)
  on('fs.read', () => ({ value: { base64: 'QUJD' } }) as never)
  const kiri = fakeKiri(() => ({ w: 800, h: 600, alpha: true }))
  on('process.run', (_$, e) => {
    ran.push([...e.argv])
    // 2 つ目のコメントの切り抜きだけ失敗させる
    if (e.argv[1] === 'crop' && e.argv.some(a => a.includes('-2-'))) {
      return { value: { exitCode: 2, stdout: '{"error":{"code":"INVALID_BBOX","message":"boom"}}', stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
    }
    return kiri(e.argv)
  })
  on('ui.open', () => ({ value: { isPlaced: true } }) as never)
  on('ui.toast', () => ({ value: undefined }) as never)
  const sent: string[] = []
  on('prompt.submit', (_$, e) => {
    sent.push(e.text)
    return { text: e.text } as never
  })

  await $.command.run({ command: 'kiri-review', args: 'out.png' } as never)
  const ui = await $.ui.mount({ plugin: 'kiri-review', surface: 'desktop', ...PANE, props: PROPS as never })
  await ui.post({ path: '/w/out.png', x0: 0.25, y0: 0.25, x1: 0.5, y1: 0.5 })
  await ui.input({ key: 'comment', text: '縁にトゲ' })
  await ui.post({ path: '/w/out.png', x0: 0.5, y0: 0.5, x1: 0.75, y1: 0.75 })
  await ui.input({ key: 'comment', text: '影が濃い' })
  await ui.input({ key: 'comment', text: '全体に暗い' })
  await ui.press({ key: 'send' })

  expect(sent.length).toBe(1)
  const lines = sent[0]?.split('\n') ?? []
  const at = lines.findIndex(l => l.startsWith('1. x 200–400'))
  expect(lines[at + 1]).toMatch(/^ {3}切り抜き: .*\/\.cache\/crops\/\d+-1-out\.png（Read で開いて確認できます）$/)
  expect(lines[at + 2]).toMatch(/^2\. x 400–600.*: 影が濃い$/)
  expect(lines[at + 3]).toBe('3. 画像全体: 全体に暗い')
  // kiri crop でマゼンタに重ねる。画像全体のコメントは切り抜かない
  const crops = ran.filter(a => a[1] === 'crop' && a.some(x => x.includes('/.cache/crops/')))
  expect(crops).toHaveLength(2)
  expect(crops[0]).toEqual(expect.arrayContaining(['--background', '#ff00c8', '--flatten']))
  // macOS の道具は使わない
  expect(ran.some(a => a[0] === 'sips' || a[0] === 'osascript' || a[0] === 'qlmanage')).toBe(false)
  await ui.unmount()
})
