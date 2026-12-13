#!/bin/sh
# Builds the Linux release package, dist/litebrisk-ide-<version>-linux-x64.tar.gz, inside
# an Ubuntu 22.04 container (scripts/linux-build.Dockerfile): built on a newer system, the
# program would need that system's glibc. Needs Docker.
#
# Usage (from anywhere): scripts/package-linux.sh [extra arguments for package-portable]
# The build goes to target/linux-release, the Cargo registry cache to target/linux-cargo.
# The update manifest is signed afterwards, where the key is (docs/building.md).
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
RUST_VERSION=${RUST_VERSION:-$(rustc --version 2>/dev/null | cut -d' ' -f2)}
RUST_VERSION=${RUST_VERSION:-stable}
IMAGE=litebrisk-ide-linux-build:$RUST_VERSION

docker build -q -t "$IMAGE" --build-arg RUST_VERSION="$RUST_VERSION" -f "$ROOT/scripts/linux-build.Dockerfile" "$ROOT/scripts" >/dev/null
mkdir -p "$ROOT/target/linux-cargo"
docker run --rm --user "$(id -u):$(id -g)" \
    -e HOME=/tmp -e CARGO_HOME=/src/target/linux-cargo -e CARGO_TARGET_DIR=/src/target/linux-release \
    -e CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}" \
    -v "$ROOT:/src" -w /src "$IMAGE" \
    cargo xtask package-portable "$@"
