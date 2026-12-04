#!/bin/bash
#
# lamppost-db's Valkey engine: create -> start -> write -> back up -> restore
# -> stop -> remove, in a throw-away prefix.
#
#   tests/db-valkey.sh
#
# Needs valkey-server and valkey-cli (or redis-server and redis-cli); it is
# skipped with a notice when they are missing. Nothing outside a temporary
# folder is touched.
set -euo pipefail

if [ "$(id -u)" -eq 0 ]; then
    # LAMPPost never runs as root. In a container (CI) the test goes on as
    # the unprivileged user "nobody".
    command -v setpriv >/dev/null || { echo "tests/db-valkey.sh: run this as a normal user (or install util-linux for setpriv)" >&2; exit 1; }
    exec setpriv --reuid=65534 --regid=65534 --clear-groups -- "$0" "$@"
fi

ROOT=$(cd "$(dirname "$0")/.." && pwd)
# shellcheck source=../src/distro.sh
. "$ROOT/src/distro.sh"
if [ ! -x "${VALKEY_SERVER:-}" ] || [ ! -x "${VALKEY_CLI:-}" ]; then
    echo "db-valkey: SKIPPED (valkey-server and valkey-cli are not installed)"
    exit 0
fi

T=$(mktemp -d)
PREFIX=$T/prefix
PASSED=0
db() { "$PREFIX/addons/db/bin/lamppost-db" "$@"; }
cleanup() {
    db stop >/dev/null 2>&1 || true
    rm -rf "$T"
}
trap cleanup EXIT

ok() { PASSED=$((PASSED + 1)); echo "  ok    $1"; }
fail() { echo "  FAIL  $1" >&2; exit 1; }
is() {  # <description> <got> <expected>
    if [ "$2" = "$3" ]; then ok "$1"; else fail "$1: got '$2', expected '$3'"; fi
}
value() {  # <instance> <key of "db status">
    db status "$1" | sed -n "s/^$2 = //p"
}

mkdir -p "$PREFIX/addons"
cp -r "$ROOT/addons/db" "$PREFIX/addons/db"
# the Rust program from tools/ (or LAMPPOST_TOOLS=<folder>)
TOOLS=${LAMPPOST_TOOLS:-$ROOT/tools/target/release}
[ -x "$TOOLS/lamppost-db" ] || { echo "tests/db-valkey.sh: $TOOLS/lamppost-db is missing - run: cd tools && cargo build --release" >&2; exit 1; }
mkdir -p "$PREFIX/addons/db/bin" && cp "$TOOLS/lamppost-db" "$PREFIX/addons/db/bin/"

echo "Valkey engine ($("$VALKEY_SERVER" --version | sed 's/ sha=.*//'))"
ENGINES=$(db engines)
case "$ENGINES" in *"[valkey]"*"installed = yes"*) ok "the engine is offered" ;; *) echo "$ENGINES"; fail "the engine is offered" ;; esac
db create cache --engine redis >/dev/null || fail "create --engine redis"
is "\"redis\" creates a valkey instance" "$(value cache engine)" "valkey"
PORT=$(value cache port)
[ "$PORT" -ge 6379 ] && ok "its port is $PORT (from 6379 up)" || fail "port $PORT"
is "a new instance is stopped" "$(value cache state)" "stopped"
cli() { "$VALKEY_CLI" -h 127.0.0.1 -p "$PORT" "$@"; }

db start cache >/dev/null || fail "start"
is "it starts" "$(value cache state)" "running"
is "it answers" "$(cli ping)" "PONG"
if [ "$LAMPPOST_OS" = macos ]; then
    # netstat writes "127.0.0.1.6379"
    LISTEN=$(netstat -an -p tcp | awk -v port=".$PORT" '$NF == "LISTEN" && substr($4, length($4) - length(port) + 1) == port { print $4 }' |
             sort -u | tr '\n' ' ')
    is "it listens on 127.0.0.1 only" "$LISTEN" "127.0.0.1.$PORT "
else
    LISTEN=$(ss -Htln "sport = :$PORT" | awk '{ print $4 }' | sort -u | tr '\n' ' ')
    is "it listens on 127.0.0.1 only" "$LISTEN" "127.0.0.1:$PORT "
fi
is "protected mode is on" "$(cli config get protected-mode | tail -n1)" "yes"
is "the connection string" "$(value cache conn)" "redis://127.0.0.1:$PORT/0"
case "$(proc_cmdline "$(value cache pid)")" in
    *"$PREFIX/databases/cache/conf/lamppost.conf"*) ok "the process is recognised by its configuration file" ;;
    *) fail "the process is recognised by its configuration file" ;;
esac

cli set greeting hello >/dev/null
db backup cache >/dev/null || fail "backup"
BACKUP=$(ls "$PREFIX"/databases/cache/backups/*.rdb | head -n1)
[ -s "$BACKUP" ] && ok "backup writes a dump ($(basename "$BACKUP"))" || fail "backup file"
cli set greeting changed >/dev/null
cli set extra 1 >/dev/null
db restore cache >/dev/null || fail "restore"
is "restore brings the old value back" "$(cli get greeting)" "hello"
is "restore removes what came later" "$(cli exists extra)" "0"
[ "$(ls "$PREFIX"/databases/cache/backups/*-before-restore.rdb | wc -l)" -eq 1 ] && ok "the state before the restore is kept" || fail "safety backup"
is "it runs again after the restore" "$(value cache state)" "running"

cli set kept yes >/dev/null
db restart cache >/dev/null || fail "restart"
is "data survives a restart" "$(cli get kept)" "yes"
db stop cache >/dev/null || fail "stop"
is "it stops" "$(value cache state)" "stopped"
if cli ping >/dev/null 2>&1; then fail "nothing answers after stop"; else ok "nothing answers after stop"; fi
db backup cache >/dev/null || fail "backup of a stopped instance"
is "a stopped instance is started for a backup and stopped again" "$(value cache state)" "stopped"

db create second --engine valkey >/dev/null || fail "second instance"
[ "$(value second port)" != "$PORT" ] && ok "a second instance gets its own port ($(value second port))" || fail "second port"
db start >/dev/null || fail "start all"
is "both run side by side" "$(value cache state) $(value second state)" "running running"
db remove second >/dev/null || fail "remove"
TRASHED=("$PREFIX"/databases/.trash/second*)
[ ! -e "$PREFIX/databases/second" ] && [ -e "${TRASHED[0]}" ] && ok "remove stops it and moves it to .trash" || fail "remove"
db stop >/dev/null
is "nothing is left running" "$(pgrep -f "$PREFIX/databases" | wc -l | tr -d " ")" "0"

echo "db-valkey: all $PASSED checks passed"
