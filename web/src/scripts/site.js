const repo = 'https://api.github.com/repos/getcommutator/commutator'

// The hero button offers this machine's build; the row's own button is the fallback link until the API answers.
const ua = navigator.userAgent
// Phones get the phone section.
const os = /iPhone|iPad|Android/.test(ua) ? null : /Mac/.test(ua) ? 'macos' : /Windows/.test(ua) ? 'windows' : /Linux|X11/.test(ua) ? 'linux' : null
const hero = document.getElementById('hero-download')
if (/iPhone|iPad|Android/.test(ua)) {
  hero.textContent = 'Get the app'
  hero.href = '#phone'
} else if (os) {
  hero.dataset.downloadOs = os
  hero.textContent = 'Download for ' + { macos: 'macOS', windows: 'Windows', linux: 'Linux' }[os]
  hero.href = document.querySelector(`[data-os="${os}"]`).href
}


// Point each download at the newest release that has its file; without the API the links open the releases page.
fetch(repo + '/releases?per_page=10')
  .then(r => r.ok ? r.json() : [])
  .then(releases => {
    releases = releases.filter(r => !r.draft && !r.prerelease)
    if (!releases.length) return
    const v = document.querySelector('.version')
    v.textContent = 'Latest release: ' + releases[0].tag_name + '.'
    v.hidden = false
    for (const a of document.querySelectorAll('[data-asset]')) {
      const re = new RegExp(a.dataset.asset)
      for (const r of releases) {
        const f = r.assets.find(f => re.test(f.name))
        if (f) { a.href = f.browser_download_url; a.title = f.name + ', ' + Math.round(f.size / 1e6) + ' MB'; break }
      }
    }
    if (os) hero.href = document.querySelector(`[data-os="${os}"]`).href
  })
  .catch(() => {})

fetch(repo)
  .then(r => r.ok ? r.json() : null)
  .then(j => {
    if (!j || !j.stargazers_count) return
    const s = document.querySelector('.gh-stars')
    s.textContent = '★ ' + (j.stargazers_count >= 1000 ? (j.stargazers_count / 1000).toFixed(1) + 'k' : j.stargazers_count)
    s.hidden = false
  })
  .catch(() => {})

// A headline is split into its two lines' words, so the CSS can light the first line and raise the second word by
// word; the heading keeps its text for a screen reader as a label.
for (const h of document.querySelectorAll('.head h1, .head h2')) {
  const lines = [h.firstElementChild.textContent, h.lastChild.textContent].map(t => t.trim().split(/\s+/))
  h.setAttribute('aria-label', lines.flat().join(' '))
  h.textContent = ''
  lines.forEach((words, n) => {
    const line = h.appendChild(document.createElement('span'))
    line.className = n ? 'ans' : 'dim'
    line.ariaHidden = 'true'
    words.forEach((word, i) => {
      const w = line.appendChild(document.createElement('span'))
      w.className = 'w'
      w.style.setProperty('--i', i)
      w.textContent = word + ' '
    })
  })
}

// Ordered dither, the page's one texture: a canvas is cut into cells and a cell is lit where `value` (0..1 at the
// cell, given its place as fractions of the canvas and as cell indices) passes the 4×4 Bayer threshold.
const bayer = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5]
function dither(canvas, cell, color, value) {
  const dpr = devicePixelRatio || 1
  const w = canvas.clientWidth, h = canvas.clientHeight
  if (!w || !h) return
  canvas.width = w * dpr; canvas.height = h * dpr
  const c = canvas.getContext('2d')
  c.scale(dpr, dpr)
  c.fillStyle = color
  for (let j = 0; j * cell < h; j++)
    for (let i = 0; i * cell < w; i++)
      if (value(i * cell / w, j * cell / h, i, j) > (bayer[(j & 3) * 4 + (i & 3)] + 0.5) / 16)
        c.fillRect(i * cell, j * cell, cell - 1, cell - 1)
}

// A card's field: slow waves that thin out towards the middle, where the card's content lies. Each card gets its own
// phase, so no two look alike.
function drawFields() {
  document.querySelectorAll('.dither').forEach((canvas, n) => {
    dither(canvas, 3, css('--field'), (x, y) => {
      const edge = Math.max(Math.abs(x - 0.5), Math.abs(y - 0.5)) * 2
      const wave = 0.5 + 0.5 * Math.sin(x * 6 + n * 1.7 + Math.sin(y * 5 + n) * 2.2)
      return edge * edge * (0.25 + 0.6 * wave)
    })
  })
}

// The footer's name: the word is drawn small, one pixel per cell, and each covered cell is dithered, dense on the
// left and thinning to the right. The canvas takes the word's height less its descender, so the page ends mid-letter.
const mark = document.querySelector('.wordmark')
function drawMark() {
  const cell = mark.clientWidth < 700 ? 3 : 5
  const cols = Math.floor(mark.clientWidth / cell)
  const small = document.createElement('canvas')
  const sc = small.getContext('2d', { willReadFrequently: true })
  sc.font = '600 100px Inter, system-ui, sans-serif'
  sc.letterSpacing = '-4px'
  const size = 100 * cols / sc.measureText('Commutator').width
  const rows = Math.ceil(size * 0.86)
  small.width = cols; small.height = rows
  sc.font = `600 ${size}px Inter, system-ui, sans-serif`
  sc.letterSpacing = -0.04 * size + 'px'
  sc.fillText('Commutator', 0, size * 0.76)
  const alpha = sc.getImageData(0, 0, cols, rows).data
  mark.style.height = rows * cell + 'px'
  dither(mark, cell, css('--mark'), (x, y, i, j) => i < cols && j < rows && alpha[(j * cols + i) * 4 + 3] > 127 ? 0.97 - 0.6 * x : 0)
}

// The hero's field: scattered dots, a few at the top, thickening towards the capture below. A hash of the cell, not
// the Bayer matrix, decides each one, so they fall loose instead of in a grid.
const heroField = document.querySelector('.hero-field')
function drawHero() {
  dither(heroField, 4, css('--field'), (x, y, i, j) => {
    const r = Math.abs(Math.sin(i * 12.9898 + j * 78.233) * 43758.5453) % 1
    return r < 0.01 + 0.6 * y ** 9 ? 1 : 0
  })
}

// The canvases take their colours from the theme's tokens, and are drawn again when the system theme flips.
function css(name) { return getComputedStyle(document.documentElement).getPropertyValue(name).trim() }
function draw() { drawHero(); drawFields(); drawMark() }
document.fonts ? document.fonts.ready.then(draw) : draw()
addEventListener('resize', draw)
matchMedia('(prefers-color-scheme: light)').addEventListener('change', draw)

// The films and stills (playground/film), drawn through a shader as if filmed off a monitor: the lens's colour fringe
// widening to the edges, the screen's RGB stripes and every other row a shade darker (each averaging out, so the picture
// keeps its brightness), a soft dark band rolling down, and a fresh grain each frame. Without WebGL2 the plain video or
// image shows; under reduced motion a film holds its first frame and a still stays plain.
document.querySelectorAll('.film').forEach(filmShader)
function filmShader(box) {
  const media = box.querySelector('video, img'), canvas = box.querySelector('canvas')
  const video = media.tagName === 'VIDEO' ? media : null
  // a film recorded in both schemes: <source media> picks the video, this its poster. ponytail: picked once on
  // load, so a scheme switch mid-visit keeps the film it started with until a reload
  if (video?.dataset.posterDark && matchMedia('(prefers-color-scheme: dark)').matches) video.poster = video.dataset.posterDark
  // a <picture> swaps its image when the scheme changes: upload the new one
  if (!video) media.addEventListener('load', () => box.classList.remove('live'))
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) { video?.removeAttribute('autoplay'); video?.pause(); return }
  const gl = canvas.getContext('webgl2', { alpha: false, antialias: false })
  if (!gl) return
  const shader = (type, src) => { const s = gl.createShader(type); gl.shaderSource(s, src); gl.compileShader(s); return s }
  const prog = gl.createProgram()
  gl.attachShader(prog, shader(gl.VERTEX_SHADER, `#version 300 es
    in vec2 pos; out vec2 uv;
    uniform vec2 cover;
    void main() { uv = (pos * vec2(0.5, -0.5)) * cover + 0.5; gl_Position = vec4(pos, 0.0, 1.0); }`))
  gl.attachShader(prog, shader(gl.FRAGMENT_SHADER, `#version 300 es
    precision highp float;
    in vec2 uv; out vec4 color;
    uniform sampler2D frame;
    uniform float time, seed, rows;
    float grain(vec2 p) {
      p = fract(p * vec2(0.1031, 0.1030));
      p += dot(p, p.yx + 33.33);
      return fract((p.x + p.y) * p.x);
    }
    void main() {
      vec2 spread = (uv - 0.5) * 0.002;
      vec3 c = vec3(texture(frame, uv + spread).r, texture(frame, uv).g, texture(frame, uv - spread).b);
      vec2 px = floor(gl_FragCoord.xy);
      float col = mod(px.x, 3.0);
      c *= mix(vec3(1.0), 3.0 * vec3(col == 0.0, col == 1.0, col == 2.0), 0.06);
      c *= 1.0 + 0.03 * (0.5 - mod(px.y, 2.0));
      float y = fract(1.0 - gl_FragCoord.y / rows - time / 8.0);
      c *= 1.0 - 0.04 * exp(-pow((y - 0.5) * 5.0, 2.0));
      vec2 q = px + seed * vec2(97.3, 61.1);
      c += (grain(q) + grain(q + vec2(41.7, 23.9)) - 1.0) * 0.045;
      color = vec4(c, 1.0);
    }`))
  gl.linkProgram(prog)
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) return
  gl.useProgram(prog)
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer())
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW)
  const pos = gl.getAttribLocation(prog, 'pos')
  gl.enableVertexAttribArray(pos)
  gl.vertexAttribPointer(pos, 2, gl.FLOAT, false, 0, 0)
  gl.bindTexture(gl.TEXTURE_2D, gl.createTexture())
  for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]])
    gl.texParameteri(gl.TEXTURE_2D, k, v)
  const u = n => gl.getUniformLocation(prog, n)
  const [time, seed, rows, cover] = [u('time'), u('seed'), u('rows'), u('cover')]

  // drawn only while on screen, at most 30 times a second
  let visible = false, last = 0
  new IntersectionObserver(([e]) => {
    visible = e.isIntersecting
    if (video) visible ? video.play().catch(() => {}) : video.pause()
    if (visible) requestAnimationFrame(frame)
  }).observe(box)
  function frame(now) {
    if (!visible) return
    requestAnimationFrame(frame)
    if (now - last < 33 || (video ? video.readyState < 2 : !media.naturalWidth)) return
    last = now
    const dpr = Math.min(devicePixelRatio || 1, 2)
    const w = Math.round(canvas.clientWidth * dpr), h = Math.round(canvas.clientHeight * dpr)
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w; canvas.height = h; gl.viewport(0, 0, w, h)
      // the part of the frame the box shows, as CSS's object-fit: cover crops it
      const r = (w / h) / (video ? video.videoWidth / video.videoHeight : media.naturalWidth / media.naturalHeight)
      r > 1 ? gl.uniform2f(cover, 1, 1 / r) : gl.uniform2f(cover, r, 1)
    }
    // a still is uploaded once; only the grain and the band move over it
    if (video || !box.classList.contains('live')) gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, gl.RGB, gl.UNSIGNED_BYTE, media)
    gl.uniform1f(time, now / 1000)
    gl.uniform1f(seed, Math.random() * 100)
    gl.uniform1f(rows, h)
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4)
    box.classList.add('live')
  }
}
