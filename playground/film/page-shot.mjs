// A page as the browser pane shows it, for the stills: Chrome (headless, reduced motion) at the pane's size, and
// with --pick, the app's own annotation picker (crates/ui/src/browser/annotate.js) started and a real click on the
// point, so the page carries a picked element as it does in the app.
//
//   node page-shot.mjs <url> <out.png> <width> <height> [--pick x y]
import { spawn } from 'node:child_process'
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'

const [url, out, width, height, flag, px, py] = process.argv.slice(2)
const here = dirname(fileURLToPath(import.meta.url))
const profile = mkdtempSync(join(tmpdir(), 'page-shot-'))
const chrome = spawn('/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  ['--headless=new', '--hide-scrollbars', '--remote-debugging-port=0', `--user-data-dir=${profile}`, 'about:blank'])
const endpoint = await new Promise((ok, fail) => {
  let log = ''
  chrome.stderr.on('data', d => { log += d; const m = log.match(/ws:\/\/\S+/); if (m) ok(m[0]) })
  chrome.on('exit', () => fail(new Error(log)))
})

const ws = new WebSocket(endpoint)
await new Promise(ok => ws.addEventListener('open', ok))
let id = 0
const waiting = new Map(), events = []
ws.addEventListener('message', ({ data }) => {
  const msg = JSON.parse(data)
  if (msg.id && waiting.has(msg.id)) { waiting.get(msg.id)(msg); waiting.delete(msg.id) } else events.push(msg)
})
const send = (method, params = {}, sessionId) => new Promise((ok, fail) => {
  const n = ++id
  waiting.set(n, m => m.error ? fail(new Error(`${method}: ${m.error.message}`)) : ok(m.result))
  ws.send(JSON.stringify({ id: n, method, params, sessionId }))
})
const sleep = ms => new Promise(ok => setTimeout(ok, ms))

const { targetId } = await send('Target.createTarget', { url: 'about:blank' })
const { sessionId: s } = await send('Target.attachToTarget', { targetId, flatten: true })
await send('Emulation.setDeviceMetricsOverride', { width: +width, height: +height, deviceScaleFactor: 2, mobile: false }, s)
await send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] }, s)
await send('Page.enable', {}, s)
await send('Page.navigate', { url }, s)
while (!events.some(e => e.method === 'Page.loadEventFired')) await sleep(100)
await sleep(1500)

if (flag === '--pick') {
  // the app's light palette (annotate.rs `palette`)
  const palette = { accent: '#1a1a1aff', surface: '#ffffffff', border: '#e4e4e4ff', text: '#1a1a1aff',
    muted: '#6b6b6bff', faint: '#9b9b9bff', chip: '#00000017', dark: false }
  const script = readFileSync(join(here, '../../crates/ui/src/browser/annotate.js'), 'utf8')
  await send('Runtime.evaluate', { expression: `${script}\n;window.__commutatorAnnotator.start(1, ${JSON.stringify(palette)})` }, s)
  const at = { x: +px, y: +py, button: 'left', clickCount: 1 }
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', ...at, button: 'none' }, s)
  await sleep(300)
  await send('Input.dispatchMouseEvent', { type: 'mousePressed', ...at }, s)
  await send('Input.dispatchMouseEvent', { type: 'mouseReleased', ...at }, s)
  await sleep(300)
  // as the app's poll does: take the pick, then number its marker as the composer's chip
  const { result } = await send('Runtime.evaluate', { expression: 'window.__commutatorAnnotator.take(1)' }, s)
  const pick = JSON.parse(result.value || '{}').picks?.[0]
  if (!pick) throw new Error(`nothing picked at ${px},${py}: ${result.value}`)
  await send('Runtime.evaluate', { expression: `window.__commutatorAnnotator.label(${pick.marker}, 1)` }, s)
  await sleep(600)
}

const { data } = await send('Page.captureScreenshot', { format: 'png' }, s)
writeFileSync(out, Buffer.from(data, 'base64'))
ws.close(); chrome.kill(); await sleep(300); rmSync(profile, { recursive: true, force: true })
