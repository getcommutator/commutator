#!/bin/sh
# The landing's stills (web/public/assets/<scene>.webp): one shot of the app, its window's chrome drawn in (comp.py)
# and laid on the desk under the films' lens (render.py). Needs what make.sh needs, and Google Chrome for `browser`.
#
#   playground/film/still.sh [browser|pr]
set -eu
scene=$1
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out="$root/target/film/still-$scene"
cd "$root"
rm -rf "$out"
mkdir -p "$out/frames"
shot="$out/frames/f-00000-000000.png"

# the shot, and the camera on it: elevation°, azimuth°, distance, then focus and aim as window points
case $scene in
  # The demo with the browser pane open on the landing's dev server (web/: npx astro dev). WebKit draws natively,
  # so the capture leaves the page blank: Chrome's shot of the page at the pane's size goes in its place.
  browser)
    curl -sf -o /dev/null http://localhost:4321/ || { echo "start the landing first: cd web && npx astro dev" >&2; exit 1; }
    cargo run -q -p commutator-client --example seed_desktop_demo -- "$out/demo"
    python3 - "$out/demo/ui-settings.json" <<'EOF'
import json, sys
path = sys.argv[1]
settings = json.load(open(path))
settings.update(appearance="light", surface="opaque", holidayTree=False, garland=False)
json.dump(settings, open(path, "w"), indent=2)
EOF
    cargo build -q -p commutator-ui --features appshots-fixture --example site-shot
    # open the pane (cmd-r), its Browser, then the address
    python3 - "$out/script.json" <<'EOF'
import json, sys
ev = [{"at": 500, "key": "cmd-r"}]
for at, (x, y) in [(1300, (1264, 493)), (2300, (1200, 57))]:
    ev += [{"at": at - 100, "move": [x, y]}, {"at": at, "down": [x, y]}, {"at": at + 90, "up": [x, y]}]
at = 2700
for ch in "localhost:4321":
    ev.append({"at": at, "key": ch}); at += 40
ev.append({"at": at + 200, "key": "enter"})
json.dump({"length": 6000, "fps": 2, "events": ev}, open(sys.argv[1], "w"))
EOF
    env COMMUTATOR_OPEN_CHAT=chat-veil COMMUTATOR_MOCK_RUNS=1 \
      COMMUTATOR_CAPTURE_WINDOW="$out/unused.png" COMMUTATOR_CAPTURE_FRAMES="$out/rec" \
      COMMUTATOR_CAPTURE_SCRIPT="$out/script.json" COMMUTATOR_CAPTURE_SIZE=1600x1000 \
      target/debug/examples/site-shot "$out/demo"
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" --headless=new --hide-scrollbars \
      --force-prefers-reduced-motion --force-device-scale-factor=2 --window-size=670,923 \
      --virtual-time-budget=4000 --screenshot="$out/page.png" http://localhost:4321/ 2>/dev/null || test -s "$out/page.png"
    magick "$out/rec/$(ls "$out/rec" | tail -1)" "$out/page.png" -geometry +1860+154 -composite "$shot"
    pose="41 -24 4.4 1180 200 1120 380" ;;
  # The pull request board's fixture (real engine and gh) on one of this repository's pull requests.
  pr)
    cargo build -q -p commutator-ui --features pull-request-fixture --example pull-request-fixture
    target/debug/examples/pull-request-fixture "$out/shots" getcommutator/commutator 4
    cp "$out/shots/11-summary-light.png" "$shot"
    pose="41 -24 4.4 1020 260 960 420" ;;
  *) echo "unknown still: $scene" >&2; exit 1 ;;
esac

# one frame for comp.py (no pointer) and one pose for render.py
python3 - "$out" $pose <<'EOF'
import json, sys
from PIL import Image
out, (el, az, dist, fx, fy, ax, ay) = sys.argv[1], map(float, sys.argv[2:])
w, h = (v / 2 for v in Image.open(f"{out}/frames/f-00000-000000.png").size)  # window points
plane = lambda x, y: (x / (w / 2) - 1, 1 - y / (h / 2))
json.dump({"pointer": [{"at": 0, "x": -100, "y": -100}], "clicks": []}, open(f"{out}/pointer.json", "w"))
json.dump([[el, az, dist, *plane(fx, fy), *plane(ax, ay)]], open(f"{out}/camera.json", "w"))
EOF
python3 "$here/comp.py" "$out"
FILM_SIZE=1600x832 blender -b -P "$here/render.py" -- "$out/comp" "$out"
magick "$out/f-0001.png" -quality 82 "$root/web/public/assets/$scene.webp"
ls -l "$root/web/public/assets/$scene.webp"
