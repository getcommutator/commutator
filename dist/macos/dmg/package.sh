#!/bin/sh
# Package a staged folder (Commutator.app, the Applications symlink,
# .background/background.png and the DS_Store window layout) into the
# release DMG.
#
#   package.sh <staged-dir> <out.dmg>
#
# No Finder runs here: the window layout lives in the committed DS_Store
# (see layout.applescript for how it was captured), so the build is a plain
# compressed image — deterministic, and nothing for a CI runner to ask
# permission for.
set -eu

STAGED=$1
OUT=$2

# An explicit -size: left to size the image from the folder itself, hdiutil
# (macOS 26 on) makes it too small and fails "No space left on device".
MB=$(du -sm "$STAGED" | cut -f1)
hdiutil create -ov -volname Commutator -srcfolder "$STAGED" -format UDZO \
    -imagekey zlib-level=9 -size "$((MB * 12 / 10 + 32))m" "$OUT" >/dev/null
echo "→ $OUT"
