#!/usr/bin/env bash
# Installs the package from dist/ in an empty Debian or Fedora, and starts both
# programs as far as that goes without a screen:
#
#   docker run --rm -v "$PWD:/walltone:ro" debian:13 bash /walltone/packaging/linux/test.sh
set -euo pipefail
packages=$(cd "$(dirname "$0")/../../dist" && pwd)
if command -v apt-get > /dev/null; then
  apt-get update -qq
  DEBIAN_FRONTEND=noninteractive apt-get install -qq -y --no-install-recommends "$packages"/*.deb > /dev/null
else
  dnf install -q -y --setopt=install_weak_deps=False "$packages"/*.rpm
fi
walltone-app --version
walltone-runtime --version
for program in walltone-app walltone-runtime; do
  if ldd "$(readlink -f "/usr/bin/$program")" | grep "not found"; then exit 1; fi
done
