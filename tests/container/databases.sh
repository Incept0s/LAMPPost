#!/bin/bash
#
# lamppost-db with real servers: PostgreSQL, MariaDB and Valkey instances
# created (their generated configuration checked exactly), started, used
# through "lamppost db shell", backed up, restored, restarted, a port in use,
# log rotation, a cluster of another major version, and removed again.
#
# Runs as root INSIDE a throw-away container - it installs packages, so it
# refuses to run anywhere else:
#
#   podman run --rm --sysctl net.ipv4.ip_unprivileged_port_start=21 \
#       -v "$PWD":/src:ro -v <folder with the tools>:/tools:ro \
#       fedora:43 /src/tests/container/databases.sh
#
# (also debian:13 and ubuntu:24.04). The tools are LAMPPost's Rust programs
# (tests/in-containers.sh builds them; LAMPPOST_TOOLS=<folder> elsewhere).
# MySQL and MongoDB need Podman, which does not run in here: only their
# "not installed" answer is checked.
set -euo pipefail

[ -e /run/.containerenv ] || [ -e /.dockerenv ] || [ -n "${GITHUB_ACTIONS:-}" ] || {
    echo "tests/container/databases.sh: only for a throw-away container" >&2; exit 1; }
[ "$(id -u)" -eq 0 ] || { echo "run it as root inside the container" >&2; exit 1; }

SRC=$(cd "$(dirname "$0")/../.." && pwd)
TOOLS=${LAMPPOST_TOOLS:-/tools}
P=/opt/lamppost
D=$P/databases
PASSED=0
ok() { PASSED=$((PASSED + 1)); echo "  ok    $1"; }
fail() { echo "  FAIL  $1" >&2; exit 1; }
is() {  # <description> <got> <expected>
    if [ "$2" = "$3" ]; then ok "$1"; else fail "$1: got '$2', expected '$3'"; fi
}
matches() {  # <description> <got> <extended regular expression>
    if [[ "$2" =~ $3 ]]; then ok "$1"; else fail "$1: got '$2', expected /$3/"; fi
}
as_user() { su tester -c "cd /home/tester && $*"; }
run() {  # <lamppost db arguments>: OUT, ERR and RC of one run as the user
    set +e
    OUT=$(as_user "$P/lamppost db $*" 2>/tmp/stderr)
    RC=$?
    set -e
    ERR=$(cat /tmp/stderr)
}
value() { as_user "$P/lamppost db status $1" | sed -n "s/^$2 = //p"; }
listening() { ss -Htln "sport = :$1" | grep -q .; }

echo "Preparing the container"
if command -v dnf >/dev/null; then
    FAMILY=rpm
    dnf -y -q install --setopt=install_weak_deps=False httpd mod_ssl php-fpm php-cli mariadb-server mariadb \
        postgresql-server postgresql sqlite valkey openssl iproute python3 sudo curl findutils procps-ng \
        util-linux tar gzip >/dev/null 2>&1
else
    FAMILY=deb
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq >/dev/null
    apt-get install -y -qq --no-install-recommends apache2 php-fpm php-cli mariadb-server mariadb-client \
        postgresql sqlite3 valkey-server valkey-tools openssl iproute2 python3 sudo curl ca-certificates procps \
        gzip >/dev/null 2>&1
fi
id tester >/dev/null 2>&1 || useradd -m tester
echo "tester ALL=(ALL) NOPASSWD: ALL" > /etc/sudoers.d/tester
printf '#!/bin/sh\nexec sudo "$@"\n' > /usr/local/bin/pkexec
chmod 755 /usr/local/bin/pkexec
mkdir -p /home/tester/lamppost
tar -C "$SRC" --exclude=./panel/target --exclude=./tools/target --exclude=./.git --exclude=./rpmbuild \
    --exclude=./dist -cf - . | tar -C /home/tester/lamppost -xf -
# LAMPPost's Rust programs, prebuilt like in a package (no cargo in here)
[ -x "$TOOLS/lamppost" ] || fail "no tools in $TOOLS - see the top of this file"
for f in "$TOOLS"/*; do [ -f "$f" ] && [ -x "$f" ] && cp "$f" /home/tester/lamppost/tools/; done
chown -R tester: /home/tester/lamppost
as_user "cd lamppost && ./install.sh --skip-packages --with-db" > /tmp/install.log 2>&1 || { tail -20 /tmp/install.log; fail "install.sh"; }
ok "LAMPPost installs with lamppost-db"
. "$SRC/src/distro.sh"
PG_V=$("$PG_BINDIR/postgres" --version | sed -n 's/^[^0-9]*\([0-9][0-9.]*\).*/\1/p')
MARIA_V=$("$MARIADBD_BIN" --version | sed -n 's/.*Ver \([0-9][0-9.]*\).*/\1/p')
VALKEY_V=$("$VALKEY_SERVER" --version | sed -n 's/.* v=\([0-9][0-9.]*\).*/\1/p')
echo "PostgreSQL $PG_V, MariaDB $MARIA_V, Valkey $VALKEY_V"

echo "Creating"
run engines
for e in postgresql sqlite mariadb valkey; do
    sed -n "/^\\[$e\\]\$/,/^\$/p" <<< "$OUT" | grep -qx 'installed = yes' || fail "engines: $e is installed ($OUT)"
done
ok "engines: PostgreSQL, SQLite, MariaDB and Valkey are installed"
run create pg --engine postgresql
is "create pg" "$RC:$OUT" "0:Creating pg (PostgreSQL $PG_V, port 5432)
Ready. Connection: postgresql://postgres@127.0.0.1:5432/postgres
Start it with: lamppost db start pg"
run create maria --engine mariadb
is "create maria" "$RC:$OUT" "0:Creating maria (MariaDB $MARIA_V, port 3307)
Ready. Connection: mysql://root@127.0.0.1:3307/
Start it with: lamppost db start maria"
run create cache --engine redis --autostart
is "create cache (\"redis\")" "$RC:$OUT" "0:Creating cache (Valkey $VALKEY_V, port 6379)
Ready. Connection: redis://127.0.0.1:6379/0
Start it with: lamppost db start cache"
run create pg2 --engine postgresql
matches "a second PostgreSQL gets the next port" "$OUT" "port 5433\)"
run create notes --engine sqlite
is "create notes" "$RC" 0

echo "Their configuration"
is "pg: conf/lamppost.conf" "$(cat $D/pg/conf/lamppost.conf)" "# Generated by lamppost-db on every start from instance.ini - do not edit.
# Your own settings belong in postgresql.conf.
listen_addresses = '127.0.0.1'
port = 5432
unix_socket_directories = '$D/pg/run'
hba_file = '$D/pg/conf/pg_hba.conf'
ident_file = '$D/pg/conf/pg_ident.conf'"
is "pg: data/postgresql.conf points to conf/" "$(cat $D/pg/data/postgresql.conf)" "# LAMPPost keeps this instance's configuration in $D/pg/conf/
include '$D/pg/conf/postgresql.conf'
include '$D/pg/conf/lamppost.conf'"
is "pg: conf/pg_hba.conf" "$(cat $D/pg/conf/pg_hba.conf)" "# Who may connect (written by lamppost-db). The server listens on 127.0.0.1
# only; \"trust\" means no password, like LAMPPost's MariaDB.
# TYPE  DATABASE  USER  ADDRESS       METHOD
local   all       all                 trust
host    all       all   127.0.0.1/32  trust"
[ -f $D/pg/conf/postgresql.conf ] && [ -f $D/pg/conf/pg_ident.conf ] && [ ! -e $D/pg/data/pg_hba.conf ] || fail "pg: initdb's files moved to conf/"
ok "pg: initdb's files moved to conf/"
is "maria: conf/my.cnf" "$(cat $D/maria/conf/my.cnf)" "# MariaDB for LAMPPost instance \"maria\" - created by lamppost-db.
# Edit freely; \"lamppost db restart maria\" applies the changes. Port, address
# and folders come from instance.ini (see lamppost.cnf, included at the end).
#
# The database user \"root\" has no password, like LAMPPost's MariaDB.

[client]
default-character-set = utf8mb4

[mysqld]
character-set-server = utf8mb4
collation-server = utf8mb4_unicode_ci
skip-name-resolve
max_allowed_packet = 64M
innodb_buffer_pool_size = 64M

[mysqldump]
max_allowed_packet = 64M

!include $D/maria/conf/lamppost.cnf"
is "maria: conf/lamppost.cnf" "$(cat $D/maria/conf/lamppost.cnf)" "# Generated by lamppost-db on every start from instance.ini - do not edit.
# Your own settings belong in my.cnf.
[client]
port = 3307
socket = \"$D/maria/run/mysqld.sock\"

[mysqld]
port = 3307
bind-address = 127.0.0.1
socket = \"$D/maria/run/mysqld.sock\"
pid-file = \"$D/maria/run/mariadbd.pid\"
datadir = \"$D/maria/data\"
log-error = \"$D/maria/logs/mariadb.log\"
tmpdir = \"$D/maria/run\""
is "cache: conf/valkey.conf" "$(cat $D/cache/conf/valkey.conf)" "# Your own settings for this instance (see the Valkey documentation).
# Port, address, folders and the log are set by LAMPPost in lamppost.conf.
#
# Snapshots: after 3600 s with 1 change, 300 s with 100, 60 s with 10000.
save 3600 1 300 100 60 10000
appendonly no"
is "cache: conf/lamppost.conf" "$(cat $D/cache/conf/lamppost.conf)" "# Generated by lamppost-db on every start from instance.ini - do not edit.
# Your own settings belong in valkey.conf; what follows it here wins.
include $D/cache/conf/valkey.conf
bind 127.0.0.1
protected-mode yes
port 6379
daemonize yes
pidfile $D/cache/run/valkey.pid
dir $D/cache/data
dbfilename dump.rdb
logfile $D/cache/logs/valkey.log
# keep the command line as started: lamppost-db recognises the instance by it
set-proc-title no"
is "instance folders are yours alone" "$(stat -c '%U %a' $D/pg $D/maria/data $D/cache/conf/lamppost.conf | tr '\n' ' ')" "tester 700 tester 700 tester 600 "

echo "Starting and using them"
as_user "truncate -s 6M $D/pg/logs/postgresql.log"
run start
is "start: every instance" "$RC:$OUT" "0:Starting cache (Valkey, port 6379)...
Starting maria (MariaDB, port 3307)...
notes: SQLite has no server - nothing to start
Starting pg (PostgreSQL, port 5432)...
Starting pg2 (PostgreSQL, port 5433)..."
is "a log over 5 MB moved to .1" "$(stat -c %s $D/pg/logs/postgresql.log.1)" 6291456
for port in 5432 5433 3307 6379; do listening $port || fail "port $port listens"; done
ok "their ports listen"
is "status: running, with the PID of the PID file" "$(value pg state) $(value pg pid)" "running $(head -n1 $D/pg/data/postmaster.pid)"
run start pg
is "start again" "$RC:$OUT" "0:pg is already running"
as_user "printf 'CREATE TABLE t (x int); INSERT INTO t VALUES (1);\n' | $P/lamppost db shell pg" >/dev/null
matches "pg: the shell" "$(as_user "printf 'SELECT x FROM t;\n' | $P/lamppost db shell pg")" $'(^|\n) +1\n\(1 row\)'
as_user "printf 'CREATE DATABASE shop; CREATE TABLE shop.t (x int); INSERT INTO shop.t VALUES (1);\n' | $P/lamppost db shell maria"
is "maria: the shell" "$(as_user "printf 'SELECT x FROM shop.t;\n' | $P/lamppost db shell maria" | tail -n1)" 1
as_user "printf 'SET k one\n' | $P/lamppost db shell cache" >/dev/null
is "cache: the shell" "$(as_user "printf 'GET k\n' | $P/lamppost db shell cache")" one

echo "Backup and restore"
for n in pg maria cache; do
    run backup $n
    matches "backup $n" "$RC:$OUT" "^0:Backup written: $D/$n/backups/$n-[0-9]{8}-[0-9]{6}\.(sql\.gz|rdb)\$"
done
sleep 1
as_user "$PG_BINDIR/psql -h $D/pg/run -p 5432 -U postgres -q -c 'INSERT INTO t VALUES (2)' postgres"
as_user "printf 'INSERT INTO shop.t VALUES (2);\n' | $P/lamppost db shell maria"
as_user "printf 'SET k two\n' | $P/lamppost db shell cache" >/dev/null
for n in pg maria cache; do
    run restore $n
    is "restore $n" "$RC" 0
done
is "pg: the backup's data" "$(as_user "$PG_BINDIR/psql -h $D/pg/run -p 5432 -U postgres -At -c 'SELECT x FROM t ORDER BY x' postgres" | tr '\n' ' ')" "1 "
is "maria: the backup's data" "$(as_user "printf 'SELECT GROUP_CONCAT(x) FROM shop.t;\n' | $P/lamppost db shell maria" | tail -n1)" 1
is "cache: the backup's data" "$(as_user "printf 'GET k\n' | $P/lamppost db shell cache")" one
run stop maria
is "stop maria" "$RC:$OUT" "0:Stopping maria..."
run backup maria
matches "backup of a stopped instance starts and stops it" "$RC:$OUT" "^0:Starting maria for the backup...
Backup written: $D/maria/backups/maria-[0-9]{8}-[0-9]{6}\.sql\.gz
Stopping maria again...\$"
is "and it is stopped again" "$(value maria state)" stopped

echo "Trouble"
python3 -c 'import socket, time; s = socket.socket(); s.bind(("127.0.0.1", 3307)); s.listen(); time.sleep(60)' &
BLOCKER=$!
for _ in $(seq 1 50); do listening 3307 && break; sleep 0.1; done
run start maria
is "start: port in use" "$RC:$ERR" "1:lamppost db: maria: port 3307 is already in use by another program"
kill $BLOCKER; wait $BLOCKER 2>/dev/null || true
run stop pg2
real=$(cat $D/pg2/data/PG_VERSION)
as_user "echo 9 > $D/pg2/data/PG_VERSION"
run start pg2
is "start: a cluster of another major version" "$RC:$ERR" "1:  pg2 was created with PostgreSQL 9, but PostgreSQL ${PG_V%%.*} is installed.
  Convert the data with pg_upgrade, or restore a backup into a new instance.
lamppost db: pg2 failed to start - see $D/pg2/logs/"
as_user "echo $real > $D/pg2/data/PG_VERSION"
old=$(value pg pid)
run restart pg
is "restart pg" "$RC:$OUT" "0:Stopping pg...
Starting pg (PostgreSQL, port 5432)..."
[ "$(value pg pid)" != "$old" ] || fail "pg has a new PID"; ok "pg has a new PID"

echo "Through lamppost, and removing"
is "lamppost db list" "$(as_user "$P/lamppost db list" | awk 'NR > 1 { print $1 ":" $2 ":" $3 ":" $4 ":" $5 }' | tr '\n' ' ')" \
    "cache:valkey:6379:running:yes maria:mariadb:3307:stopped:no notes:sqlite:-:ready:no pg:postgresql:5432:running:no pg2:postgresql:5433:stopped:no "
run remove pg
matches "remove a running instance" "$RC:$OUT" "^0:Stopping pg...
Removed pg\. Its data is kept in $D/\.trash/pg-[0-9]{8}-[0-9]{6} - delete that folder to free the space\.\$"
listening 5432 && fail "5432 is free again"; ok "5432 is free again"
run stop
is "stop: what runs" "$RC:$OUT" "0:Stopping cache..."
for port in 5432 5433 3307 6379; do listening $port && fail "port $port is still in use"; done
ok "no port is in use any more"
is "no database server is left running" "$(pgrep -u tester -c -f "$D" || true)" 0

echo "Container engines without Podman"
# (the shell version said nothing here: its podman() function made the
# check for the podman command always succeed, and create failed later)
for e in mysql mongodb; do
    label=$([ $e = mysql ] && echo MySQL || echo MongoDB)
    run create "x$e" --engine "$e"
    is "create $e without Podman" "$RC:$ERR" "3:lamppost db: $label runs in a rootless Podman container, because no distribution package can be used (see the README). Podman is not installed. Install it with: $([ $FAMILY = deb ] && echo sudo apt install || echo sudo dnf install) podman"
done
is "engines: they are not installed" "$(as_user "$P/lamppost db engines" | sed -n '/^\[mysql\]$/,/^$/p;/^\[mongodb\]$/,/^$/p' | grep -c '^installed = no')" 2

echo "databases: all $PASSED checks passed ($FAMILY)"
