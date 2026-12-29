#!/usr/bin/env bash
# Builds the release files the installer downloads:
#
#   dist/lignite-x86_64-linux.tar.gz    the statically linked binary (console embedded), with
#                                       LICENSE, NOTICE and THIRD-PARTY-NOTICES.txt beside it
#   dist/lignite-aarch64-linux.tar.gz   the same for 64-bit ARM, when built on or for one
#   dist/SHA256SUMS
#   dist/VERSION                        what `lignite update` reads to find the newest release
#   dist/install.sh                     bootstrap script with the release location filled in
#
# Publish dist/ as a GitHub release, or sync it to the S3 bucket behind a
# CloudFront distribution.
#
#   scripts/build-release.sh                                  # GitHub releases of hinky-dev/lignite
#   RELEASE_REPO=someone/fork  scripts/build-release.sh       # a fork
#   RELEASE_BASE_URL=https://dxxxx.cloudfront.net/lignite  scripts/build-release.sh
#
# TARGET defaults to this machine's processor with musl, x86_64-unknown-linux-musl
# or aarch64-unknown-linux-musl, so the binary does not depend on the build
# machine's glibc (needs `rustup target add <target>` and a musl C compiler:
# `musl-tools` on Debian, `musl` on Arch).
#
# A release holds one binary per processor, built on a machine of that kind.
# The release workflow builds each with BINARY_ONLY=1, gathers the archives in
# dist/, and finishes with FINALIZE_ONLY=1, which writes the other files for
# whatever archives are there.

set -euo pipefail
cd "$(dirname "$0")/.."

case "$(uname -m)" in aarch64|arm64) HOST_ARCH=aarch64 ;; *) HOST_ARCH=x86_64 ;; esac
TARGET="${TARGET:-$HOST_ARCH-unknown-linux-musl}"
case "$TARGET" in
  x86_64-*) ARCH=x86_64 ;;
  aarch64-*) ARCH=aarch64 ;;
  *) echo "no release file is defined for target $TARGET" >&2; exit 1 ;;
esac
ARCHIVE="lignite-$ARCH-linux.tar.gz"
VERSION="$(sed -n 's/^version = "\([0-9][0-9.]*\)"$/\1/p' Cargo.toml | head -n1)"
[ -n "$VERSION" ] || { echo "could not read the version from Cargo.toml" >&2; exit 1; }

if [ "${FINALIZE_ONLY:-0}" != "1" ]; then
  echo "==> Gathering the notices of what is built in"
  (cd ui && npm ci)
  cargo fetch --locked
  mkdir -p ui/public
  python3 -I scripts/third-party-notices.py ui/public/third-party-notices.txt
  cp LICENSE ui/public/LICENSE.txt

  echo "==> Building the web console"
  (cd ui && npm run build)

  echo "==> Building lignite for $TARGET"
  cargo build --release --locked --target "$TARGET" -p lignite

  # A fresh dist/, unless archives for other processors are being gathered in it.
  [ "${BINARY_ONLY:-0}" = "1" ] || rm -rf dist
  mkdir -p dist
  cp "target/$TARGET/release/lignite" dist/lignite
  # The binary first: the installer and `lignite update` take it by name and leave the rest.
  cp LICENSE NOTICE dist/
  cp ui/public/third-party-notices.txt dist/THIRD-PARTY-NOTICES.txt
  tar -C dist --owner=0 --group=0 -czf "dist/$ARCHIVE" lignite LICENSE NOTICE THIRD-PARTY-NOTICES.txt
  rm dist/lignite dist/LICENSE dist/NOTICE dist/THIRD-PARTY-NOTICES.txt
  if [ "${BINARY_ONLY:-0}" = "1" ]; then
    echo "==> Built dist/$ARCHIVE"
    exit 0
  fi
fi

ls dist/lignite-*-linux.tar.gz >/dev/null 2>&1 || { echo "dist/ holds no lignite archive to release" >&2; exit 1; }
cp install/install.sh dist/install.sh
if [ -n "${RELEASE_BASE_URL:-}" ]; then
  sed -i "s#^DEFAULT_BASE_URL=\"\"#DEFAULT_BASE_URL=\"${RELEASE_BASE_URL%/}\"#" dist/install.sh
fi
if [ -n "${RELEASE_REPO:-}" ]; then
  sed -i "s#^DEFAULT_REPO=\".*\"#DEFAULT_REPO=\"${RELEASE_REPO}\"#; s#github.com/hinky-dev/lignite#github.com/${RELEASE_REPO}#g" dist/install.sh
fi

printf '%s\n' "$VERSION" >dist/VERSION
(cd dist && sha256sum lignite-*-linux.tar.gz install.sh VERSION >SHA256SUMS)
echo "==> Release files for version $VERSION:"
ls -l dist
