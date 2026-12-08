#!/bin/zsh
# The landing's phone shots (web/public/assets/phone-<screen>[-dark].webp): the iOS app's demo in the simulator,
# four screens, the Dynamic Island drawn in (simctl's screenshots leave it out), 600 wide.
#
#   [THEME=dark] playground/film/phones.sh [simulator udid]
set -u
theme=${THEME:-light}
sfx=; [ "$theme" = light ] || sfx="-$theme"
R=$(cd "$(dirname "$0")/../.." && pwd)
D=${1:-340E175B-355E-47BA-83F9-36E94E9A6F37}  # an iPhone 17
O=$R/target/film/phones$sfx
A=$R/web/public/assets
mkdir -p $O
xcrun simctl boot $D 2>/dev/null
(cd $R/apps/ios && xcodebuild -project Commutator.xcodeproj -scheme Commutator -configuration Debug -destination "id=$D" \
  -derivedDataPath $R/target/film/ios-dd build 2>&1 | grep -E 'error:|BUILD (SUCCEEDED|FAILED)' | tail -20)
APP=$(find $R/target/film/ios-dd/Build/Products -maxdepth 2 -name Commutator.app | head -1)
[ -n "$APP" ] || { echo "no app" >&2; exit 1; }
xcrun simctl install $D "$APP" || exit 1
xcrun simctl ui $D appearance $theme
xcrun simctl status_bar $D override --time 9:41 --dataNetwork wifi --wifiBars 3 --cellularMode active --cellularBars 4 \
  --batteryState charged --batteryLevel 100

# A screen takes anywhere from a few seconds to half a minute to draw its first frame: shoot until it isn't blank,
# then once more after it settles.
shot() { n=$1; shift
  timeout 60 xcrun simctl launch --terminate-running-process $D dev.freethinkel.commutator -demo -fresh-demo \
    -theme.light commutator-light -theme.dark commutator-dark "$@" >/dev/null
  for i in $(seq 1 24); do sleep 5; timeout 20 xcrun simctl io $D screenshot $O/$n.png >/dev/null 2>&1
    sd=$(magick $O/$n.png -crop 100%x80%+0+200 -colorspace gray -format '%[fx:standard_deviation]' info: 2>/dev/null)
    [ "$(echo "${sd:-0} > 0.05" | bc)" = 1 ] && break; done
  sleep 6; timeout 20 xcrun simctl io $D screenshot $O/$n.png >/dev/null 2>&1; echo "$n"; }
shot list
shot projects -projects
shot input -route chat:chat-picker
shot visuals -route chat:chat-visuals
xcrun simctl status_bar $D clear
xcrun simctl shutdown $D

cd $O && python3 -c "
from PIL import Image, ImageDraw
for n in ['list', 'projects', 'input', 'visuals']:
    im = Image.open(n + '.png').convert('RGB'); S = 4
    m = Image.new('L', (im.width * S, im.height * S), 0)
    ImageDraw.Draw(m).rounded_rectangle([415 * S, 42 * S, 792 * S, 152 * S], radius=55 * S, fill=255)
    im.paste((0, 0, 0), mask=m.resize(im.size, Image.LANCZOS)); im.save(n + '-i.png')
" && for n in list projects input visuals; do magick $n-i.png -resize 600x1304 -quality 85 $A/phone-$n$sfx.webp; done
ls -l $A/phone-*$sfx.webp
