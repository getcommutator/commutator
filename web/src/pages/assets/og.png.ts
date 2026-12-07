// The Open Graph card, drawn at build time: the name, the headline and the film's first frame on the site's near
// black. Satori lays it out to SVG, sharp makes the PNG. Builds to /assets/og.png (src/layouts/Base.astro links it).
import type { APIRoute } from 'astro'
import { readFile } from 'node:fs/promises'
import satori from 'satori'
import sharp from 'sharp'

const W = 1200, H = 630
const font = (weight: number) => readFile(`node_modules/@fontsource/inter/files/inter-latin-${weight}-normal.woff`)
// satori reads PNG, not WebP
const png = async (path: string) =>
  'data:image/png;base64,' + (await sharp(await readFile(path)).png().toBuffer()).toString('base64')

// satori takes React-shaped nodes: { type, props: { style, src, children } }
const el = (type: string, props: Record<string, unknown>, ...children: unknown[]) =>
  ({ type, props: { ...props, children: children.length === 1 ? children[0] : children } })

export const GET: APIRoute = async () => {
  const [icon, poster] = await Promise.all([png('public/assets/icon.png'), png('public/assets/film-poster.webp')])
  const card = el('div', { style: { display: 'flex', width: W, height: H, background: '#0e0e0e', position: 'relative', overflow: 'hidden' } },
    el('img', { src: poster, style: { position: 'absolute', left: 640, top: 150, width: 820, height: 512, borderRadius: 18, border: '1px solid #2a2a2a' } }),
    el('div', { style: { display: 'flex', flexDirection: 'column', padding: '64px 0 0 72px', width: 540 } },
      el('div', { style: { display: 'flex', alignItems: 'center', gap: 14, color: '#fafafa', fontSize: 28, fontWeight: 600 } },
        el('img', { src: icon, style: { width: 44, height: 44, borderRadius: 11 } }), 'Commutator'),
      el('div', { style: { marginTop: 56, color: '#fafafa', fontSize: 60, fontWeight: 600, lineHeight: 1.05, letterSpacing: '-0.03em' } },
        'The open-source workspace for coding agents'),
      el('div', { style: { marginTop: 28, color: '#8f8f8f', fontSize: 24, lineHeight: 1.35 } },
        'Claude Code, Codex, Cursor and more, on your machines, from the desk or the phone.')))
  const svg = await satori(card as any, {
    width: W, height: H,
    fonts: [
      { name: 'Inter', data: await font(400), weight: 400, style: 'normal' },
      { name: 'Inter', data: await font(600), weight: 600, style: 'normal' },
    ],
  })
  const image = await sharp(Buffer.from(svg)).png().toBuffer()
  return new Response(new Uint8Array(image), { headers: { 'Content-Type': 'image/png' } })
}
