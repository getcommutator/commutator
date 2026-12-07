# The film's script. The pointer springs to the composer and clicks, a prompt is typed and sent, then
# the pointer springs to the sidebar and opens another chat. The camera holds its angle and the focus
# springs from beat to beat.
# Writes script.json (the app's input, COMMUTATOR_CAPTURE_SCRIPT), pointer.json (for compositing)
# and camera.json (one camera pose per frame, for Blender).
import json, math, random, sys

OUT = sys.argv[1]
random.seed(7)
FPS = 30
TEXT = "Walk me through the streaming pipeline and run the tests"
COMPOSER, PINNED = (470, 736), (130, 235)  # window points

# the beats, each from the one before
CLICK1 = 1000
TYPE_AT = 1650
typed, at = [], TYPE_AT
for ch in TEXT:
    typed.append({"at": at, "key": ch})
    at += random.randint(35, 85) + (90 if ch == " " and random.random() < 0.25 else 0)
SEND_AT = at + 250
TO_SIDEBAR = SEND_AT + 1500
CLICK2 = TO_SIDEBAR + 800
LENGTH = CLICK2 + 2600

POINTER = [(0, (1010, 380)), (200, COMPOSER), (TO_SIDEBAR, PINNED)]
CLICKS = [CLICK1, CLICK2]
# camera: (from ms, elevation°, azimuth°, distance, focus, aim) — points in plane units, -1..1.
# The angle barely moves; the focus does the telling.
SHOTS = [
    (0, 40, -28, 6.2, (-0.55, 0.35), (-0.55, 0.35)),                # the window, lights first
    (500, 39, -26, 5.9, (-0.05, -0.82), (-0.25, -0.15)),            # the composer
    (SEND_AT + 150, 40, -27, 6.0, (0.15, 0.25), (-0.15, 0.05)),     # the reply streams in
    (TO_SIDEBAR - 100, 40, -29, 6.0, (-0.78, 0.41), (-0.4, 0.15)),  # the sidebar
    (CLICK2 + 300, 39, -26, 5.9, (0.1, -0.45), (-0.15, -0.15)),     # the chat it opened
]

def spring(keys, length, hz, zeta, step=1):
    """Each value follows a damped spring towards the current key's target; samples every ms."""
    w = 2 * math.pi * hz
    x = list(keys[0][1]); v = [0.0] * len(x)
    out, k = [], 0
    for ms in range(0, length + 1, step):
        while k + 1 < len(keys) and keys[k + 1][0] <= ms:
            k += 1
        target = keys[k][1]
        for i in range(len(x)):
            a = -w * w * (x[i] - target[i]) - 2 * zeta * w * v[i]
            v[i] += a * step / 1000
            x[i] += v[i] * step / 1000
        out.append(list(x))
    return out

ptr = spring(POINTER, LENGTH, hz=1.6, zeta=1.0)
cam = spring([(t, [el, az, d, *f, *a]) for t, el, az, d, f, a in SHOTS], LENGTH, hz=0.7, zeta=1.0)

events, pointer, last = [], [], None
for ms in range(0, LENGTH + 1, 33):
    x, y = (round(c, 1) for c in ptr[ms])
    pointer.append({"at": ms, "x": x, "y": y})
    pressing = any(c - 60 <= ms <= c + 200 for c in CLICKS)  # a hand holds still to click
    if not pressing and (last is None or abs(x - last[0]) + abs(y - last[1]) > 0.5):
        events.append({"at": ms, "move": [x, y]}); last = (x, y)
for c in CLICKS:
    pos = [round(v, 1) for v in ptr[c]]
    events += [{"at": c, "down": pos}, {"at": c + 90, "up": pos}]
events += typed + [{"at": SEND_AT, "key": "enter"}]

json.dump({"length": LENGTH, "fps": FPS, "events": events}, open(f"{OUT}/script.json", "w"))
json.dump({"pointer": pointer, "clicks": CLICKS}, open(f"{OUT}/pointer.json", "w"))
frames = [cam[min(LENGTH, round(i * 1000 / FPS))] for i in range(LENGTH * FPS // 1000 + 1)]
json.dump(frames, open(f"{OUT}/camera.json", "w"))
print(f"send {SEND_AT} · sidebar click {CLICK2} · length {LENGTH} · {len(frames)} frames")
