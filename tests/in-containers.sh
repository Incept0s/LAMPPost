#!/bin/bash
#
# Runs the tests the way CI does, in a container per supported distribution.
# Needs podman (or docker) and a network connection; your system is not
# touched.
#
#   tests/in-containers.sh                 "make test" on Fedora, Debian, Ubuntu
#   tests/in-containers.sh --php           also tests/container/php-versions.sh
#   tests/in-containers.sh fedora:43       only that image
set -uo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
ENGINE=$(command -v podman || command -v docker) || { echo "in-containers: podman or docker is needed" >&2; exit 1; }
PHP=0
IMAGES=()
for arg in "$@"; do
    case "$arg" in
        --php) PHP=1 ;;
        -*) echo "Usage: tests/in-containers.sh [--php] [image...]" >&2; exit 2 ;;
        *) IMAGES+=("$arg") ;;
    esac
done
[ ${#IMAGES[@]} -gt 0 ] || IMAGES=(fedora:43 debian:13 ubuntu:24.04)

# what "make test" needs, as in .github/workflows/build.yml
SETUP='
set -e
if command -v dnf >/dev/null; then
    dnf -y -q install --setopt=install_weak_deps=False make findutils util-linux iproute procps-ng \
        python3 python3-aiosmtpd php-cli curl valkey >/dev/null 2>&1
else
    apt-get update -qq >/dev/null
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends make iproute2 procps \
        python3 python3-aiosmtpd php-cli curl ca-certificates valkey-server valkey-tools >/dev/null 2>&1
fi
mkdir /work && cd /src && cp -r Makefile src htdocs tests addons /work && cd /work && make test'

failed=0
for image in "${IMAGES[@]}"; do
    echo "=== $image: make test"
    "$ENGINE" run --rm -v "$ROOT":/src:ro,Z "$image" bash -c "$SETUP" 2>&1 | grep -v '^  ok  ' || true
    [ "${PIPESTATUS[0]}" -eq 0 ] || { echo "=== $image: FAILED"; failed=1; }
    if [ $PHP -eq 1 ]; then
        echo "=== $image: tests/container/php-versions.sh"
        "$ENGINE" run --rm --sysctl net.ipv4.ip_unprivileged_port_start=21 -v "$ROOT":/src:ro,Z "$image" \
            /src/tests/container/php-versions.sh 2>&1 | grep -v '^  ok  ' | grep -v '==>' || true
        [ "${PIPESTATUS[0]}" -eq 0 ] || { echo "=== $image: FAILED"; failed=1; }
    fi
done
[ $failed -eq 0 ] && echo "in-containers: everything passed" || echo "in-containers: something FAILED"
exit $failed
