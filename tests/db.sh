#!/bin/bash
#
# lamppost-db without database servers, in a throw-away prefix: usage and
# names, "engines", port choice and its refusals, a SQLite instance from
# create to backup, restore and remove, list and status, stand-in servers
# (running, stale PID files, stop), Adminer and phpMyAdmin.
#
#   tests/db.sh
#
# Needs sqlite3 and python3. Runs the lamppost-db built in tools/ (or
# LAMPPOST_TOOLS=<folder>).
# Real PostgreSQL, MariaDB and Valkey servers: tests/container/databases.sh
# and tests/db-valkey.sh.
set -euo pipefail

if [ "$(id -u)" -eq 0 ]; then
    # LAMPPost never runs as root; in a container (CI) the test goes on as "nobody"
    command -v setpriv >/dev/null || { echo "tests/db.sh: run this as a normal user (or install util-linux for setpriv)" >&2; exit 1; }
    exec setpriv --reuid=65534 --regid=65534 --clear-groups -- "$0" "$@"
fi

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TOOLS=${LAMPPOST_TOOLS:-$ROOT/tools/target/release}
command -v sqlite3 >/dev/null || { echo "db: SKIPPED (sqlite3 is not installed)"; exit 0; }
T=$(mktemp -d)
PREFIX=$T/prefix
DBS=$PREFIX/databases
PASSED=0
FAKES=()
cleanup() {
    local p
    for p in "${FAKES[@]}"; do kill -KILL "$p" 2>/dev/null || true; done
    rm -rf "$T"
}
trap cleanup EXIT

ok() { PASSED=$((PASSED + 1)); echo "  ok    $1"; }
fail() { echo "  FAIL  $1" >&2; exit 1; }
is() {  # <description> <got> <expected>
    if [ "$2" = "$3" ]; then ok "$1"; else fail "$1: got '$2', expected '$3'"; fi
}
matches() {  # <description> <got> <extended regular expression>
    if [[ "$2" =~ $3 ]]; then ok "$1"; else fail "$1: got '$2', expected /$3/"; fi
}
run() {  # <arguments...>: OUT, ERR and RC of one "lamppost db" run
    set +e
    OUT=$("$PREFIX/addons/db/bin/lamppost-db" "$@" 2>"$T/stderr")
    RC=$?
    set -e
    ERR=$(cat "$T/stderr")
}
fake() {  # <pid file> <text>: a stand-in server whose command line carries <text>
    # (a child of this script, which reaps it: a container's first process may not)
    mkdir -p "$(dirname "$1")"
    python3 -c 'import time; time.sleep(600)' "$2" </dev/null >/dev/null 2>&1 &
    disown
    # until it has become python: right after the fork it is still this shell
    for _ in $(seq 1 50); do ps -p $! -o args= 2>/dev/null | grep -qF -- "$2" && break; sleep 0.1; done
    echo $! > "$1"
    FAKES+=($!)
}
alive() {  # running, and not a zombie (whose command line is empty)
    if [ -d /proc ]; then { tr '\0' ' ' < "/proc/$1/cmdline"; } 2>/dev/null | grep -q .
    else ps -p "$1" -o stat= 2>/dev/null | grep -qv '^Z'; fi
}
instance() {  # <name> <engine> <port>: an instance folder as create leaves it
    mkdir -p "$DBS/$1"/{conf,data,logs,run,backups}
    printf '[instance]\nengine = %s\nkind = native\nport = %s\nautostart = no\ncreated = 2026-11-01T10:00:00+01:00\nversion = 1.0\n' \
        "$2" "$3" > "$DBS/$1/instance.ini"
}
listening() {  # the TCP ports something listens on (macOS has netstat, not ss)
    if [ "$(uname -s)" = Darwin ]; then netstat -an -p tcp | awk '$NF == "LISTEN" { n = split($4, a, "."); print a[n] }'
    else ss -Htln | awk '{ n = split($4, a, ":"); print a[n] }'; fi | sort -un
}
mode() { stat -c %a "$@" 2>/dev/null || stat -f %Lp "$@"; }  # permissions as 600 (GNU, then BSD stat)
next_port() {  # <from> <taken...>: the first port not taken, reserved or listening
    local port=$1 taken
    shift
    taken=" $* 21 25 80 443 3306 8005 8080 $(listening | tr '\n' ' ') "
    while [[ "$taken" == *" $port "* ]]; do port=$((port + 1)); done
    echo "$port"
}

# the addon as it is installed: /opt/lamppost/addons/db
mkdir -p "$PREFIX"/{addons,htdocs,apache/logs,apache/conf}
cp -r "$ROOT/addons/db" "$PREFIX/addons/db"
[ -x "$TOOLS/lamppost-db" ] || { echo "tests/db.sh: $TOOLS/lamppost-db is missing - run: cd tools && cargo build --release" >&2; exit 1; }
mkdir -p "$PREFIX/addons/db/bin" && cp "$TOOLS/lamppost-db" "$PREFIX/addons/db/bin/"
eval "$(bash -c '. "$1/distro.sh"; echo "FAMILY=$LAMPPOST_FAMILY PHP=$PHP_BIN VALKEY=$VALKEY_SERVER PG=$PG_BINDIR"' _ "$ROOT/src")"
case "$FAMILY" in brew) HINT="brew install" ;; deb) HINT="sudo apt install" ;; *) HINT="sudo dnf install" ;; esac
E=''   # an empty value at the end of an expected line
# the sqlite3 lamppost-db uses: on macOS Homebrew's (not on PATH) before the system's
SQLITE=sqlite3
command -v brew >/dev/null && [ -x "$(brew --prefix)/opt/sqlite/bin/sqlite3" ] && SQLITE="$(brew --prefix)/opt/sqlite/bin/sqlite3"
SQLITE_VERSION=$("$SQLITE" --version | awk '{ print $1 }')

USAGE='LAMPPost database instances (the lamppost-db addon), run as "lamppost db"

  lamppost db list                            all instances in a table
  lamppost db create <name> --engine <engine> [--port N] [--autostart]
  lamppost db start|stop|restart [name...]    no name: every instance
  lamppost db status [name]                   state as INI, for scripts
  lamppost db backup <name>                   into the instance'"'"'s backups/
  lamppost db restore <name> [backup file]    the newest backup, or that one
  lamppost db remove <name>                   stop, then move to .trash/
  lamppost db shell <name>                    the engine'"'"'s command-line client
  lamppost db admin <name>                    print the web admin address
  lamppost db engines                         engines, versions, next ports (INI)

Engines: postgresql, sqlite, mariadb, valkey (or "redis"), mysql and mongodb (both in Podman;
on macOS MySQL is Homebrew'"'"'s mysql@8.4)
Each instance is one folder in /opt/lamppost/databases/<name>/, runs as your
user and listens on 127.0.0.1 only.'

echo "Usage and names"
run
is "no command: usage, exit code 2" "$RC:$OUT" "2:$USAGE"
run frobnicate
is "unknown command: usage" "$RC:$OUT" "2:$USAGE"
run list extra
is "list takes nothing" "$RC" 2
run status a b
is "status takes one name at most" "$RC" 2
run create
is "create: no name" "$RC:$OUT" "2:$USAGE"
run create shop
is "create: no engine" "$RC" 2
run create shop other --engine sqlite
is "create: two names" "$RC" 2
for name in Shop a 1shop shop_x abcdefghijklmnopqrstuvwxyz012345; do
    run create "$name" --engine sqlite
    is "create: refuses the name '$name'" "$RC:$ERR" "2:lamppost db: invalid name '$name': 2-31 characters, a-z, 0-9 and '-', starting with a letter"
done
run create shop --engine oracle
is "create: unknown engine" "$RC:$ERR" "2:lamppost db: unknown engine 'oracle' (engines: postgresql sqlite mariadb valkey mysql mongodb)"
run create shop --engine sqlite --bogus
is "create: unknown option" "$RC:$ERR" "2:lamppost db: unknown option --bogus"
run create shop --engine sqlite --port 5000
is "create: a file has no port" "$RC:$ERR" "2:lamppost db: SQLite is a file, it has no port"
run start nothere
is "start: an unknown instance" "$RC:$ERR" "2:lamppost db: no database instance 'nothere' (see: lamppost db list)"
run backup Bad
is "backup: an invalid name" "$RC:$ERR" "2:lamppost db: no database instance 'Bad' (see: lamppost db list)"

echo "Nothing there yet"
run list
is "list: how to begin" "$RC:$OUT" "0:No database instances. Create one with: lamppost db create <name> --engine <engine>
Engines: postgresql sqlite mariadb valkey mysql mongodb"
run status
is "status: nothing" "$RC:$OUT" "0:"

echo "Engines and ports"
instance taken1 postgresql 5432
instance taken2 mariadb "$(next_port 3307)"
mkdir -p "$PREFIX/apps/web" && printf '[instance]\nport = %s\n' "$(next_port 5433 5432)" > "$PREFIX/apps/web/instance.ini"
run engines
is "engines: exit code" "$RC" 0
section() { sed -n "/^\\[$1\\]\$/,/^\$/p" <<< "$OUT" | sed '/^$/d'; }
key() { section "$1" | sed -n "s/^$2 = //p"; }
is "engines: in their order" "$(grep '^\[' <<< "$OUT" | tr '\n' ' ')" "[postgresql] [sqlite] [mariadb] [valkey] [mysql] [mongodb] "
is "engines: labels and kinds" "$(for e in postgresql sqlite mariadb valkey mysql mongodb; do printf '%s/%s ' "$(key $e label)" "$(key $e kind)"; done)" \
    "PostgreSQL/native SQLite/file MariaDB/native $([[ "$VALKEY" == */redis-server ]] && echo Redis || echo Valkey)/native MySQL/$([ "$FAMILY" = brew ] && echo native || echo container) MongoDB/container "
is "engines: sqlite" "$(section sqlite)" "[sqlite]
label = SQLite
kind = file
installed = yes
version = $SQLITE_VERSION
install = $HINT $([ "$FAMILY" = deb ] && echo sqlite3 || echo sqlite)
note = ${E}
next_port = "
is "engines: mongodb runs in Podman" "$(key mongodb install) | $(key mongodb note)" \
    "$HINT podman | MongoDB runs in a rootless Podman container, because no distribution package can be used (see the README)."
is "engines: the next port skips assigned, reserved and listening ones" "$(key postgresql next_port)" \
    "$(next_port 5432 5432 "$(sed -n 's/^port = //p' "$PREFIX/apps/web/instance.ini")")"
is "engines: MariaDB from 3307" "$(key mariadb next_port)" "$(next_port 3307 "$(sed -n 's/^port = //p' "$DBS/taken2/instance.ini")")"
NATIVE=""
[ -x "$PG/postgres" ] && [ -x "$PG/initdb" ] && [ -x "$PG/pg_ctl" ] && NATIVE=postgresql
if [ -z "$NATIVE" ] && [ -x "$VALKEY" ]; then NATIVE=valkey; fi
if [ -n "$NATIVE" ]; then
    for port in abc 0 70000; do
        run create newdb --engine "$NATIVE" --port "$port"
        is "create --port $port: refused" "$RC:$ERR" "1:lamppost db: port $port cannot be used: not a valid port number"
    done
    run create newdb --engine "$NATIVE" --port 80
    is "create --port 80: reserved" "$RC:$ERR" "1:lamppost db: port 80 cannot be used: reserved for LAMPPost's own modules"
    run create newdb --engine "$NATIVE" --port 5432
    is "create --port of another instance" "$RC:$ERR" "1:lamppost db: port 5432 cannot be used: already assigned to instance 'taken1'"
    busy=$(next_port 40100 "$(listening | tr '\n' ' ')")
    python3 -c 'import socket, sys, time; s = socket.socket(); s.bind(("127.0.0.1", int(sys.argv[1]))); s.listen(); time.sleep(60)' "$busy" &
    FAKES+=($!)
    for _ in $(seq 1 50); do listening | grep -qx "$busy" && break; sleep 0.1; done
    run create newdb --engine "$NATIVE" --port "$busy"
    is "create --port in use" "$RC:$ERR" "1:lamppost db: port $busy cannot be used: in use by another program right now"
    [ -e "$DBS/newdb" ] && fail "nothing was created"; ok "nothing was created"
else
    echo "  (port refusals skipped: neither PostgreSQL nor Valkey is installed)"
fi
rm -rf "$DBS/taken1" "$DBS/taken2" "$PREFIX/apps"
if [ -z "$PG" ]; then
    run create shop --engine postgresql
    is "create: an engine that is not installed" "$RC:$ERR" "3:lamppost db: PostgreSQL is not installed. Install it with: $HINT $(case "$FAMILY" in brew) echo postgresql@18 ;; deb) echo postgresql ;; *) echo postgresql-server postgresql ;; esac)"
fi
rm -rf "${DBS:?}/shop"

echo "A SQLite instance"
run create shop --engine sqlite
is "create" "$RC:$OUT" "0:Creating shop (SQLite $SQLITE_VERSION)
Ready. Connection: $DBS/shop/data/shop.sqlite"
INI=$(cat "$DBS/shop/instance.ini")
matches "instance.ini" "$INI" "^\[instance\]
engine = sqlite
kind = file
port = ${E}
autostart = no
created = [0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}[+-][0-9]{2}:[0-9]{2}
version = $SQLITE_VERSION\$"
is "the folders" "$(cd "$DBS/shop" && ls -d */ | tr '\n' ' ')" "backups/ data/ "
is "only yours" "$(mode "$DBS/shop" "$DBS/shop/instance.ini" "$DBS/shop/data/shop.sqlite" | tr '\n' ' ')" "700 600 600 "
is "a real database file" "$(head -c 15 "$DBS/shop/data/shop.sqlite")" "SQLite format 3"
run create shop --engine sqlite
is "create: the name is taken" "$RC:$ERR" "1:lamppost db: an instance named 'shop' already exists"
run create notes --engine=sqlite --autostart
is "create --engine=, --autostart" "$RC" 0
is "autostart = yes" "$(sed -n 's/^autostart = //p' "$DBS/notes/instance.ini")" yes
printf 'CREATE TABLE t (x);\nINSERT INTO t VALUES (42);\n' | "$PREFIX/addons/db/bin/lamppost-db" shell shop
run shell shop <<< 'SELECT x FROM t;'
is "shell: the engine's client" "$RC:$OUT" "0:42"
run start shop
is "start: no server" "$RC:$OUT" "0:shop: SQLite has no server - nothing to start"
run stop shop
is "stop: no server" "$RC:$OUT" "0:shop: SQLite has no server - nothing to stop"
run stop
is "stop without names: files are skipped quietly" "$RC:$OUT" "0:"
run restart notes
is "restart" "$RC:$OUT" "0:notes: SQLite has no server - nothing to stop
notes: SQLite has no server - nothing to start"
run status shop
is "status" "$RC:$OUT" "0:[shop]
engine = sqlite
kind = file
port = ${E}
state = ready
pid = ${E}
version = $SQLITE_VERSION
installed = yes
autostart = no
last_backup = ${E}
conn = $DBS/shop/data/shop.sqlite"
run list
is "list" "$RC:$OUT" "0:$(printf '%-20s %-11s %-6s %-8s %-9s %s\n' NAME ENGINE PORT STATE AUTOSTART "LAST BACKUP" \
    notes sqlite - ready yes "" shop sqlite - ready no "")"

echo "Backup and restore"
run restore notes
is "restore: no backups yet" "$RC:$ERR" "1:lamppost db: notes has no backups yet (make one with: lamppost db backup notes)"
run restore shop /nonexistent/x.sqlite
is "restore: a file that is not there" "$RC:$ERR" "1:lamppost db: no backup file /nonexistent/x.sqlite"
run backup shop
matches "backup" "$RC:$OUT" "^0:Backup written: $DBS/shop/backups/shop-[0-9]{8}-[0-9]{6}\.sqlite\$"
BACKUP=${OUT#Backup written: }
matches "last_backup in instance.ini" "$(sed -n 's/^last_backup = //p' "$DBS/shop/instance.ini")" '^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:]{8}[+-][0-9:]{5}$'
run list
matches "list shows the backup" "$(tail -n1 <<< "$OUT")" '^shop +sqlite +- +ready +no +[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}$'
sleep 1
sqlite3 "$DBS/shop/data/shop.sqlite" 'INSERT INTO t VALUES (43);'
run restore shop
matches "restore: the newest backup, after a safety copy" "$RC:$OUT" "^0:Backing up the current state first...
Restoring ${BACKUP##*/}...
Restored shop from ${BACKUP##*/}. The state before is in shop-[0-9]{8}-[0-9]{6}-before-restore\.sqlite\.\$"
is "the data is the backup's" "$(sqlite3 "$DBS/shop/data/shop.sqlite" 'SELECT group_concat(x) FROM t;')" 42
BEFORE=$(ls "$DBS"/shop/backups/*-before-restore.sqlite)
sleep 1
run restore shop
matches "restore again: the safety copy is not taken as the newest" "$OUT" "Restoring ${BACKUP##*/}\.\.\."
run restore shop "$BEFORE"
is "restore a named file undoes it" "$RC:$(sqlite3 "$DBS/shop/data/shop.sqlite" 'SELECT group_concat(x) FROM t;')" "0:42,43"

echo "Stand-ins for running servers"
instance cache valkey 6390
instance pgx postgresql 5990
fake "$DBS/cache/run/valkey.pid" "$DBS/cache/conf/lamppost.conf"; CACHE=${FAKES[-1]}
echo $$ > "$DBS/pgx/data/postmaster.pid"
run status cache
is "status: running, with its PID" "$(sed -n 's/^state = //p;s/^pid = //p' <<< "$OUT" | tr '\n' ' ')" "running $CACHE "
run status pgx
is "status: a PID file that lies" "$(sed -n 's/^state = //p;s/^pid = //p' <<< "$OUT" | tr '\n' ' ')" "stopped  "
run start cache
is "start: already running" "$RC:$OUT" "0:cache is already running"
run list
is "list: states" "$(awk 'NR > 1 { print $1 ":" $4 }' <<< "$OUT" | tr '\n' ' ')" "cache:running notes:ready pgx:stopped shop:ready "
run stop
is "stop without names: what runs" "$RC:$OUT" "0:Stopping cache..."
alive "$CACHE" && fail "the stand-in still runs"; ok "SIGTERM ended it"
[ -e "$DBS/cache/run/valkey.pid" ] && fail "its PID file is removed"; ok "its PID file is removed"
run shell cache
if [ -x "$VALKEY" ]; then
    is "shell: not running" "$RC:$ERR" "1:lamppost db: cache is not running (start it with: lamppost db start cache)"
else
    is "shell: not installed" "$RC:$ERR" "3:lamppost db: Valkey is not installed. Install it with: $HINT $([ "$FAMILY" = deb ] && echo valkey-server valkey-tools || echo valkey)"
fi

echo "Web admin"
run admin shop
is "admin: Apache must run" "$RC:$ERR" "1:lamppost db: Adminer runs in LAMPPost's Apache, which is not running (start it with: lamppost start apache)"
fake "$PREFIX/apache/logs/httpd.pid" "$PREFIX/apache/conf/httpd.conf"
run admin shop
if ! "${PHP:-php}" -m 2>/dev/null | grep -qix sqlite3; then
    is "admin: PHP lacks SQLite" "$RC" 3
elif [ ! -f /usr/share/adminer/adminer.php ]; then
    if [ "$FAMILY" = deb ]; then
        is "admin: Adminer is missing" "$RC:$ERR" "3:lamppost db: Adminer is not installed. Install it with: sudo apt install adminer"
    else
        is "admin: Adminer is missing" "$RC:$ERR" "3:lamppost db: Adminer is not packaged for this distribution. Download adminer.php from https://www.adminer.org/ and save it as $PREFIX/htdocs/adminer/adminer.php"
    fi
    mkdir -p "$PREFIX/htdocs/adminer" && echo '<?php' > "$PREFIX/htdocs/adminer/adminer.php"
fi
if "${PHP:-php}" -m 2>/dev/null | grep -qix sqlite3; then
    echo '<?php /* someone else'"'"'s page */' > "$PREFIX/htdocs/adminer/index.php"
    run admin shop
    is "admin: another index.php is not replaced" "$RC:$ERR" "1:lamppost db: $PREFIX/htdocs/adminer/index.php is not LAMPPost's; move it elsewhere so LAMPPost can put its Adminer page there"
    rm "$PREFIX/htdocs/adminer/index.php"
    run admin shop
    is "admin: the Adminer address" "$RC:$OUT" "0:http://localhost/adminer/?lamppost=shop"
    is "admin: LAMPPost's page is put in place" "$(cmp -s "$ROOT/addons/db/adminer/index.php" "$PREFIX/htdocs/adminer/index.php" && echo same)" same
fi
run admin cache
if [ -x "$VALKEY" ]; then is "admin: Valkey opens its client (not running)" "$RC" 1; else is "admin: Valkey opens its client (not installed)" "$RC" 3; fi

echo "phpMyAdmin entries for MariaDB instances"
instance maria-a mariadb 3317
instance maria-b mariadb 3318
mkdir -p "$PREFIX/phpMyAdmin" && printf '<?php\n$cfg = [];\n' > "$PREFIX/phpMyAdmin/config.inc.php"
run admin maria-a
is "admin: the phpMyAdmin address" "$RC:$OUT" "0:http://localhost/phpmyadmin/?server=maria-a%20%28lamppost-db%29"
servers() {  # <instances...>: the expected lamppost-db-servers.inc.php
    printf '%s\n' "<?php" "/*" " * lamppost-db: one phpMyAdmin server per MariaDB instance, generated from" \
        " * the instance.ini files in $DBS whenever an instance is created or" \
        " * removed. Do not edit - it is rewritten. Select one with ?server=<name> (lamppost-db)" " */"
    for n in "$@"; do
        printf '%s\n' "\$cfg['Servers'][] = [" "    'verbose' => '$n (lamppost-db)'," "    'host' => 'localhost'," \
            "    'connect_type' => 'socket'," "    'socket' => '$DBS/$n/run/mysqld.sock'," "    'auth_type' => 'config'," \
            "    'user' => 'root'," "    'password' => ''," "    'AllowNoPassword' => true," "];"
    done
}
is "the server entries" "$(cat "$PREFIX/phpMyAdmin/lamppost-db-servers.inc.php")" "$(servers maria-a maria-b)"
is "readable for Apache's PHP" "$(mode "$PREFIX/phpMyAdmin/lamppost-db-servers.inc.php")" 644
is "config.inc.php loads them" "$(cat "$PREFIX/phpMyAdmin/config.inc.php")" "<?php
\$cfg = [];

/* lamppost-db: server entries for its MariaDB instances (added by lamppost db) */
if (is_readable(__DIR__ . '/lamppost-db-servers.inc.php')) {
    include __DIR__ . '/lamppost-db-servers.inc.php';
}"
run remove maria-a
matches "remove" "$RC:$OUT" "^0:Removed maria-a\. Its data is kept in $DBS/\.trash/maria-a-[0-9]{8}-[0-9]{6} - delete that folder to free the space\.\$"
is "remove: the entries follow" "$(cat "$PREFIX/phpMyAdmin/lamppost-db-servers.inc.php")" "$(servers maria-b)"
is "config.inc.php loads them once" "$(grep -c 'lamppost-db-servers.inc.php' "$PREFIX/phpMyAdmin/config.inc.php")" 2

echo "Removing"
run remove shop
matches "remove: into the trash" "$RC:$OUT" "^0:Removed shop\. Its data is kept in $DBS/\.trash/shop-[0-9]{8}-[0-9]{6} - delete that folder to free the space\.\$"
TRASHED=$(ls -d "$DBS"/.trash/shop-*)
is "the data is still there" "$(sqlite3 "$TRASHED/data/shop.sqlite" 'SELECT group_concat(x) FROM t;')" "42,43"
run remove shop
is "remove: gone" "$RC:$ERR" "2:lamppost db: no database instance 'shop' (see: lamppost db list)"
run list
is "list: what is left" "$(awk 'NR > 1 { print $1 }' <<< "$OUT" | tr '\n' ' ')" "cache maria-b notes pgx "
leftovers=$(find "$PREFIX" -name '*.XXXXXX' -o -name 'instance.ini.*' -o -name 'lamppost-db-servers.inc.php.*')
is "no temporary files are left" "$leftovers" ""

echo "db: all $PASSED checks passed"
