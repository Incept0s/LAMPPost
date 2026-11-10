#!/bin/bash
# MySQL engine for lamppost-db: the official image in rootless Podman (see
# container.sh for why); on macOS Homebrew's mysql@8.4 (mysql-native.sh).
# Sourced by lamppost-db.
#
#   data/                   MySQL's data directory (/var/lib/mysql inside)
#   logs/container.log      the server's output
#
# The user root has no password, like LAMPPost's MariaDB.
#
# shellcheck disable=SC2034  # ENGINE_* and CMD are read by lamppost-db

ENGINE_LABEL=MySQL
ENGINE_BASE_PORT=3308
ENGINE_ADMIN="adminer"
ENGINE_PHP_EXT="mysqli"
if [ "$LAMPPOST_FAMILY" = brew ]; then
    # macOS: Homebrew packages MySQL next to MariaDB, so no container
    # shellcheck source=mysql-native.sh
    . "$ADDON/engines/mysql-native.sh"
    return 0
fi
ENGINE_IMAGE=docker.io/library/mysql:8.4
ENGINE_VERSION_ENV=MYSQL_VERSION
if [ "$LAMPPOST_FAMILY" = deb ]; then ENGINE_PHP_PACKAGE="php-mysql"; else ENGINE_PHP_PACKAGE="php-mysqlnd"; fi
CONTAINER_DATA=/var/lib/mysql
# shellcheck source=container.sh
. "$ADDON/engines/container.sh"

engine_start() {
    # connections arrive through Podman's port forwarding, so root may log in
    # from any address - which is only 127.0.0.1 on this side
    container_run 3306 -e MYSQL_ALLOW_EMPTY_PASSWORD=yes -e MYSQL_ROOT_HOST=% || return 1
    # the first start initialises the data directory, which takes a while
    container_wait 120 podman exec "$(container_name)" mysqladmin -h 127.0.0.1 -u root ping --silent
}

engine_backup() {  # <path without extension>: prints the file written
    local file=$1.sql.gz
    if podman exec "$(container_name)" mysqldump -h 127.0.0.1 -u root --all-databases \
            --single-transaction --routines --events --triggers | gzip > "$file"; then
        echo "$file"
    else
        rm -f "$file"
        return 1
    fi
}

engine_restore() {  # <backup file>: a mysqldump .sql.gz
    gunzip -c "$1" | podman exec -i "$(container_name)" mysql -h 127.0.0.1 -u root
}

engine_shell_cmd() { CMD=(container_exec mysql -h 127.0.0.1 -u root); }

engine_conn_string() { echo "mysql://root@127.0.0.1:$PORT/"; }
