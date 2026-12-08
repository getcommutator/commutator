#!/bin/sh
# The landing's films (web/public/assets/<name>.*): the real app on the demo workspace, recorded while a
# scene clicks, types and sends (scenes/<scene>.py), the pointer and the window's chrome drawn in (comp.py),
# then shot lying on a desk by a long lens in Blender (render.py). Needs Blender, ffmpeg (with libsvtav1),
# ImageMagick and Python with Pillow.
#
#   [THEME=dark] playground/film/make.sh [hero|automations|diff|agents]
#
# THEME=dark records the app dark into <name>-dark.*, for the landing's dark scheme.
# A scene holds its beats, pointer targets and camera shots; the look (desk, lens, focus) is render.py's.
set -eu
scene=${1:-hero}
theme=${THEME:-light}
sfx=; [ "$theme" = light ] || sfx="-$theme"
# the desk under the window: the landing's card in the dark scheme
if [ "$theme" = dark ]; then export FILM_DESK=10120f; fi
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out="$root/target/film/$scene$sfx"
demo="$out/demo"
# what the app opens on, the rendered size, the file it becomes, and how slowly the mock agent replies; flat is
# the part of the window (capture pixels, WxH+X+Y) shown as is, no desk, left to bleed off its card
delay=250 flat=
case $scene in
  hero) open="COMMUTATOR_OPEN_CHAT=chat-veil" size=2400x1500 name=film ;;
  automations) open="COMMUTATOR_OPEN_ROUTE=settings/automations" size=1600x832 name=film-automations ;;
  # the demo's commutator project is the scene's own git repository, so Changes has a diff to show
  diff) open="COMMUTATOR_OPEN_CHAT=chat-veil" size=1600x832 name=film-diff
    export COMMUTATOR_DEMO_REPO="$out/repo" ;;
  # long enough runs that the sidebar shows them working side by side; its Agents list and the composer, flat
  agents) open="COMMUTATOR_OPEN_CHAT=chat-veil" size=1600x832 name=film-agents delay=600 flat=1280x800+0+690 ;;
  *) echo "unknown scene: $scene" >&2; exit 1 ;;
esac
name=$name$sfx
cd "$root"
rm -rf "$out"
mkdir -p "$out"

# The demo workspace in $theme, opaque, no holiday dressing.
cargo run -q -p commutator-client --example seed_desktop_demo -- "$demo"
python3 - "$demo/ui-settings.json" "$theme" <<'EOF'
import json, sys
path = sys.argv[1]
settings = json.load(open(path))
settings.update(appearance=sys.argv[2], surface="opaque", holidayTree=False, garland=False)
json.dump(settings, open(path, "w"), indent=2)
EOF

# Record: runs go to the mock agent (its scripted reply, no agent or project on disk needed).
cargo build -q -p commutator-ui --features appshots-fixture --example site-shot
python3 "$here/scenes/$scene.py" "$out"
env "$open" COMMUTATOR_MOCK_RUNS=1 COMMUTATOR_MOCK_DELAY_MS=$delay \
  COMMUTATOR_CAPTURE_WINDOW="$out/unused.png" COMMUTATOR_CAPTURE_FRAMES="$out/frames" \
  COMMUTATOR_CAPTURE_SCRIPT="$out/script.json" COMMUTATOR_CAPTURE_SIZE=1200x800 \
  target/debug/examples/site-shot "$demo"

python3 "$here/comp.py" "$out"
if [ -n "$flat" ]; then
  # the comp's frames, cropped, stand in for the render's
  i=0; for f in "$out"/comp/c-*.png; do i=$((i + 1)); magick "$f" -crop "$flat" +repage -resize 1280x "$(printf "$out/f-%04d.png" $i)"; done
else
  FILM_SIZE=$size blender -b -P "$here/render.py" -- "$out/comp" "$out"
fi

# Into the landing's sources (web/public); the site workflow builds and publishes them on push.
assets="$root/web/public/assets"
ffmpeg -y -loglevel error -framerate 30 -i "$out/f-%04d.png" -c:v libsvtav1 -crf 34 -pix_fmt yuv420p10le \
  -movflags +faststart "$assets/$name.av1.mp4"
ffmpeg -y -loglevel error -framerate 30 -i "$out/f-%04d.png" -c:v libx264 -crf 20 -preset slow -pix_fmt yuv420p \
  -movflags +faststart "$assets/$name.h264.mp4"
magick "$out/f-0001.png" -resize 1600x -quality 82 "$assets/$name-poster.webp"
ls -l "$assets/$name"*
