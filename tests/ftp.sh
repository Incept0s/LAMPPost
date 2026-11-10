#!/bin/bash
#
# FTP server: start -> log in -> upload, list, download, rename, delete ->
# stop, in a throw-away prefix - with the clients LAMPPost users have
# (Python's ftplib stands in for FileZilla & co., curl for scripts).
#
#   tests/ftp.sh
#
# Needs python3 and curl, and the tools built (cargo build --release in
# tools/, or LAMPPOST_TOOLS=<folder with the binaries>). Nothing outside a
# temporary folder is touched, and no port below 1024 is used.
set -euo pipefail

if [ "$(id -u)" -eq 0 ]; then
    # LAMPPost never runs as root; in a container (CI) the test goes on as "nobody"
    command -v setpriv >/dev/null || { echo "tests/ftp.sh: run this as a normal user (or install util-linux for setpriv)" >&2; exit 1; }
    exec setpriv --reuid=65534 --regid=65534 --clear-groups -- "$0" "$@"
fi

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TOOLS=${LAMPPOST_TOOLS:-$ROOT/tools/target/release}
[ -x "$TOOLS/lamppost-ftpd" ] || { echo "tests/ftp.sh: $TOOLS/lamppost-ftpd is missing - run: cd tools && cargo build --release" >&2; exit 1; }
T=$(mktemp -d)
PREFIX=$T/prefix
PASSED=0

cleanup() {
    [ -f "$PREFIX/ftp/ftpd.pid" ] && kill "$(cat "$PREFIX/ftp/ftpd.pid")" 2>/dev/null
    rm -rf "$T"
}
trap cleanup EXIT

ok() { PASSED=$((PASSED + 1)); echo "  ok    $1"; }
fail() { echo "  FAIL  $1" >&2; exit 1; }
is() {  # <description> <got> <expected>
    if [ "$2" = "$3" ]; then ok "$1"; else fail "$1: got '$2', expected '$3'"; fi
}
free_port() {
    python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'
}

FTP=$(free_port)
PASSIVE=$(free_port)
mkdir -p "$PREFIX"/{ftp/logs,htdocs,readonly}
cp "$TOOLS/lamppost-ftpd" "$PREFIX/ftp/"
cat > "$PREFIX/ftp/lamppost-ftp.ini" <<EOF
[server]
address = 127.0.0.1
port = $FTP
passive_ports = $PASSIVE-$PASSIVE
banner = LAMPPost FTP Server ready

[user:lamppost]
password = s3cret = really
home = $PREFIX/htdocs
permissions = elradfmwMT

[user:viewer]
password = look
home = $PREFIX/readonly
permissions = elr
EOF
echo "outside" > "$PREFIX/secret.txt"
ln -s "$PREFIX/secret.txt" "$PREFIX/htdocs/escape.txt"
echo "hello" > "$PREFIX/readonly/index.html"

echo "FTP server"
"$PREFIX/ftp/lamppost-ftpd" --prefix "$PREFIX" >>"$PREFIX/ftp/logs/ftpd.out" 2>&1 &
for _ in $(seq 1 50); do [ -f "$PREFIX/ftp/ftpd.pid" ] && break; sleep 0.1; done
[ -f "$PREFIX/ftp/ftpd.pid" ] && ok "the server starts and writes its PID file" || { cat "$PREFIX/ftp/logs/ftpd.out"; fail "start"; }

# every line the script prints is a check: "ok <what>" or "FAIL <what>"
python3 - "$FTP" "$PREFIX" <<'PYEOF' > "$T/ftplib.out" 2>&1 || true
import ftplib, io, os, sys
port, prefix = int(sys.argv[1]), sys.argv[2]
home = os.path.join(prefix, "htdocs")

def check(what, cond):
    print(("ok   " if cond else "FAIL ") + what, flush=True)

def refused(what, call, code="550"):
    try:
        call()
        check(what, False)
    except ftplib.error_perm as e:
        check(what, str(e).startswith(code))

ftp = ftplib.FTP()
check("the banner", ftp.connect("127.0.0.1", port, timeout=10).startswith("220 LAMPPost FTP Server ready"))
refused("a wrong password is refused", lambda: ftp.login("lamppost", "wrong"), "530")
ftp = ftplib.FTP()
ftp.connect("127.0.0.1", port, timeout=10)
check("log in (a password with \" = \" in it)", ftp.login("lamppost", "s3cret = really").startswith("230"))
check("the home folder is /", ftp.pwd() == "/")
feat = ftp.sendcmd("FEAT"); check("FEAT lists MLST and UTF8", "MLST" in feat and "UTF8" in feat)
ftp.mkd("site")
ftp.cwd("site")
check("MKD and CWD", ftp.pwd() == "/site")
data = bytes(range(256)) * 4000
ftp.storbinary("STOR blob.bin", io.BytesIO(data))
check("upload (STOR, binary)", open(os.path.join(home, "site/blob.bin"), "rb").read() == data)
got = io.BytesIO(); ftp.retrbinary("RETR blob.bin", got.write)
check("download (RETR) is byte for byte", got.getvalue() == data)
check("SIZE", ftp.size("blob.bin") == len(data))
check("MDTM", ftp.sendcmd("MDTM blob.bin").startswith("213 2"))
got = io.BytesIO(); ftp.retrbinary("RETR blob.bin", got.write, rest=1000)
check("resume a download (REST)", got.getvalue() == data[1000:])
ftp.storbinary("APPE blob.bin", io.BytesIO(b"tail"))
check("append (APPE)", open(os.path.join(home, "site/blob.bin"), "rb").read() == data + b"tail")
ftp.storlines("STOR notes.txt", io.BytesIO(b"one\r\ntwo\r\n"))
check("an ASCII upload gets this system's line ends", open(os.path.join(home, "site/notes.txt"), "rb").read() == b"one\ntwo\n")
lines = []; ftp.retrlines("LIST", lines.append)
check("LIST", any(l.startswith("-rw") and l.endswith(" blob.bin") for l in lines))
check("NLST", sorted(ftp.nlst()) == ["blob.bin", "notes.txt"])
facts = dict(ftp.mlsd())
check("MLSD", facts["blob.bin"]["type"] == "file" and facts["blob.bin"]["size"] == str(len(data) + 4))
check("MLST", "type=file" in ftp.sendcmd("MLST notes.txt"))
ftp.rename("notes.txt", "renamed.txt")
check("rename (RNFR/RNTO)", os.path.exists(os.path.join(home, "site/renamed.txt")))
ftp.sendcmd("SITE CHMOD 600 renamed.txt")
check("SITE CHMOD", oct(os.stat(os.path.join(home, "site/renamed.txt")).st_mode & 0o777) == "0o600")
ftp.sendcmd("MFMT 20200102030405 renamed.txt")
check("MFMT", ftp.sendcmd("MDTM renamed.txt") == "213 20200102030405")
ftp.set_pasv(False)
got = io.BytesIO(); ftp.retrbinary("RETR renamed.txt", got.write)
check("active mode (PORT)", got.getvalue() == b"one\ntwo\n")
ftp.set_pasv(True)
refused("a folder with files cannot be removed", lambda: ftp.rmd("/site"))
ftp.delete("renamed.txt"); ftp.delete("blob.bin")
check("DELE", os.listdir(os.path.join(home, "site")) == [])
ftp.cwd("/"); ftp.rmd("site")
check("RMD", not os.path.exists(os.path.join(home, "site")))
ftp.cwd("../../../..")
check("\"..\" never leaves the home folder", ftp.pwd() == "/")
refused("a path outside is not found", lambda: ftp.retrbinary("RETR ../secret.txt", lambda b: None))
refused("a symlink that leads outside is refused", lambda: ftp.retrbinary("RETR escape.txt", lambda b: None))
refused("nor can it be listed through", lambda: ftp.sendcmd("SIZE escape.txt"))
refused("CWD into a file", lambda: ftp.cwd("escape.txt"))
ftp.quit()

ro = ftplib.FTP()
ro.connect("127.0.0.1", port, timeout=10)
ro.login("viewer", "look")
got = io.BytesIO(); ro.retrbinary("RETR index.html", got.write)
check("a second user has their own home folder", got.getvalue() == b"hello\n")
refused("permissions: no upload without w", lambda: ro.storbinary("STOR x.txt", io.BytesIO(b"x")))
refused("permissions: no delete without d", lambda: ro.delete("index.html"))
refused("permissions: no mkdir without m", lambda: ro.mkd("new"))
ro.quit()

anon = ftplib.FTP()
anon.connect("127.0.0.1", port, timeout=10)
refused("nothing without logging in", lambda: anon.sendcmd("PWD"), "530")
anon.close()
PYEOF
while read -r verdict what; do
    case "$verdict" in
        ok) ok "$what" ;;
        FAIL) fail "$what" ;;
        *) cat "$T/ftplib.out"; fail "the ftplib checks stopped" ;;
    esac
done < "$T/ftplib.out"
[ "$(grep -c . "$T/ftplib.out")" -ge 34 ] || { cat "$T/ftplib.out"; fail "the ftplib checks did not all run"; }

if command -v curl >/dev/null 2>&1; then
    printf 'from curl\n' > "$T/up.txt"
    curl -s -T "$T/up.txt" "ftp://lamppost:s3cret%20%3D%20really@127.0.0.1:$FTP/curl.txt"
    is "curl uploads (EPSV)" "$(cat "$PREFIX/htdocs/curl.txt")" "from curl"
    is "curl downloads" "$(curl -s "ftp://lamppost:s3cret%20%3D%20really@127.0.0.1:$FTP/curl.txt")" "from curl"
    case "$(curl -s "ftp://lamppost:s3cret%20%3D%20really@127.0.0.1:$FTP/")" in
        *curl.txt*) ok "curl lists a folder" ;; *) fail "curl lists a folder" ;;
    esac
else
    echo "curl: SKIPPED (not installed)"
fi

echo "Log and stopping"
LOG=$PREFIX/ftp/logs/ftpd.log
grep -q "USER 'lamppost' logged in." "$LOG" && ok "logins are logged" || fail "login log line"
grep -q "USER 'lamppost' failed login." "$LOG" && ok "failed logins are logged" || fail "failed login log line"
grep -q "STOR /site/blob.bin completed=1" "$LOG" && ok "transfers are logged" || fail "transfer log line"
kill "$(cat "$PREFIX/ftp/ftpd.pid")"
for _ in $(seq 1 50); do [ -f "$PREFIX/ftp/ftpd.pid" ] || break; sleep 0.1; done
[ ! -e "$PREFIX/ftp/ftpd.pid" ] && ok "the server stops and removes its PID file" || fail "stop"
grep -q "LAMPPost FTP server stopped" "$LOG" && ok "and says so in its log" || fail "stop log line"

echo "ftp: all $PASSED checks passed"
