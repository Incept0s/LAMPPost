#!/bin/bash
#
# The modules for real: Apache, MariaDB, the FTP server and the mail catcher
# started, checked, restarted and stopped with "lamppost", a port in use, a
# PID file that lies, and Tomcat installed on demand ("lamppost install",
# what the control panel's Install dialog runs) and started.
#
# Runs as root INSIDE a throw-away container - it installs packages, so it
# refuses to run anywhere else:
#
#   podman run --rm --sysctl net.ipv4.ip_unprivileged_port_start=21 \
#       -v "$PWD":/src:ro -v <folder with the tools>:/tools:ro \
#       fedora:43 /src/tests/container/modules.sh
#
# (also debian:13 and ubuntu:24.04). The tools are LAMPPost's Rust programs
# (tests/in-containers.sh builds them; LAMPPOST_TOOLS=<folder> elsewhere).
# LAMPPost is installed and used by a normal user; "pkexec" is sudo.
set -euo pipefail

[ -e /run/.containerenv ] || [ -e /.dockerenv ] || [ -n "${GITHUB_ACTIONS:-}" ] || {
    echo "tests/container/modules.sh: only for a throw-away container" >&2; exit 1; }
[ "$(id -u)" -eq 0 ] || { echo "run it as root inside the container" >&2; exit 1; }

SRC=$(cd "$(dirname "$0")/../.." && pwd)
TOOLS=${LAMPPOST_TOOLS:-/tools}
PASSED=0
ok() { PASSED=$((PASSED + 1)); echo "  ok    $1"; }
fail() { echo "  FAIL  $1" >&2; exit 1; }
is() {  # <description> <got> <expected>
    if [ "$2" = "$3" ]; then ok "$1"; else fail "$1: got '$2', expected '$3'"; fi
}
as_user() { su tester -c "cd /home/tester && $*"; }
run() {  # <lamppost arguments>: OUT, ERR and RC of one run as the user
    set +e
    OUT=$(as_user "/opt/lamppost/lamppost $*" 2>/tmp/stderr)
    RC=$?
    set -e
    ERR=$(cat /tmp/stderr)
}
code() { curl -s -o /dev/null -m 20 -w '%{http_code}' "$1"; }
listening() { ss -Htln "sport = :$1" | grep -q .; }
status_of() {  # <module names and states>: the expected "lamppost status"
    printf '%-13s %-8s %s\n' Module Status PID
    while [ $# -gt 0 ]; do
        if [ "$2" = stopped ]; then printf '%-13s %-8s\n' "$1" stopped
        else printf '%-13s %-8s %s\n' "$1" running "$2"; fi
        shift 2
    done
}
pidof_file() { head -n1 "$1" | tr -dc '0-9'; }

echo "Preparing the container"
if command -v dnf >/dev/null; then
    FAMILY=rpm
    dnf -y -q install --setopt=install_weak_deps=False httpd mod_ssl php-fpm php-cli mariadb-server mariadb \
        openssl iproute python3 sudo curl findutils procps-ng util-linux tar >/dev/null 2>&1
    TOMCAT_PACKAGES=$'tomcat\ntomcat-webapps\ntomcat-admin-webapps'
else
    FAMILY=deb
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq >/dev/null
    apt-get install -y -qq --no-install-recommends apache2 php-fpm php-cli mariadb-server mariadb-client \
        openssl iproute2 python3 sudo curl ca-certificates procps >/dev/null 2>&1
    TOMCAT_PACKAGES=$'tomcat10\ntomcat10-admin'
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
as_user "cd lamppost && ./install.sh --skip-packages" > /tmp/install.log 2>&1 || { tail -20 /tmp/install.log; fail "install.sh"; }
ok "LAMPPost installs as a normal user"

echo "Apache and MariaDB"
ALL_STOPPED=$(status_of Apache stopped MariaDB stopped "FTP Server" stopped "Mail Catcher" stopped Tomcat stopped)
run status
is "status: all stopped" "$RC:$OUT" "0:$ALL_STOPPED"
run start
is "start: Apache and MariaDB" "$RC:$OUT" $'0:Starting Apache...\nStarting MariaDB...'
is "the dashboard answers" "$(code http://localhost/dashboard/)" 200
is "MariaDB answers on its socket" "$(as_user "mariadb -S /opt/lamppost/tmp/mysql.sock -u root -N -e 'SELECT 1+1'")" 2
APACHE=$(pidof_file /opt/lamppost/apache/logs/httpd.pid)
MARIADB=$(pidof_file /opt/lamppost/mariadb/data/mariadb.pid)
run status
is "status: their PIDs" "$OUT" "$(status_of Apache "$APACHE" MariaDB "$MARIADB" "FTP Server" stopped "Mail Catcher" stopped Tomcat stopped)"
[ -n "$(pidof_file /opt/lamppost/tmp/php-fpm.pid)" ] || fail "PHP-FPM runs with Apache"; ok "PHP-FPM runs with Apache"
run start
is "start again: already running" "$RC:$OUT" $'0:Apache is already running\nMariaDB is already running'
run restart apache
is "restart apache" "$RC:$OUT" $'0:Stopping Apache...\nStarting Apache...'
[ "$(pidof_file /opt/lamppost/apache/logs/httpd.pid)" != "$APACHE" ] || fail "Apache has a new PID"; ok "Apache has a new PID"
is "the dashboard answers after the restart" "$(code http://localhost/dashboard/)" 200

echo "A port in use, a PID file that lies"
run stop mariadb
is "stop mariadb" "$RC:$OUT" $'0:Stopping MariaDB...'
listening 3306 && fail "3306 is free again"; ok "3306 is free again"
python3 -c 'import socket, time; s = socket.socket(); s.bind(("127.0.0.1", 3306)); s.listen(); time.sleep(60)' &
BLOCKER=$!
for _ in $(seq 1 50); do listening 3306 && break; sleep 0.1; done
run start mariadb
is "start: port in use" "$RC:$OUT:$ERR" "1:Starting MariaDB...:  Port 3306 is already in use (XAMPP or another program?)
  MariaDB: start aborted, required port in use (see above)"
kill "$BLOCKER"; wait "$BLOCKER" 2>/dev/null || true
run start mariadb
is "start once the port is free" "$RC:$OUT" $'0:Starting MariaDB...'
run stop apache
is "stop apache" "$RC:$OUT" $'0:Stopping Apache...'
[ -e /opt/lamppost/tmp/php-fpm.pid ] && fail "PHP-FPM's PID file is removed"; ok "PHP-FPM's PID file is removed"
is "PHP-FPM has stopped" "$(ps -u tester -o stat=,comm= | awk '$1 !~ /^Z/ && $2 ~ /php-fpm/' | wc -l | tr -d ' ')" 0
as_user "echo 1 > /opt/lamppost/apache/logs/httpd.pid"
run status
case "$OUT" in *"Apache        stopped"*) ok "a PID that is not Apache's counts as stopped" ;; *) fail "stale PID: $OUT" ;; esac
run start apache
is "Apache starts over the stale PID file" "$RC:$OUT" $'0:Starting Apache...'
is "the dashboard answers" "$(code http://localhost/dashboard/)" 200

echo "The FTP server and the mail catcher"
run start ftp mail
is "start ftp mail" "$RC:$OUT" $'0:Starting FTP Server...\nStarting Mail Catcher...'
is "FTP greets" "$(python3 -c 'import ftplib; print(ftplib.FTP("127.0.0.1", timeout=10).getwelcome()[:3])')" 220
python3 -c '
import smtplib
with smtplib.SMTP("127.0.0.1", 25, timeout=10) as s:
    s.sendmail("shop@example.test", ["you@example.test"], "Subject: modules test\r\n\r\nhello\r\n")'
case "$(as_user "/opt/lamppost/lamppost mail list")" in *"modules test"*) ok "the mail catcher caught a mail" ;; *) fail "lamppost mail list" ;; esac

echo "Tomcat, installed on demand"
run start tomcat
is "start: not installed" "$RC:$ERR" "3:  Tomcat: not installed (run: lamppost install tomcat)"
run missing tomcat
is "missing tomcat" "$RC:$OUT" "0:$TOMCAT_PACKAGES"
run install tomcat
is "install tomcat: exit code" "$RC" 0
is "install tomcat: what it installs" "$(head -n1 <<< "$OUT")" "Installing: $(echo $TOMCAT_PACKAGES) "
is "install tomcat: ready" "$(tail -n1 <<< "$OUT")" "Ready"
run missing tomcat
is "nothing missing any more" "$RC:$OUT" "0:"
is "Tomcat's configuration belongs to the user" "$(stat -c %U /opt/lamppost/tomcat/conf/server.xml)" tester
grep -q '<Connector port="8080" address="127.0.0.1"' /opt/lamppost/tomcat/conf/server.xml || fail "Tomcat listens on 127.0.0.1 only"
ok "Tomcat listens on 127.0.0.1 only"
run start tomcat
is "start tomcat" "$RC:$OUT:$ERR" "0:Starting Tomcat...:"
is "Tomcat answers" "$(code http://localhost:8080/)" 200
TOMCAT=$(pidof_file /opt/lamppost/tomcat/temp/tomcat.pid)
FTP=$(pidof_file /opt/lamppost/ftp/ftpd.pid)
MAIL=$(pidof_file /opt/lamppost/mail/mail.pid)
APACHE=$(pidof_file /opt/lamppost/apache/logs/httpd.pid)
MARIADB=$(pidof_file /opt/lamppost/mariadb/data/mariadb.pid)
run status
is "status: everything runs" "$OUT" "$(status_of Apache "$APACHE" MariaDB "$MARIADB" "FTP Server" "$FTP" "Mail Catcher" "$MAIL" Tomcat "$TOMCAT")"

echo "Stopping everything"
run stop
is "stop: all of them, in order" "$RC:$OUT" $'0:Stopping Apache...\nStopping MariaDB...\nStopping FTP Server...\nStopping Mail Catcher...\nStopping Tomcat...'
run status
is "status: all stopped" "$OUT" "$ALL_STOPPED"
for port in 80 443 3306 21 25 8080 8005; do listening "$port" && fail "port $port is still in use"; done
ok "no port is in use any more"
is "no server is left running" "$(pgrep -u tester -c -f '/opt/lamppost' || true)" 0
[ -e /opt/lamppost/tomcat/temp/tomcat.pid ] && fail "Tomcat's PID file is removed"; ok "Tomcat's PID file is removed"

echo "modules: all $PASSED checks passed ($FAMILY)"
