#!/bin/bash
#
# "lamppost logs": list, tail, filter and follow log files - including log
# rotation, truncation and a large file - in a throw-away prefix.
#
#   tests/logs.sh
#
# Needs python3 (to write a large file) and the tools built (cargo build
# --release in tools/, or LAMPPOST_TOOLS=<folder with the binaries>).
# Nothing outside a temporary folder is touched.
set -euo pipefail

if [ "$(id -u)" -eq 0 ]; then
    # LAMPPost never runs as root; in a container (CI) the test goes on as "nobody"
    command -v setpriv >/dev/null || { echo "tests/logs.sh: run this as a normal user (or install util-linux for setpriv)" >&2; exit 1; }
    exec setpriv --reuid=65534 --regid=65534 --clear-groups -- "$0" "$@"
fi

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TOOLS=${LAMPPOST_TOOLS:-$ROOT/tools/target/release}
[ -x "$TOOLS/lamppost-logs" ] || { echo "tests/logs.sh: $TOOLS/lamppost-logs is missing - run: cd tools && cargo build --release" >&2; exit 1; }
T=$(mktemp -d)
PREFIX=$T/prefix
PASSED=0
FOLLOWER=
cleanup() {
    [ -n "$FOLLOWER" ] && kill "$FOLLOWER" 2>/dev/null
    rm -rf "$T"
}
trap cleanup EXIT

ok() { PASSED=$((PASSED + 1)); echo "  ok    $1"; }
fail() { echo "  FAIL  $1" >&2; exit 1; }
is() {  # <description> <got> <expected>
    if [ "$2" = "$3" ]; then ok "$1"; else fail "$1: got '$2', expected '$3'"; fi
}
logs() { "$PREFIX/lamppost-logs" --prefix "$PREFIX" "$@"; }
appears() {  # <text> <file>: within 8 seconds
    for _ in $(seq 1 80); do
        grep -qF -- "$1" "$2" 2>/dev/null && return 0
        sleep 0.1
    done
    return 1
}

mkdir -p "$PREFIX"/{apache/logs,php/logs,databases/main/logs,apps/shop/logs,apps/NotAnApp/logs}
cp "$TOOLS/lamppost-logs" "$PREFIX/"
ERRORS=$PREFIX/apache/logs/error_log
for i in $(seq 1 120); do echo "[core:notice] line $i of the error log"; done > "$ERRORS"
{
    echo "[php:warn] PHP Warning:  Undefined variable \$x in /opt/lamppost/htdocs/a.php"
    echo "[php:error] PHP Fatal error:  Uncaught Exception in /opt/lamppost/htdocs/b.php"
    echo "[core:notice] the last line"
} >> "$ERRORS"
{
    echo '127.0.0.1 - - [05/Oct/2026:10:00:00 +0200] "GET / HTTP/1.1" 200 512'
    echo '127.0.0.1 - - [05/Oct/2026:10:00:01 +0200] "GET /missing HTTP/1.1" 404 196'
    echo '127.0.0.1 - - [05/Oct/2026:10:00:02 +0200] "POST /buy HTTP/1.1" 500 0'
} > "$PREFIX/apache/logs/access_log"
printf '[instance]\nengine = postgresql\n' > "$PREFIX/databases/main/instance.ini"
echo "initdb output" > "$PREFIX/databases/main/logs/initdb.log"
echo "LOG:  database system is ready to accept connections" > "$PREFIX/databases/main/logs/postgresql.log"
printf '[instance]\nport = 5173\n' > "$PREFIX/apps/shop/instance.ini"
printf '\033[32m  VITE v7.1.0\033[0m  ready in 300 ms\n' > "$PREFIX/apps/shop/logs/app.log"
echo "x" > "$PREFIX/apps/NotAnApp/logs/app.log"

echo "lamppost logs"
LIST=$(logs --list)
case "$LIST" in *"apache "*"db:main"*"app:shop"*) ok "the list has modules, database instances and apps" ;; *) echo "$LIST"; fail "list" ;; esac
case "$LIST" in *initdb*|*NotAnApp*) fail "the list leaves out what is not a server log" ;; *) ok "the list leaves out what is not a server log" ;; esac
case "$LIST" in *"php "*"not written yet"*) ok "a log that was never written is listed as such" ;; *) fail "missing log in the list" ;; esac
case "$(logs --list --ini)" in *"ids = apache apache-access"*"[db:main]"*"path = $PREFIX/databases/main/logs/postgresql.log"*) ok "the list for the control panel" ;; *) fail "list --ini" ;; esac
is "no log named: the list" "$(logs | head -n1)" "$(printf '%s\n' "$LIST" | head -n1)"
is "the last 50 lines by default" "$(logs apache | wc -l | tr -d " ")" "50"
is "-n 3" "$(logs apache -n 3 | head -n1)" "[php:warn] PHP Warning:  Undefined variable \$x in /opt/lamppost/htdocs/a.php"
is "-n more than the file has" "$(logs apache -n 5000 | wc -l | tr -d " ")" "123"
is "--level error" "$(logs apache -n 200 --level error)" "[php:error] PHP Fatal error:  Uncaught Exception in /opt/lamppost/htdocs/b.php"
is "--level warn: warnings and errors" "$(logs apache -n 200 --level warn | wc -l | tr -d " ")" "2"
is "--grep, whatever the case" "$(logs apache -n 200 --grep 'LINE 77 ')" "[core:notice] line 77 of the error log"
is "--levels marks every line" "$(logs apache -n 3 --levels | cut -f1 | tr -d '\n')" "WEI"
is "an access log: status 200, 404, 500" "$(logs apache-access --levels | cut -f1 | tr -d '\n')" "IWE"
is "colour codes are removed" "$(logs app:shop)" "  VITE v7.1.0  ready in 300 ms"
is "a database instance's log" "$(logs db:main)" "LOG:  database system is ready to accept connections"
if logs nothing-like-this >/dev/null 2>&1; then fail "an unknown log is refused"; else ok "an unknown log is refused"; fi
if logs php >/dev/null 2>&1; then fail "a log that was never written"; else ok "a log that was never written says so"; fi

echo "A large file"
BIG=$PREFIX/php/logs/php-fpm.log
python3 - "$BIG" <<'PYEOF'
import sys
with open(sys.argv[1], "w") as fh:
    for i in range(600000):
        fh.write(f"[05-Oct-2026 10:00:00] NOTICE: line {i} with some padding to make it longer ........\n")
PYEOF
START=${EPOCHREALTIME//[.,]/}  # microseconds (bash 5; macOS's date has no %N)
LAST=$(logs php-fpm -n 2)
MS=$(( (${EPOCHREALTIME//[.,]/} - START) / 1000 ))
is "the end of a $(du -h "$BIG" | cut -f1) file" "$(printf '%s\n' "$LAST" | tail -n1 | grep -o 'line [0-9]*')" "line 599999"
[ "$MS" -lt 1500 ] && ok "without reading the whole file ($MS ms)" || fail "reading the end took $MS ms"

echo "Following"
OUT=$T/follow.out
# started directly, not through the function: $! must be the tool itself
"$PREFIX/lamppost-logs" --prefix "$PREFIX" apache -n 1 -f --levels > "$OUT" 2>&1 &
FOLLOWER=$!
appears "the last line" "$OUT" || fail "follow starts with the end of the file"
ok "follow starts with the end of the file"
echo "[core:error] appended while following" >> "$ERRORS"
appears "E	[core:error] appended while following" "$OUT" && ok "a new line appears, with its level" || fail "a new line appears"
printf 'half a line' >> "$ERRORS"
sleep 1.5
if grep -q "half a line" "$OUT"; then fail "an unfinished line waits for its end"; else ok "an unfinished line waits for its end"; fi
echo " - now complete" >> "$ERRORS"
appears "half a line - now complete" "$OUT" && ok "and appears as one line once it is complete" || fail "completed line"
# rotation as logrotate does it: the file is moved away, a new one begins
echo "[core:notice] last line before the rotation" >> "$ERRORS"
mv "$ERRORS" "$ERRORS.1"
echo "[core:notice] first line after the rotation" > "$ERRORS"
appears "first line after the rotation" "$OUT" && ok "it follows the new file after a rotation" || fail "rotation"
grep -qF "last line before the rotation" "$OUT" && ok "nothing written before the rotation is lost" || fail "line before the rotation"
grep -qxF "!	rotated" "$OUT" && ok "and says that the log was rotated" || fail "rotation note"
# truncation ("copytruncate", or someone emptying the file)
: > "$ERRORS"
sleep 1.5
echo "[core:notice] first line after the truncation" >> "$ERRORS"
appears "first line after the truncation" "$OUT" && ok "it goes on after the file was emptied" || fail "truncation"
kill "$FOLLOWER"; wait "$FOLLOWER" 2>/dev/null || true; FOLLOWER=
# a log that does not exist yet
"$PREFIX/lamppost-logs" --prefix "$PREFIX" php -f --levels > "$OUT" 2>&1 &
FOLLOWER=$!
appears "!	waiting" "$OUT" || fail "it waits for a log that does not exist yet"
echo "PHP Warning:  the first PHP error" > "$PREFIX/php/logs/php_error_log"
appears "W	PHP Warning:  the first PHP error" "$OUT" && ok "it waits for a log that does not exist yet" || fail "created log"
kill "$FOLLOWER"; wait "$FOLLOWER" 2>/dev/null || true; FOLLOWER=
is "following ends without leaving a process" "$(pgrep -f "$PREFIX/lamppost-logs" | wc -l | tr -d " ")" "0"

echo "logs: all $PASSED checks passed"
