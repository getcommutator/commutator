#!/bin/sh
# The landing's hero film (web/public/assets/film.*): the real app on the demo workspace, recorded while a script
# clicks, types and sends (script.py), the pointer and the window's chrome drawn in (comp.py), then shot lying on
# a desk by a long lens in Blender (render.py). Needs Blender, ffmpeg (with libsvtav1) and Python with Pillow.
#
#   playground/film/make.sh
#
# The scenario (prompt, click targets, timings, camera shots) is in script.py; the look (desk, lens, focus) in render.py.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out="$root/target/film"
demo="$out/demo"
cd "$root"
rm -rf "$out"
mkdir -p "$out"

# The demo workspace, light and opaque, no holiday dressing.
cargo run -q -p commutator-client --example seed_desktop_demo -- "$demo"
python3 - "$demo/ui-settings.json" <<'EOF'
import json, sys
path = sys.argv[1]
settings = json.load(open(path))
settings.update(appearance="light", surface="opaque", holidayTree=False, garland=False)
json.dump(settings, open(path, "w"), indent=2)
EOF

# Record: runs go to the mock agent (its scripted reply, no agent or project on disk needed).
cargo build -q -p commutator-ui --features appshots-fixture --example site-shot
python3 "$here/script.py" "$out"
COMMUTATOR_MOCK_RUNS=1 COMMUTATOR_MOCK_DELAY_MS=250 \
  COMMUTATOR_CAPTURE_WINDOW="$out/unused.png" COMMUTATOR_CAPTURE_FRAMES="$out/frames" \
  COMMUTATOR_CAPTURE_SCRIPT="$out/script.json" COMMUTATOR_CAPTURE_SIZE=1200x800 \
  COMMUTATOR_OPEN_CHAT=chat-veil \
  target/debug/examples/site-shot "$demo"

python3 "$here/comp.py" "$out"
blender -b -P "$here/render.py" -- "$out/comp" "$out"

# Into the landing's sources (web/public); the site workflow builds and publishes them on push.
assets="$root/web/public/assets"
ffmpeg -y -loglevel error -framerate 30 -i "$out/f-%04d.png" -c:v libsvtav1 -crf 34 -pix_fmt yuv420p10le \
  -movflags +faststart "$assets/film.av1.mp4"
ffmpeg -y -loglevel error -framerate 30 -i "$out/f-%04d.png" -c:v libx264 -crf 20 -preset slow -pix_fmt yuv420p \
  -movflags +faststart "$assets/film.h264.mp4"
magick "$out/f-0001.png" -resize 1600x -quality 82 "$assets/film-poster.webp"
ls -l "$assets"/film*
