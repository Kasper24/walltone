#!/usr/bin/env bash
# Makes a .dmg with Walltone.app in dist/, for the kind of Mac this runs on.
#
# Needs `brew install ffmpeg dylibbundler`. It then works on this version of
# macOS and newer ones, as that is how Homebrew builds FFmpeg.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(bash packaging/version.sh)
system=$(sw_vers -productVersion | cut -d. -f1)
architecture=$(uname -m)

# Leaves room for the new places of the libraries.
export RUSTFLAGS='-C link-arg=-Wl,-headerpad_max_install_names'
export MACOSX_DEPLOYMENT_TARGET=$system.0
cargo build --release --locked

out=${CARGO_TARGET_DIR:-target}/release
stage=target/package/macos
contents=$stage/Walltone.app/Contents
rm -rf "$stage"
mkdir -p "$contents/MacOS" "$contents/Resources" "$contents/Frameworks" dist
cp "$out/walltone-app" "$out/walltone-runtime" "$contents/MacOS"
cp LICENSE "$contents/Resources"
cp walltone-scene/src/shader/LICENSE-MIT "$contents/Resources/LICENSE.Lumenwall"
sed -e "s/@VERSION@/$version/" -e "s/@SYSTEM@/$system.0/" packaging/macos/Info.plist \
  > "$contents/Info.plist"

icons=target/package/walltone.iconset
rm -rf "$icons"
mkdir -p "$icons"
for size in 16 32 128 256; do
  sips -z $size $size assets/icon.png --out "$icons/icon_${size}x$size.png" > /dev/null
  double=$((size * 2))
  sips -z $double $double assets/icon.png --out "$icons/icon_${size}x$size@2x.png" > /dev/null
done
iconutil --convert icns --output "$contents/Resources/walltone.icns" "$icons"

dylibbundler --overwrite-files --bundle-deps --create-dir \
  --fix-file "$contents/MacOS/walltone-app" --fix-file "$contents/MacOS/walltone-runtime" \
  --dest-dir "$contents/Frameworks" --install-path @executable_path/../Frameworks/ \
  --search-path "$(brew --prefix)/lib" < /dev/null
# Without a paid certificate this is as good as it gets. Unsigned programs do
# not run at all on Apple's own processors.
codesign --force --deep --sign - "$stage/Walltone.app"
codesign --verify --deep --strict "$stage/Walltone.app"

ln -s /Applications "$stage/Applications"
hdiutil create -quiet -ov -format UDZO -volname Walltone -srcfolder "$stage" \
  "dist/walltone-$version-macos-$architecture.dmg"
