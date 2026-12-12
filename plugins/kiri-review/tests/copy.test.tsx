import { describe, expect, test } from 'claude-code/testing'

import { copyImageArgv, copyImageLinuxArgv } from '../hooks/register'
import { fakeKiri } from './fixtures/run'

const PANE = { component: 'Pane', requestId: 'kiri-review' } as const
const PROPS = { title: 'kiri review', isFocused: false, bodyColumns: 80 }

describe('クリップボードに入れる形式', () => {
  test('JPEG は JPEG、PNG は透過を残して PNGf、パスは引数で渡す', async () => {
    expect(copyImageArgv('/w/a b.JPG').join(' ')).toContain('as JPEG picture')
    expect(copyImageArgv('/w/a.png').join(' ')).toContain('«class PNGf»')
    expect(copyImageArgv('/w/a.png').at(-1)).toBe('/w/a.png')
    expect(copyImageArgv('/w/a.webp', '/c/clipboard.png').at(-1)).toBe('/c/clipboard.png')
  })
  test('Linux は PNG を wl-copy か xclip で入れる（パスは引数で渡す）', async () => {
    const [wl, x] = copyImageLinuxArgv('/c/a b.png')
    expect(wl).toEqual(['sh', '-c', 'exec wl-copy --type image/png < "$1"', 'sh', '/c/a b.png'])
    expect(x).toEqual(['xclip', '-selection', 'clipboard', '-t', 'image/png', '-i', '/c/a b.png'])
  })
})

test('画像をコピーを押すと、表示中の元画像をクリップボードへ入れる', async ($, on) => {
  const ran: string[][] = []
  on('fs.stat', () => ({ value: { kind: 'file', size: 1, mtimeMs: 1, isLink: false, realPath: '/w/out.png' } }) as never)
  on('fs.read', () => ({ value: { base64: 'QUJD' } }) as never)
  const kiri = fakeKiri(() => 'pixelWidth: 800\n  pixelHeight: 600')
  on('process.run', (_$, e) => {
    ran.push([...e.argv])
    return kiri(e.argv)
  })
  on('ui.open', () => ({ value: { isPlaced: true } }) as never)
  const toasts: string[] = []
  on('ui.toast', (_$, e) => {
    toasts.push(String((e as { text?: string }).text ?? ''))
    return { value: undefined } as never
  })
  await $.command.run({ command: 'kiri-review', args: 'out.png' } as never)
  const ui = await $.ui.mount({ plugin: 'kiri-review', surface: 'desktop', ...PANE, props: PROPS as never })
  await ui.press({ key: 'copy' })
  const osa = ran.filter(a => a[0] === 'osascript')
  expect(osa.length).toBe(1)
  expect(osa[0]?.at(-1)).toBe('/w/out.png')
  expect(toasts.some(t => t.includes('out.png をクリップボードにコピーしました'))).toBe(true)
  await ui.unmount()
})

test('osascript が無ければ、PNG にして wl-copy か xclip で入れる', async ($, on) => {
  const ran: string[][] = []
  on('fs.stat', () => ({ value: { kind: 'file', size: 1, mtimeMs: 1, isLink: false, realPath: '/w/out.webp' } }) as never)
  on('fs.read', () => ({ value: { base64: 'QUJD' } }) as never)
  const kiri = fakeKiri(() => 'pixelWidth: 800\n  pixelHeight: 600')
  const missing = { value: { exitCode: 127, stdout: '', stderr: 'not found', isStdoutTruncated: false, isStderrTruncated: false } }
  on('process.run', (_$, e) => {
    ran.push([...e.argv])
    if (e.argv[0] === 'osascript' || e.argv[0] === 'sh') return missing
    return kiri(e.argv)
  })
  on('ui.open', () => ({ value: { isPlaced: true } }) as never)
  on('ui.toast', () => ({ value: undefined }) as never)
  await $.command.run({ command: 'kiri-review', args: 'out.webp' } as never)
  const ui = await $.ui.mount({ plugin: 'kiri-review', surface: 'desktop', ...PANE, props: PROPS as never })
  await ui.press({ key: 'copy' })
  const convert = ran.find(a => a[1] === 'convert')
  expect(convert?.slice(0, 3)).toEqual(['kiri', 'convert', '/w/out.webp'])
  const png = convert?.[convert.indexOf('-o') + 1] ?? ''
  expect(png).toMatch(/\/\.cache\/clipboard\.png$/)
  expect(ran.at(-1)).toEqual(['xclip', '-selection', 'clipboard', '-t', 'image/png', '-i', png])
  await ui.unmount()
})
