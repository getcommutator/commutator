# What every scene shares: a scene (scenes/<name>.py) names its beats, film.write turns them into
# script.json (the app's input, COMMUTATOR_CAPTURE_SCRIPT), pointer.json (for comp.py) and
# camera.json (one camera pose per frame, for render.py). The pointer and the camera follow
# critically damped springs, so they arrive without overshoot.
import json, math, random

FPS = 30
W, H = 1200, 800  # the window, in points (COMMUTATOR_CAPTURE_SIZE)


def plane(x, y):
    """A window point in render.py's plane units: -1..1 across, y up."""
    return (x / (W / 2) - 1, 1 - y / (H / 2))


def typing(text, at, seed=7):
    """Key events for `text` from `at` with a person's uneven rhythm; returns (events, end)."""
    rnd = random.Random(seed)
    out = []
    for ch in text:
        out.append({"at": at, "key": ch})
        at += rnd.randint(35, 85) + (90 if ch == " " and rnd.random() < 0.25 else 0)
    return out, at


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


def write(out, length, pointer, clicks, keys, shots):
    """pointer: [(ms, (x, y))] in window points; clicks: [ms]; keys: key events;
    shots: [(ms, elevation°, azimuth°, distance, focus, aim)], focus and aim in plane units."""
    ptr = spring(pointer, length, hz=1.6, zeta=1.0)
    cam = spring([(t, [el, az, d, *f, *a]) for t, el, az, d, f, a in shots], length, hz=0.7, zeta=1.0)
    events, trail, last = [], [], None
    for ms in range(0, length + 1, 33):
        x, y = (round(c, 1) for c in ptr[ms])
        trail.append({"at": ms, "x": x, "y": y})
        pressing = any(c - 60 <= ms <= c + 200 for c in clicks)  # a hand holds still to click
        if not pressing and (last is None or abs(x - last[0]) + abs(y - last[1]) > 0.5):
            events.append({"at": ms, "move": [x, y]}); last = (x, y)
    for c in clicks:
        pos = [round(v, 1) for v in ptr[c]]
        events += [{"at": c, "down": pos}, {"at": c + 90, "up": pos}]
    json.dump({"length": length, "fps": FPS, "events": events + keys}, open(f"{out}/script.json", "w"))
    json.dump({"pointer": trail, "clicks": clicks}, open(f"{out}/pointer.json", "w"))
    frames = [cam[min(length, round(i * 1000 / FPS))] for i in range(length * FPS // 1000 + 1)]
    json.dump(frames, open(f"{out}/camera.json", "w"))
    print(f"{length} ms · {len(frames)} frames")
