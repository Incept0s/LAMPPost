#!/bin/bash
# Shared by the container engines (MySQL, MongoDB). Sourced by their drivers.
#
# Why containers at all: LAMPPost otherwise runs only distribution packages.
# MySQL cannot be installed next to MariaDB as a distribution package (they
# conflict) and Debian does not package it; MongoDB is in neither Fedora nor
# Debian (its licence, the SSPL, is not accepted there). So these two run
# their official images in rootless Podman - as your user, like everything
# else, published on 127.0.0.1 only.
#
# The container is created on every start from instance.ini (port, image),
# with the data in the instance's data/ folder, and removed when it stops.
# Both images run their server as uid 999; mapping that uid to your user
# (--userns keep-id) keeps every file in data/ yours, so sizes, backups and
# the trash work without "podman unshare".
#
# shellcheck disable=SC2034  # ENGINE_* are read by lamppost-db

ENGINE_KIND=container
CONTAINER_UID=999

# Rootless Podman finds the user's sub-IDs (/etc/subuid) by $USER. When that
# names someone else (su without "-", some service environments), it maps a
# single ID and fails with "are all the IDs mapped in the user namespace?".
podman() { USER=$(id -un) command podman "$@"; }
ENGINE_WHY="$ENGINE_LABEL runs in a rootless Podman container, because no distribution package can be used (see the README)."

engine_packages() { echo "podman"; }

# On macOS Podman runs its containers in a Linux VM, which must be started
# and must see /opt/lamppost (by default it only shares your home folder):
#   podman machine init -v "$HOME:$HOME" -v /opt/lamppost:/opt/lamppost
#   podman machine start

engine_available() { command -v podman >/dev/null 2>&1; }

container_name() { echo "lamppost-$NAME"; }

container_image() {
    local image
    image=$(ini_get "$INI" image)
    echo "${image:-$ENGINE_IMAGE}"
}

engine_extra_ini() {  # written into instance.ini by create
    echo "image = $ENGINE_IMAGE"
    echo "container = lamppost-$NAME"
}

# The version inside the image, from the variable the official images set
# (MYSQL_VERSION=8.4.6-1.el9 -> 8.4.6); the tag while it is not pulled yet.
engine_version() {
    local image=${INI:+$(container_image)} version
    image=${image:-$ENGINE_IMAGE}
    version=$(podman image inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$image" 2>/dev/null |
              sed -n "s/^$ENGINE_VERSION_ENV=\([0-9][0-9.]*\).*/\1/p")
    echo "${version:-${image##*:}}"
}

engine_init() {
    local image
    image=$(container_image)
    if ! podman image exists "$image"; then
        echo "Downloading $image (only the first time)"
        podman pull -q "$image" >/dev/null || { echo "  could not download $image" >&2; return 1; }
    fi
    ini_set "$INI" version "$(engine_version)"
}

# Running, and really this instance's container: the label carries the
# instance folder, like the command-line check of the native engines.
engine_is_running() {  # prints the container's main PID
    local running pid label
    read -r running pid label < <(podman container inspect \
        -f '{{.State.Running}} {{.State.Pid}} {{index .Config.Labels "lamppost.dir"}}' "$(container_name)" 2>/dev/null)
    [ "$running" = true ] && [ "$label" = "$DIR" ] && echo "$pid"
}

container_run() {  # <port inside> [podman run options...]
    local inside=$1 owner
    shift
    owner=$(podman container inspect -f '{{index .Config.Labels "lamppost.dir"}}' "$(container_name)" 2>/dev/null)
    if [ -n "$owner" ] && [ "$owner" != "$DIR" ]; then
        echo "  a container named $(container_name) belongs to $owner - not replacing it" >&2
        return 1
    fi
    lp_rotate_log "$DIR/logs/container.log"
    podman run -d --rm --replace --name "$(container_name)" \
        --label "lamppost.dir=$DIR" \
        --userns "keep-id:uid=$CONTAINER_UID,gid=$CONTAINER_UID" \
        -p "127.0.0.1:$PORT:$inside" \
        -v "$DIR/data:$CONTAINER_DATA:Z" \
        --log-driver k8s-file --log-opt "path=$DIR/logs/container.log" \
        "$@" "$(container_image)" >/dev/null
}

container_wait() {  # <seconds> <probe command...>: until the server answers
    local limit=$1
    shift
    for _ in $(seq 1 $(( limit * 2 ))); do
        "$@" >/dev/null 2>&1 && return 0
        engine_is_running >/dev/null || { echo "  the container stopped - see $DIR/logs/container.log" >&2; return 1; }
        sleep 0.5
    done
    echo "  $ENGINE_LABEL did not answer within $limit s - see $DIR/logs/container.log" >&2
    return 1
}

engine_stop() {
    podman stop -t 30 "$(container_name)" >/dev/null
}

container_exec() {  # interactive when there is a terminal, piped otherwise
    if [ -t 0 ]; then podman exec -it "$(container_name)" "$@"; else podman exec -i "$(container_name)" "$@"; fi
}
