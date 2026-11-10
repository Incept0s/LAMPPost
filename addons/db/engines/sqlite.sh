#!/bin/bash
# SQLite engine for lamppost-db: a database file, no server, no port.
# Sourced by lamppost-db.
#
#   data/<name>.sqlite     the database
#   backups/               copies made with SQLite's online backup
#
# shellcheck disable=SC2034  # ENGINE_* and CMD are read by lamppost-db

ENGINE_LABEL=SQLite
ENGINE_KIND="file"
ENGINE_BASE_PORT=""
ENGINE_ADMIN="adminer"
ENGINE_PHP_EXT="sqlite3"
case "$LAMPPOST_FAMILY" in
    brew) ENGINE_PHP_PACKAGE="php" ;;   # built into Homebrew's php
    deb)  ENGINE_PHP_PACKAGE="php-sqlite3" ;;
    *)    ENGINE_PHP_PACKAGE="php-pdo" ;;
esac

engine_packages() {
    if [ "$LAMPPOST_FAMILY" = deb ]; then echo "sqlite3"; else echo "sqlite"; fi  # (Homebrew: sqlite)
}

engine_available() { [ -n "${SQLITE_BIN:-}" ] && [ -x "$SQLITE_BIN" ]; }

engine_version() {  # "3.51.2 2026-01-09 ..." -> 3.51.2
    "$SQLITE_BIN" --version 2>/dev/null | awk '{ print $1 }'
}

sqlite_file() { echo "$DIR/data/$NAME.sqlite"; }

engine_init() {
    # an empty file is a valid database; VACUUM writes the header right away,
    # so tools that check the file type recognise it
    "$SQLITE_BIN" "$(sqlite_file)" "VACUUM;"
}

# no server: lamppost-db never calls these for file engines
engine_start() { return 0; }
engine_stop() { return 0; }
engine_is_running() { return 1; }

# ".backup" is SQLite's online backup: consistent even while a program has
# the database open, and the result is an ordinary database file
engine_backup() {  # <path without extension>: prints the file written
    local file=$1.sqlite
    if "$SQLITE_BIN" "$(sqlite_file)" ".backup '$file'"; then
        echo "$file"
    else
        rm -f "$file"
        return 1
    fi
}

engine_restore() {  # <backup file>: a copy made with .backup
    "$SQLITE_BIN" "$(sqlite_file)" ".restore '$1'"
}

engine_shell_cmd() { CMD=("$SQLITE_BIN" "$(sqlite_file)"); }

engine_conn_string() { sqlite_file; }
