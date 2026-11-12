#!/bin/bash
#
# Runs the tests the way CI does, in a container per supported distribution.
# Needs podman (or docker), rustup and a network connection; your system is
# not touched. LAMPPost's servers and readers are built here once, as static
# binaries that run in every image (LAMPPOST_TOOLS=<folder> uses others).
#
#   tests/in-containers.sh                 "make test" on Fedora, Debian, Ubuntu
#   tests/in-containers.sh --modules       also tests/container/modules.sh
#   tests/in-containers.sh --databases     also tests/container/databases.sh
#   tests/in-containers.sh --php           also tests/container/php-versions.sh
#   tests/in-containers.sh fedora:43       only that image
set -uo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
ENGINE=$(command -v podman || command -v docker) || { echo "in-containers: podman or docker is needed" >&2; exit 1; }
CONTAINER_TESTS=()
IMAGES=()
for arg in "$@"; do
    case "$arg" in
        --modules) CONTAINER_TESTS+=(modules) ;;
        --databases) CONTAINER_TESTS+=(databases) ;;
        --php) CONTAINER_TESTS+=(php-versions) ;;
        -*) echo "Usage: tests/in-containers.sh [--modules] [--databases] [--php] [image...]" >&2; exit 2 ;;
        *) IMAGES+=("$arg") ;;
    esac
done
[ ${#IMAGES[@]} -gt 0 ] || IMAGES=(fedora:43 debian:13 ubuntu:24.04)

if [ -z "${LAMPPOST_TOOLS:-}" ]; then
    MUSL=$(uname -m)-unknown-linux-musl
    rustup target list --installed | grep -qx "$MUSL" || rustup target add "$MUSL" || exit 1
    (cd "$ROOT/tools" && cargo build --release --quiet --target "$MUSL") || exit 1
    LAMPPOST_TOOLS=$ROOT/tools/target/$MUSL/release
fi

# what "make test" needs, as in .github/workflows/build.yml
SETUP='
set -e
if command -v dnf >/dev/null; then
    dnf -y -q install --setopt=install_weak_deps=False make findutils util-linux iproute procps-ng \
        python3 php-cli curl valkey sqlite >/dev/null 2>&1
else
    apt-get update -qq >/dev/null
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends make iproute2 procps \
        python3 php-cli curl ca-certificates valkey-server valkey-tools sqlite3 >/dev/null 2>&1
fi
mkdir /work && cd /src && cp -r Makefile src htdocs tests addons /work && cd /work && LAMPPOST_TOOLS=/tools make test'

failed=0
for image in "${IMAGES[@]}"; do
    echo "=== $image: make test"
    # (no "|| true" after the pipe: it would replace the exit status checked below)
    "$ENGINE" run --rm -v "$ROOT":/src:ro,z -v "$LAMPPOST_TOOLS":/tools:ro,z "$image" bash -c "$SETUP" 2>&1 | grep -v '^  ok  '
    [ "${PIPESTATUS[0]}" -eq 0 ] || { echo "=== $image: FAILED"; failed=1; }
    for test in "${CONTAINER_TESTS[@]}"; do
        echo "=== $image: tests/container/$test.sh"
        "$ENGINE" run --rm --sysctl net.ipv4.ip_unprivileged_port_start=21 -v "$ROOT":/src:ro,z \
            -v "$LAMPPOST_TOOLS":/tools:ro,z "$image" \
            /src/tests/container/$test.sh 2>&1 | grep -v '^  ok  ' | grep -v '==>'
        [ "${PIPESTATUS[0]}" -eq 0 ] || { echo "=== $image: FAILED"; failed=1; }
    done
done
[ $failed -eq 0 ] && echo "in-containers: everything passed" || echo "in-containers: something FAILED"
exit $failed
