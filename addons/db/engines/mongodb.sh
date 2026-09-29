#!/bin/bash
# MongoDB engine for lamppost-db: the official image in rootless Podman (see
# container.sh for why). Sourced by lamppost-db.
#
#   data/                   MongoDB's data directory (/data/db inside)
#   logs/container.log      the server's output
#
# No authentication, like the image's default: reachable on 127.0.0.1 only.
#
# shellcheck disable=SC2034  # ENGINE_* and CMD are read by lamppost-db

ENGINE_LABEL=MongoDB
ENGINE_BASE_PORT=27017
ENGINE_IMAGE=docker.io/library/mongo:8
ENGINE_VERSION_ENV=MONGO_VERSION
ENGINE_ADMIN="terminal"
CONTAINER_DATA=/data/db
# shellcheck source=container.sh
. "$ADDON/engines/container.sh"

engine_start() {
    container_run 27017 || return 1
    container_wait 60 podman exec "$(container_name)" mongosh --quiet --eval 'db.runCommand({ ping: 1 }).ok'
}

engine_backup() {  # <path without extension>: prints the file written
    local file=$1.archive.gz
    if podman exec "$(container_name)" mongodump --archive --gzip --quiet > "$file"; then
        echo "$file"
    else
        rm -f "$file"
        return 1
    fi
}

engine_restore() {  # <backup file>: a mongodump --archive --gzip
    podman exec -i "$(container_name)" mongorestore --archive --gzip --drop --quiet < "$1"
}

engine_shell_cmd() { CMD=(container_exec mongosh --quiet); }

engine_conn_string() { echo "mongodb://127.0.0.1:$PORT/"; }
