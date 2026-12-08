#!/bin/sh
# Regenerates the app icons from packaging/logo.png (1024×1024, transparent
# background). macOS only (sips, iconutil, osascript, python3). Run after changing the
# logo and commit the results:
#   packaging/macos/AppIcon.icns   (the .app bundle's icon)
#   packaging/windows/app.ico      (embedded in the .exe by build.rs)
set -eu
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# macOS: since macOS 26, an icon that isn't a rounded square is shrunk onto
# a gray tile. So the logo sits on its own rounded square (Apple's grid: 824
# of 1024 px, corner radius 185), background MAC_BG (hex RGB).
MAC_BG=${MAC_BG:-2b2118}
cat > "$tmp/draw.js" <<'JS'
ObjC.import("AppKit");
function run(argv) {
  var logo = $.NSImage.alloc.initWithContentsOfFile(argv[0]);
  var hex = argv[2];
  var rep = $.NSBitmapImageRep.alloc.initWithBitmapDataPlanesPixelsWidePixelsHighBitsPerSampleSamplesPerPixelHasAlphaIsPlanarColorSpaceNameBytesPerRowBitsPerPixel(null, 1024, 1024, 8, 4, true, false, $.NSDeviceRGBColorSpace, 0, 0);
  $.NSGraphicsContext.saveGraphicsState;
  $.NSGraphicsContext.setCurrentContext($.NSGraphicsContext.graphicsContextWithBitmapImageRep(rep));
  var c = [0, 2, 4].map(function (i) { return parseInt(hex.substr(i, 2), 16) / 255; });
  $.NSColor.colorWithDeviceRedGreenBlueAlpha(c[0], c[1], c[2], 1).setFill;
  $.NSBezierPath.bezierPathWithRoundedRectXRadiusYRadius($.NSMakeRect(100, 100, 824, 824), 185, 185).fill;
  logo.drawInRectFromRectOperationFraction($.NSMakeRect(192, 192, 640, 640), $.NSZeroRect, $.NSCompositingOperationSourceOver, 1);
  $.NSGraphicsContext.restoreGraphicsState;
  rep.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $()).writeToFileAtomically(argv[1], true);
}
JS
osascript -l JavaScript "$tmp/draw.js" "$PWD/logo.png" "$tmp/mac.png" "$MAC_BG"
set="$tmp/AppIcon.iconset"
mkdir "$set"
for s in 16 32 128 256 512; do
  sips -z $s $s "$tmp/mac.png" --out "$set/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z $d $d "$tmp/mac.png" --out "$set/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$set" -o macos/AppIcon.icns

# Windows: full size (Windows icons have no grid), PNG-compressed entries.
for s in 16 24 32 48 64 128 256; do
  sips -z $s $s logo.png --out "$tmp/win_$s.png" >/dev/null
done
python3 - "$tmp" windows/app.ico <<'PY'
import struct, sys
tmp, out = sys.argv[1], sys.argv[2]
sizes = [16, 24, 32, 48, 64, 128, 256]
blobs = [open(f"{tmp}/win_{s}.png", "rb").read() for s in sizes]
header = struct.pack("<HHH", 0, 1, len(sizes))
offset = 6 + 16 * len(sizes)
entries = b""
for s, b in zip(sizes, blobs):
    d = 0 if s == 256 else s  # 0 means 256
    entries += struct.pack("<BBBBHHII", d, d, 0, 0, 1, 32, len(b), offset)
    offset += len(b)
open(out, "wb").write(header + entries + b"".join(blobs))
PY
echo "wrote macos/AppIcon.icns, windows/app.ico"
