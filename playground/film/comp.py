# Resample the recorded frames (f-<n>-<ms>.png, irregular) to an even 30 fps and draw the pointer,
# which the OS draws and the capture misses. python3 comp.py <film dir>
import bisect, json, os, sys
from PIL import Image, ImageDraw, ImageFilter

D = sys.argv[1]
FPS, SCALE = 30, 2  # capture pixels per window point
frames = sorted((int(f.split('-')[2][:-4]), f) for f in os.listdir(f'{D}/frames') if f.endswith('.png'))
# a frame shot while the window manager had the window stretched is another size: drop it
from collections import Counter
sizes = {f: Image.open(f'{D}/frames/{f}').size for _, f in frames}
size = Counter(sizes.values()).most_common(1)[0][0]
frames = [(t, f) for t, f in frames if sizes[f] == size]
times = [t for t, _ in frames]
p = json.load(open(f'{D}/pointer.json'))
pts = p['pointer']; clicks = p['clicks']
length = times[-1]

# a macOS-like arrow: black, white rim, soft shadow; drawn at 4x and shrunk for clean edges
def arrow(size):
    k = 4 * size / 24
    shape = [(0, 0), (0, 17), (4.2, 13.2), (7, 19.6), (9.6, 18.5), (6.9, 12.3), (12.4, 12.3)]
    sh = [(x * k + 6 * k, y * k + 6 * k) for x, y in shape]
    img = Image.new('RGBA', (int(28 * k), int(30 * k)))
    shadow = Image.new('RGBA', img.size)
    ImageDraw.Draw(shadow).polygon([(x + 1.2 * k, y + 2 * k) for x, y in sh], fill=(0, 0, 0, 90))
    img.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(2 * k)))
    d = ImageDraw.Draw(img)
    d.polygon(sh, fill='white')
    inner = [(x * k * 0.82 + 6 * k + 1.1 * k, y * k * 0.82 + 6 * k + 2.4 * k) for x, y in shape]
    d.polygon(inner, fill='black')
    return img.resize((img.width // 4, img.height // 4), Image.LANCZOS), 6 * k / 4

ARROW, TIP = arrow(24 * SCALE)

# the window's traffic lights: native, so the capture misses them; drawn where the hero has them
# (12 pt across, centres 20 pt apart from 20 pt in), at 4x and shrunk for clean edges
def traffic_lights():
    k = 4 * SCALE
    img = Image.new('RGBA', (80 * k, 40 * k))
    d = ImageDraw.Draw(img)
    for i, c in enumerate([(255, 95, 88), (254, 188, 49), (39, 200, 64)]):
        cx, cy, r = (20 + 20 * i) * k, 20 * k, 6 * k
        d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=c + (255,), outline=(0, 0, 0, 28), width=k // 2)
    return img.resize((img.width // 4, img.height // 4), Image.LANCZOS)
LIGHTS = traffic_lights()

# the window's own edge, which macOS draws: rounded corners (the desk shows through) and a hairline
DESK = tuple(bytes.fromhex(os.environ.get('FILM_DESK', 'fdfdfd')))  # render.py's desk (FILM_DESK, sRGB hex)
def window_edge(size, radius=12, line=0.5):
    k = 4
    w, h = size[0] * k, size[1] * k
    r, lw = radius * SCALE * k, max(1, int(line * SCALE * k))
    inside = Image.new('L', (w, h), 0)
    ImageDraw.Draw(inside).rounded_rectangle([0, 0, w - 1, h - 1], r, fill=255)
    rim = Image.new('L', (w, h), 0)
    ImageDraw.Draw(rim).rounded_rectangle([0, 0, w - 1, h - 1], r, outline=255, width=lw)
    edge = Image.new('RGBA', (w, h), DESK + (0,))
    edge.putalpha(Image.eval(inside, lambda v: 255 - v))
    line_layer = Image.new('RGBA', (w, h), (0, 0, 0, 0))
    line_layer.putalpha(Image.eval(rim, lambda v: v * 32 // 255))
    edge.alpha_composite(line_layer)
    return edge.resize(size, Image.LANCZOS)
EDGE = None
os.makedirs(f'{D}/comp', exist_ok=True)
for i in range(int(length / 1000 * FPS) + 1):
    t = i * 1000 / FPS
    src = frames[max(0, bisect.bisect_right(times, t) - 1)][1]
    img = Image.open(f'{D}/frames/{src}').convert('RGBA')
    img.alpha_composite(LIGHTS, (0, 0))
    EDGE = EDGE or window_edge(img.size)
    img.alpha_composite(EDGE)
    q = min(pts, key=lambda q: abs(q['at'] - t))
    x, y = q['x'] * SCALE, q['y'] * SCALE
    a = ARROW
    down = max((c for c in clicks if c <= t), default=None)
    if down is not None and t <= down + 210:  # pressed: the arrow dips a touch
        a = ARROW.resize((int(ARROW.width * 0.9), int(ARROW.height * 0.9)), Image.LANCZOS)
    if down is not None and t <= down + 450:  # a soft ring spreads from the click
        r = (t - down) / 450
        ring = Image.new('RGBA', img.size)
        R = 10 * SCALE + 26 * SCALE * r
        ImageDraw.Draw(ring).ellipse([x - R, y - R, x + R, y + R], outline=(0, 0, 0, int(70 * (1 - r))), width=2 * SCALE)
        img.alpha_composite(ring)
    tip = TIP * a.width / ARROW.width
    img.alpha_composite(a, (int(x - tip), int(y - tip)))
    img.convert('RGB').save(f'{D}/comp/c-{i + 1:04d}.png')
print(i + 1, 'frames')
