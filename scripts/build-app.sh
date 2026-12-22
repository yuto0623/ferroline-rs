#!/bin/sh
# Mac のアプリ（target/app/Ferroline.app）を作る。/Applications には入れない。
set -eu
cd "$(dirname "$0")/.."

if [ "$(uname)" != Darwin ]; then
    echo 'This script runs on macOS only.' >&2
    exit 1
fi

cargo build --locked --release --bin ferroline
target=$(cargo metadata --locked --no-deps --format-version 1 | plutil -extract target_directory raw -o - -)
version=$(cargo pkgid --locked | sed 's/.*[#@]//')

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/Ferroline.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$work/ferroline.iconset"
cp "$target/release/ferroline" "$app/Contents/MacOS/ferroline"
cp LICENSE THIRD_PARTY_LICENSES.md "$app/Contents/Resources/"
sed "s/@VERSION@/$version/g" assets/Info.plist > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"

# Windows と同じアイコン（いちばん大きい絵は 256px）から作る
icon() {
    sips -s format png -z "$1" "$1" assets/ferroline.ico --out "$work/ferroline.iconset/icon_$2.png" > /dev/null
}
for size in 16 32 128; do
    icon "$size" "${size}x${size}"
    icon "$((size * 2))" "${size}x${size}@2x"
done
icon 256 256x256
iconutil -c icns "$work/ferroline.iconset" -o "$app/Contents/Resources/ferroline.icns"

# この Mac で動かすための仮の署名（配布に要る Developer ID の署名と公証はしていない）
codesign --force --sign - "$app"
codesign --verify --strict "$app"

mkdir -p "$target/app"
rm -rf "$target/app/Ferroline.app"
mv "$app" "$target/app/Ferroline.app"
echo "$target/app/Ferroline.app"
