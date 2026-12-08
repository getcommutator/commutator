#!/bin/sh
# The landing's stills (web/public/assets/<scene>.webp): one shot of the app, its window's chrome drawn in (comp.py)
# and laid on the desk under the films' lens (render.py). Needs what make.sh needs, and Google Chrome and Node for `browser`.
#
#   [THEME=dark] playground/film/still.sh [browser|pr|turn]
#
# THEME=dark shoots the app dark into <scene>-dark.webp (pr takes the fixture's dark summary).
set -eu
scene=$1
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
theme=${THEME:-light}
sfx=; [ "$theme" = light ] || sfx="-$theme"
# the desk under the window: the landing's card in the dark scheme
if [ "$theme" = dark ]; then export FILM_DESK=10120f; fi
out="$root/target/film/still-$scene$sfx"
cd "$root"
rm -rf "$out"
mkdir -p "$out/frames"
shot="$out/frames/f-00000-000000.png"

# The demo workspace ($theme, opaque, no holiday dressing) recorded in site-shot while script.json plays.
demo() {
  cargo run -q -p commutator-client --example seed_desktop_demo -- "$out/demo"
  python3 - "$out/demo/ui-settings.json" "$theme" <<'EOF'
import json, sys
path = sys.argv[1]
settings = json.load(open(path))
settings.update(appearance=sys.argv[2], surface="opaque", holidayTree=False, garland=False)
json.dump(settings, open(path, "w"), indent=2)
EOF
  cargo build -q -p commutator-ui --features appshots-fixture --example site-shot
}
record() {  # <chat> <window size>
  env COMMUTATOR_OPEN_CHAT="$1" COMMUTATOR_MOCK_RUNS=1 \
    COMMUTATOR_CAPTURE_WINDOW="$out/unused.png" COMMUTATOR_CAPTURE_FRAMES="$out/rec" \
    COMMUTATOR_CAPTURE_SCRIPT="$out/script.json" COMMUTATOR_CAPTURE_SIZE="$2" \
    target/debug/examples/site-shot "$out/demo"
  last="$out/rec/$(ls "$out/rec" | tail -1)"
}

# the shot, and the camera on it: elevation°, azimuth°, distance, then focus and aim as window points; or, flat,
# the part of the window (capture pixels, WxH+X+Y) shown as is and left to bleed off its card
flat=
case $scene in
  # The demo with the browser pane open on a dev server (page/, served at localhost:5174) and annotating. WebKit
  # draws natively, so the capture leaves the page blank: Chrome's shot of the page at the pane's size, with the
  # app's picker on one element (page-shot.mjs), goes in its place.
  browser)
    # a dev server of your own on the port would end up in the shot
    if lsof -nP -iTCP:5174 -sTCP:LISTEN >/dev/null; then echo "port 5174 is taken" >&2; exit 1; fi
    python3 -m http.server 5174 --bind 127.0.0.1 --directory "$here/page" >/dev/null 2>&1 &
    server=$!
    trap 'kill $server' EXIT
    demo
    # open the pane (cmd-r), its Browser, the address, then Annotate
    python3 - "$out/script.json" <<'EOF'
import json, sys
ev = [{"at": 500, "key": "cmd-r"}]
for at, (x, y) in [(1300, (1264, 493)), (2300, (1200, 57))]:
    ev += [{"at": at - 100, "move": [x, y]}, {"at": at, "down": [x, y]}, {"at": at + 90, "up": [x, y]}]
at = 2700
for ch in "localhost:5174":
    ev.append({"at": at, "key": ch}); at += 40
ev.append({"at": at + 200, "key": "enter"})
ev += [{"at": 4800, "move": [1523, 57]}, {"at": 4900, "down": [1523, 57]}, {"at": 4990, "up": [1523, 57]}, {"at": 5600, "move": [1300, 300]}]
json.dump({"length": 7000, "fps": 2, "events": ev}, open(sys.argv[1], "w"))
EOF
    record chat-veil 1600x1000
    node "$here/page-shot.mjs" http://127.0.0.1:5174/ "$out/page.png" 670 923 --pick 250 240
    magick "$last" "$out/page.png" -geometry +1860+154 -composite "$shot"
    pose="44 -14 4.4 1180 230 1130 380" ;;
  # A turn as the app draws it: the demo's Downloads chat, its command opened, flat.
  turn)
    demo
    echo '{"length": 3000, "fps": 2, "events": [{"at": 1200, "move": [426, 229]}, {"at": 1400, "down": [426, 229]}, {"at": 1490, "up": [426, 229]}, {"at": 2000, "move": [1100, 150]}]}' > "$out/script.json"
    record chat-home 1200x800
    cp "$last" "$shot"
    pose="42 -18 4.2 600 330 600 380" flat=1280x800+580+300 ;;
  # The pull request board's fixture (real engine and gh) on one of this repository's pull requests.
  pr)
    cargo build -q -p commutator-ui --features pull-request-fixture --example pull-request-fixture
    target/debug/examples/pull-request-fixture "$out/shots" getcommutator/commutator 4
    cp "$out/shots/$([ "$theme" = dark ] && echo 12d-summary-dark || echo 11-summary-light).png" "$shot"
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
if [ -n "$flat" ]; then
  magick "$out/comp/c-0001.png" -crop "$flat" +repage -resize 1280x -quality 86 "$root/web/public/assets/$scene$sfx.webp"
else
  FILM_SIZE=1600x832 blender -b -P "$here/render.py" -- "$out/comp" "$out"
  magick "$out/f-0001.png" -quality 82 "$root/web/public/assets/$scene$sfx.webp"
fi
ls -l "$root/web/public/assets/$scene$sfx.webp"
