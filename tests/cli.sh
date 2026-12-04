#!/bin/bash
#
# The "lamppost" command line tool without real servers, in a throw-away
# prefix: usage, module names, status and lying PID files, start, stop and
# restart of stand-in programs (including one that ignores SIGTERM), the
# port checks, the exit codes, and handing over to the readers and addons.
#
#   tests/cli.sh
#
# Runs the "lamppost" built in tools/ (cargo build --release, or
# LAMPPOST_TOOLS=<folder with the binaries>); LAMPPOST_CLI=<program> tests
# another one, for example the old shell script. Needs python3; works on
# Linux and macOS. Real
# Apache, MariaDB and Tomcat are tested by tests/container/modules.sh.
set -euo pipefail

if [ "$(id -u)" -eq 0 ]; then
    # LAMPPost never runs as root; in a container (CI) the test goes on as "nobody"
    command -v setpriv >/dev/null || { echo "tests/cli.sh: run this as a normal user (or install util-linux for setpriv)" >&2; exit 1; }
    exec setpriv --reuid=65534 --regid=65534 --clear-groups -- "$0" "$@"
fi

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TOOLS=${LAMPPOST_TOOLS:-$ROOT/tools/target/release}
CLI=${LAMPPOST_CLI:-$TOOLS/lamppost}
[ -x "$CLI" ] || { echo "tests/cli.sh: $CLI is missing - run: cd tools && cargo build --release" >&2; exit 1; }
CLI=$(cd "$(dirname "$CLI")" && pwd)/$(basename "$CLI")
T=$(mktemp -d)
PREFIX=$T/prefix
MACOS=0; [ "$(uname -s)" = Darwin ] && MACOS=1
PASSED=0
FAKES=()
cleanup() {
    local p
    for p in "${FAKES[@]}"; do kill -KILL "$p" 2>/dev/null || true; done
    for p in $(cat "$PREFIX"/ftp/ftpd.pid "$PREFIX"/mail/mail.pid 2>/dev/null); do
        command_of "$p" | grep -qF "$PREFIX" && kill -KILL "$p" 2>/dev/null
    done
    rm -rf "$T"
}
trap cleanup EXIT

ok() { PASSED=$((PASSED + 1)); echo "  ok    $1"; }
fail() { echo "  FAIL  $1" >&2; exit 1; }
is() {  # <description> <got> <expected>
    if [ "$2" = "$3" ]; then ok "$1"; else fail "$1: got '$2', expected '$3'"; fi
}
run() {  # <arguments...>: OUT, ERR and RC of one run
    set +e
    OUT=$(LAMPPOST_PREFIX=$PREFIX "$CLI" "$@" 2>"$T/stderr")
    RC=$?
    set -e
    ERR=$(cat "$T/stderr")
}
fake() {  # <pid file> <text> [stubborn]: a stand-in server whose command line
    # carries <text>; like a real server it is no child of this script.
    # "stubborn" ignores SIGTERM.
    local code='import time; time.sleep(600)'
    [ "${3:-}" = stubborn ] && code="import signal; signal.signal(signal.SIGTERM, signal.SIG_IGN); $code"
    (python3 -c "$code" "$2" </dev/null >/dev/null 2>&1 & echo $! > "$1")
    FAKES+=("$(cat "$1")")
    # until it has become python: right after the fork it is still a shell
    for _ in $(seq 1 50); do command_of "$(cat "$1")" | grep -qF -- "$2" && break; sleep 0.1; done
}
command_of() {  # <pid>: its command line, nothing for a zombie
    if [ $MACOS -eq 1 ]; then
        ps -p "$1" -o stat= 2>/dev/null | grep -q Z || ps -ww -p "$1" -o command= 2>/dev/null
    else
        { tr '\0' ' ' < "/proc/$1/cmdline"; } 2>/dev/null
    fi
}
alive() { command_of "$1" | grep -q .; }
status_of() {  # <module names and states>: the expected "lamppost status"
    printf '%-13s %-8s %s\n' Module Status PID
    while [ $# -gt 0 ]; do
        if [ "$2" = stopped ]; then printf '%-13s %-8s\n' "$1" stopped
        else printf '%-13s %-8s %s\n' "$1" running "$2"; fi
        shift 2
    done
}
port_limit() {  # macOS lets every program use ports below 1024
    if [ $MACOS -eq 1 ]; then echo 0
    else cat /proc/sys/net/ipv4/ip_unprivileged_port_start 2>/dev/null || echo 1024; fi
}
port_busy() {
    if [ $MACOS -eq 1 ]; then netstat -an -p tcp | awk '$NF == "LISTEN" { print $4 }' | grep -q "\.$1\$"
    else ss -Htln "sport = :$1" | grep -q .; fi
}

mkdir -p "$PREFIX"/{apache/logs,apache/conf,mariadb/data,ftp,mail,tomcat/temp,tmp,php,addons}
cp "$ROOT/src/distro.sh" "$PREFIX/"

HELP='LAMPPost command line tool (like XAMPP'"'"'s "lampp")

  lamppost start   [module...]   start modules (default: apache mariadb)
  lamppost stop    [module...]   stop modules  (default: all)
  lamppost restart [module...]
  lamppost status               show all modules
  lamppost missing [module...]  list distribution packages a module still needs
  lamppost install [module...]  install them (asks for the password once)
  lamppost logs [log] [-f]      the log files: list them, show the end of one, follow it
  lamppost mail ...             read the caught mails: list, show, attachment, delete, clear
  lamppost php ...              more PHP versions: list, add, remove, use, default
  lamppost db ...               database instances (lamppost-db addon)
  lamppost app ...              Vite and npm dev servers (lamppost-node addon)

Modules: apache mariadb ftp mail tomcat all
Everything runs as your user - no password needed. Ports below 1024 are
unlocked by /etc/sysctl.d/50-lamppost.conf (created by install.sh); macOS
allows them for every program.

Exit codes: 0 ok, 1 failed, 2 usage, 3 a module is not installed.'

echo "Usage and module names"
run
is "no command: usage" "$OUT" "$HELP"; is "no command: exit code 2" "$RC" 2
run --help
is "--help: usage, exit code 2" "$RC:$OUT" "2:$HELP"
run frobnicate
is "unknown command: usage, exit code 2" "$RC:$OUT" "2:$HELP"
run start foo
is "unknown module: exit code 2" "$RC" 2
is "unknown module: says so" "$ERR" "lamppost: unknown module 'foo'"
is "unknown module: nothing started" "$OUT" ""
run stop apache foo
is "one unknown module stops nothing" "$RC:$OUT" "2:"
run missing foo
is "missing: unknown module, exit code 2" "$RC" 2

echo "Status and PID files"
ALL_STOPPED=$(status_of Apache stopped MariaDB stopped "FTP Server" stopped "Mail Catcher" stopped Tomcat stopped)
run status
is "status: all stopped" "$OUT" "$ALL_STOPPED"; is "status: exit code 0" "$RC" 0
echo $$ > "$PREFIX/apache/logs/httpd.pid"                      # a live process, but not Apache
echo "garbage" > "$PREFIX/mariadb/data/mariadb.pid"
: > "$PREFIX/ftp/ftpd.pid"
echo 999999999 > "$PREFIX/mail/mail.pid"
run status
is "PID files that lie count as stopped" "$OUT" "$ALL_STOPPED"
rm -f "$PREFIX"/apache/logs/httpd.pid "$PREFIX"/mariadb/data/mariadb.pid "$PREFIX"/ftp/ftpd.pid "$PREFIX"/mail/mail.pid

echo "Modules that are not installed"
run start
is "start: default is apache and mariadb" "$OUT" $'Starting Apache...\nStarting MariaDB...'
is "start: not installed" "$ERR" $'  Apache: not installed (run: lamppost install apache)\n  MariaDB: not installed (run: lamppost install mariadb)'
is "start: exit code 3" "$RC" 3
run start mysql filezilla mercury tomcat
is "XAMPP's module names" "$OUT" $'Starting MariaDB...\nStarting FTP Server...\nStarting Mail Catcher...\nStarting Tomcat...'
is "LAMPPost's own programs missing" "$ERR" $'  MariaDB: not installed (run: lamppost install mariadb)\n  FTP Server: its program is missing - install LAMPPost again (a package, or ./install.sh with Rust\'s cargo)\n  Mail Catcher: its program is missing - install LAMPPost again (a package, or ./install.sh with Rust\'s cargo)\n  Tomcat: not installed (run: lamppost install tomcat)'
run start tomcat all apache
is "each module once, in their order" "$OUT" $'Starting Tomcat...\nStarting Apache...\nStarting MariaDB...\nStarting FTP Server...\nStarting Mail Catcher...'
run restart tomcat
is "restart of a stopped module only starts it" "$RC:$OUT" $'3:Starting Tomcat...'
run stop
is "stop with nothing running" "$RC:$OUT:$ERR" "0::"

echo "Packages"
run missing ftp mail
is "ftp and mail need no packages" "$RC:$OUT" "0:"
run install ftp mail
is "install: nothing to do" "$RC:$OUT" $'0:All required packages are installed\nReady'
run __root-install nobody ftp
is "__root-install refuses a normal user" "$RC:$ERR" "1:lamppost: __root-install must run as root"
if command -v rpm >/dev/null; then
    installed() { rpm -q "$1" >/dev/null 2>&1; }
    PKGS="httpd mod_ssl php-fpm php-cli php-mysqlnd php-gd php-mbstring php-intl php-xml php-pecl-zip php-sodium phpMyAdmin mariadb-server mariadb tomcat tomcat-webapps tomcat-admin-webapps"
elif command -v dpkg-query >/dev/null; then
    installed() { dpkg-query -W -f='${Status}' "$1" 2>/dev/null | grep -q "ok installed"; }
    PKGS="apache2 php-fpm php-cli php-mysql php-gd php-mbstring php-intl php-xml php-zip phpmyadmin mariadb-server mariadb-client tomcat10 tomcat10-admin"
fi
if [ -n "${PKGS:-}" ]; then
    expected=$(for p in $PKGS; do installed "$p" || echo "$p"; done)
    run missing
    is "missing: the packages not installed, in order" "$RC:$OUT" "0:$expected"
    run missing apache mysql apache
    is "missing: each package once" "$OUT" "$(printf '%s\n' "$expected" | grep -Ev '^(tomcat|$)')"
fi

echo "Stand-ins for running servers"
fake "$PREFIX/apache/logs/httpd.pid" "$PREFIX/apache/conf/httpd.conf"; APACHE=${FAKES[-1]}
fake "$PREFIX/mariadb/data/mariadb.pid" "$PREFIX/mariadb/my.cnf"; MARIADB=${FAKES[-1]}
fake "$PREFIX/ftp/ftpd.pid" "$PREFIX/ftp/lamppost-ftpd" stubborn; FTP=${FAKES[-1]}
fake "$PREFIX/mail/mail.pid" "$PREFIX/mail/mail-catcher"; MAIL=${FAKES[-1]}
fake "$PREFIX/tomcat/temp/tomcat.pid" "catalina.base=$PREFIX/tomcat"; TOMCAT=${FAKES[-1]}
sleep 0.3
run status
is "status: running, with their PIDs" "$OUT" "$(status_of Apache $APACHE MariaDB $MARIADB "FTP Server" $FTP "Mail Catcher" $MAIL Tomcat $TOMCAT)"
run start
is "start: already running" "$RC:$OUT" $'0:Apache is already running\nMariaDB is already running'
run stop mail
is "stop one module" "$RC:$OUT" $'0:Stopping Mail Catcher...'
alive "$MAIL" && fail "the mail stand-in still runs"; ok "SIGTERM ended it"
started=$SECONDS
run stop ftp
is "stop a module that ignores SIGTERM" "$RC:$OUT" $'0:Stopping FTP Server...'
alive "$FTP" && fail "the stubborn stand-in still runs"
[ $((SECONDS - started)) -ge 9 ] || fail "SIGKILL came before the 10 s"; ok "SIGKILL after 10 s"
run restart tomcat
is "restart: stop, then start" "$RC:$OUT" $'3:Stopping Tomcat...\nStarting Tomcat...'
[ -e "$PREFIX/tomcat/temp/tomcat.pid" ] && fail "Tomcat's PID file is still there"; ok "Tomcat's PID file is removed"
started=$SECONDS
run stop
is "stop: all that run" "$RC:$OUT" $'0:Stopping Apache...\nStopping MariaDB...'
alive "$APACHE" && fail "the Apache stand-in still runs"; alive "$MARIADB" && fail "the MariaDB stand-in still runs"
ok "Apache stand-in ended after \"httpd -k stop\" failed ($((SECONDS - started)) s)"
[ -e "$PREFIX/apache/logs/httpd.pid" ] && fail "httpd.pid is still there"; ok "httpd.pid is removed"
run status
is "status: all stopped again" "$OUT" "$ALL_STOPPED"

echo "Starting LAMPPost's own programs (stand-ins)"
cat > "$PREFIX/ftp/lamppost-ftpd" <<'EOF'
#!/bin/sh
# stand-in FTP server: stays in the foreground, writes its PID file
echo "ftpd stand-in: $*"
echo $$ > "$2/ftp/ftpd.pid"
while :; do sleep 0.2; done
EOF
cat > "$PREFIX/mail/mail-catcher" <<'EOF'
#!/bin/sh
# stand-in mail catcher: goes into the background like the real one
[ "$1" = --prefix ] || exit 9
sh -c 'echo $$ > "$1/mail/mail.pid"; while :; do sleep 0.2; done' "$0" "$2" </dev/null >/dev/null 2>&1 &
EOF
chmod 755 "$PREFIX/ftp/lamppost-ftpd" "$PREFIX/mail/mail-catcher"
for m in ftp:21:"FTP Server" mail:25:"Mail Catcher"; do
    key=${m%%:*}; rest=${m#*:}; port=${rest%%:*}; name=${rest#*:}
    run start "$key"
    if [ "$port" -lt "$(port_limit)" ]; then
        is "$key: port $port not allowed" "$RC:$OUT:$ERR" "1:Starting $name...:  Port $port is not allowed for normal users (limit: $(port_limit)).
  Run install.sh again - it sets up /etc/sysctl.d/50-lamppost.conf.
  $name: start aborted, required port in use (see above)"
    elif port_busy "$port"; then
        is "$key: port $port in use" "$RC:$OUT:$ERR" "1:Starting $name...:  Port $port is already in use (XAMPP or another program?)
  $name: start aborted, required port in use (see above)"
    else
        is "$key: starts" "$RC:$OUT:$ERR" "0:Starting $name...:"
        pidfile=$PREFIX/$key/$([ "$key" = ftp ] && echo ftpd || echo mail).pid
        pid=$(cat "$pidfile")
        run status
        echo "$OUT" | grep -qE "^$name +running +$pid\$" || fail "$key: status shows it running ($OUT)"
        ok "$key: status shows it running"
        if [ "$key" = ftp ] && [ $MACOS -eq 0 ]; then
            is "ftp: in a session of its own" "$(ps -o sid= -p "$pid" | tr -d ' ')" "$pid"
            is "ftp: stdin is /dev/null" "$(readlink "/proc/$pid/fd/0")" /dev/null
            is "ftp: output goes to logs/ftpd.out" "$(cat "$PREFIX/ftp/logs/ftpd.out")" "ftpd stand-in: --prefix $PREFIX"
        fi
        run stop "$key"
        is "$key: stops" "$RC:$OUT" "0:Stopping $name..."
    fi
done

echo "Handing over to the readers and the addons"
run logs
is "logs: reader missing" "$RC:$ERR" "3:lamppost: $PREFIX/lamppost-logs is missing - install LAMPPost again."
run mail list
is "mail: reader missing" "$RC:$ERR" "3:lamppost: $PREFIX/mail/lamppost-mail is missing - install LAMPPost again."
printf '#!/bin/sh\nprintf "[%%s]" "$@"; exit ${FAKE_EXIT:-0}\n' > "$PREFIX/lamppost-logs"
cp "$PREFIX/lamppost-logs" "$PREFIX/mail/lamppost-mail"
chmod 755 "$PREFIX/lamppost-logs" "$PREFIX/mail/lamppost-mail"
run logs apache --grep "two words"
is "logs: arguments handed over" "$RC:$OUT" "0:[--prefix][$PREFIX][apache][--grep][two words]"
FAKE_EXIT=7 run mail show latest
is "mail: arguments and exit code handed over" "$RC:$OUT" "7:[--prefix][$PREFIX][show][latest]"
run db list
is "db: addon missing" "$RC:$ERR" "3:lamppost: 'db' needs the lamppost-db addon.
  Install the lamppost-db package, or run ./install.sh --with-db in the source tree."
run app list
is "app: addon missing" "$RC:$ERR" "3:lamppost: 'app' needs the lamppost-node addon.
  Install the lamppost-node package, or run ./install.sh --with-node in the source tree."
VARS="LAMPPOST_OS LAMPPOST_FAMILY BREW_PREFIX BREW_BIN BASH_BIN APACHE_BIN APACHE_MODDIR MIME_TYPES PHPFPM_BIN PHP_BIN MARIADBD_BIN MARIADB_INSTALL_DB MARIADB_CLIENT MARIADB_BASEDIR PMA_DIR PMA_CONF TOMCAT_HOME TOMCAT_CONF TOMCAT_WEBAPPS JAVA_BIN PYTHON_BIN PYTHON_SYSTEM OPENSSL_BIN TOOL_PATH WEB_GROUP PG_BINDIR SQLITE_BIN MARIADB_DUMP NODE_BIN NPM_BIN VALKEY_SERVER VALKEY_CLI"
for a in db node; do
    mkdir -p "$PREFIX/addons/$a/bin"
    cat > "$PREFIX/addons/$a/bin/lamppost-$a" <<EOF
#!/bin/bash
printf "[%s]" "\$@"; echo
for v in $VARS; do echo "\$v=\${!v-unset}"; done
exit 5
EOF
    chmod 755 "$PREFIX/addons/$a/bin/lamppost-$a"
done
run db list
is "db: no addon.ini" "$RC:$ERR" "1:lamppost: lamppost-db uses addon API 'unknown', this LAMPPost supports API 1.
  Update LAMPPost and lamppost-db to the same release."
printf '[addon]\napi = 2\n' > "$PREFIX/addons/db/addon.ini"
run db list
is "db: another addon API" "$RC:$ERR" "1:lamppost: lamppost-db uses addon API '2', this LAMPPost supports API 1.
  Update LAMPPost and lamppost-db to the same release."
printf '[addon]\nname = lamppost-db\n  api = 1\n' > "$PREFIX/addons/db/addon.ini"
printf '[addon]\napi=1\n' > "$PREFIX/addons/node/addon.ini"
DISTRO=$(bash -c '. "$1/distro.sh"; for v in '"$VARS"'; do echo "$v=${!v-unset}"; done' _ "$PREFIX")
run db create "my shop" --engine postgresql
is "db: arguments and exit code handed over" "$RC:$(head -n1 <<< "$OUT")" "5:[create][my shop][--engine][postgresql]"
is "db: gets what distro.sh detects" "$(tail -n +2 <<< "$OUT")" "$DISTRO"
run app start web
is "app: handed over to lamppost-node" "$RC:$(head -n1 <<< "$OUT")" "5:[start][web]"

echo "PHP versions"
run php frobnicate
is "php: unknown command, exit code 2" "$RC:$(head -n1 <<< "$ERR")" "2:lamppost php - more PHP versions next to your distribution's (or Homebrew's)"

echo "cli: all $PASSED checks passed"
