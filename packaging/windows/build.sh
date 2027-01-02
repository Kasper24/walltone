#!/usr/bin/env bash
# Makes a .zip and an installer in dist/.
#
# Needs 7z, makensis, and an FFmpeg with shared libraries in FFMPEG_DIR, which
# get packed as well.
set -euo pipefail
cd "$(dirname "$0")/../.."
: "${FFMPEG_DIR:?has to be the folder of an FFmpeg with shared libraries}"
version=$(bash packaging/version.sh)

cargo build --release --locked

name=walltone-$version-windows-x86_64
out=${CARGO_TARGET_DIR:-target}/${CARGO_BUILD_TARGET:+$CARGO_BUILD_TARGET/}release
stage=target/package/$name
rm -rf "$stage"
mkdir -p "$stage" dist
cp "$out/walltone-app.exe" "$out/walltone-runtime.exe" "$stage"
for library in avcodec avformat avutil swresample swscale; do
  cp "$FFMPEG_DIR/bin/$library"-*.dll "$stage"
done
cp LICENSE "$stage/LICENSE.txt"
cp walltone-scene/src/shader/LICENSE-MIT "$stage/LICENSE.Lumenwall.txt"
cp "$FFMPEG_DIR/LICENSE.txt" "$stage/LICENSE.FFmpeg.txt"

rm -f "dist/$name.zip"
(cd target/package && 7z a -bso0 "../../dist/$name.zip" "$name")
# Paths in the script are relative to it.
makensis -V2 -INPUTCHARSET UTF8 "-DVERSION=$version" "-DSTAGE=../../$stage" \
  "-DOUT=../../dist/$name-setup.exe" packaging/windows/walltone.nsi
