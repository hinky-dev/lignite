#!/usr/bin/env bash
# Builds the release files the installer downloads:
#
#   dist/lignite-x86_64-linux.tar.gz   the statically linked binary (console embedded)
#   dist/SHA256SUMS
#   dist/VERSION                       what `lignite update` reads to find the newest release
#   dist/install.sh                    bootstrap script with the release location filled in
#
# Publish dist/ as a GitHub release, or sync it to the S3 bucket behind a
# CloudFront distribution.
#
#   scripts/build-release.sh                                  # GitHub releases of hinky-dev/lignite
#   RELEASE_REPO=someone/fork  scripts/build-release.sh       # a fork
#   RELEASE_BASE_URL=https://dxxxx.cloudfront.net/lignite  scripts/build-release.sh
#
# TARGET defaults to x86_64-unknown-linux-musl so the binary does not depend on
# the build machine's glibc (needs `rustup target add x86_64-unknown-linux-musl`
# and a musl C compiler: `musl-tools` on Debian, `musl` on Arch).

set -euo pipefail
cd "$(dirname "$0")/.."

TARGET="${TARGET:-x86_64-unknown-linux-musl}"
VERSION="$(sed -n 's/^version = "\([0-9][0-9.]*\)"$/\1/p' Cargo.toml | head -n1)"
[ -n "$VERSION" ] || { echo "could not read the version from Cargo.toml" >&2; exit 1; }

echo "==> Building the web console"
(cd ui && npm ci && npm run build)

echo "==> Building lignite for $TARGET"
cargo build --release --locked --target "$TARGET" -p lignite

rm -rf dist
mkdir -p dist
cp "target/$TARGET/release/lignite" dist/lignite
tar -C dist --owner=0 --group=0 -czf dist/lignite-x86_64-linux.tar.gz lignite
rm dist/lignite

cp install/install.sh dist/install.sh
if [ -n "${RELEASE_BASE_URL:-}" ]; then
  sed -i "s#^DEFAULT_BASE_URL=\"\"#DEFAULT_BASE_URL=\"${RELEASE_BASE_URL%/}\"#" dist/install.sh
fi
if [ -n "${RELEASE_REPO:-}" ]; then
  sed -i "s#^DEFAULT_REPO=\".*\"#DEFAULT_REPO=\"${RELEASE_REPO}\"#; s#github.com/hinky-dev/lignite#github.com/${RELEASE_REPO}#g" dist/install.sh
fi

printf '%s\n' "$VERSION" >dist/VERSION
(cd dist && sha256sum lignite-x86_64-linux.tar.gz install.sh VERSION >SHA256SUMS)
echo "==> Release files for version $VERSION:"
ls -l dist
