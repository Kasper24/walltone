#!/usr/bin/env bash
# Makes a .tar.gz, a .deb and an .rpm in dist/.
#
# Needs nfpm, and an FFmpeg with shared libraries in FFMPEG_DIR. Every
# distribution has another version of those, so they are packed as well.
set -euo pipefail
cd "$(dirname "$0")/../.."
: "${FFMPEG_DIR:?has to be the folder of an FFmpeg with shared libraries}"
VERSION=$(bash packaging/version.sh)
export VERSION

# Look for libraries next to the program. Only this older kind of search path
# also counts for what the libraries need themselves.
# shellcheck disable=SC2016
export RUSTFLAGS='-C link-arg=-Wl,-rpath,$ORIGIN,--disable-new-dtags'
cargo build --release --locked

name=walltone-$VERSION-linux-x86_64
out=${CARGO_TARGET_DIR:-target}/release
stage=target/package/$name
rm -rf "$stage"
mkdir -p "$stage" dist
cp "$out/walltone-app" "$out/walltone-runtime" "$stage"
for library in avcodec avformat avutil swresample swscale; do
  # Under the name that programs ask for, such as libavutil.so.60.
  find "$FFMPEG_DIR/lib" -name "lib$library.so.*" ! -name "*.so.*.*" -exec cp -L {} "$stage" \;
done
cp assets/icon.png "$stage/walltone.png"
cp assets/icon.svg "$stage/walltone.svg"
cp walltone-app/walltone-app.desktop LICENSE "$stage"
cp walltone-scene/src/shader/LICENSE-MIT "$stage/LICENSE.Lumenwall"
cp "$FFMPEG_DIR/LICENSE.txt" "$stage/LICENSE.FFmpeg"

tar czf "dist/$name.tar.gz" -C target/package "$name"
rm -rf target/package/linux
cp -r "$stage" target/package/linux
for packager in deb rpm; do
  nfpm package --config packaging/linux/nfpm.yaml --packager "$packager" \
    --target "dist/$name.$packager"
done
