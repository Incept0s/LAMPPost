#!/bin/bash
# Where this system keeps the programs LAMPPost starts.
#
# Sourced by install.sh and uninstall.sh; LAMPPost's Rust programs (tools/)
# find the same in tools/src/distro.rs, and tests/cli.sh checks that the two
# agree. Fedora, Debian and Homebrew (macOS) put the same software in
# different places, so everything that differs is detected here instead of
# being hard-coded. The second half has the few helpers whose commands differ
# between Linux and macOS (process command lines, listening ports, sed -i ...).

first_file() { for c in "$@"; do [ -x "$c" ] && { printf '%s\n' "$c"; return 0; }; done; return 1; }
first_dir()  { for c in "$@"; do [ -d "$c" ] && { printf '%s\n' "$c"; return 0; }; done; return 1; }

# operating system: linux, or macos (where Homebrew is "the distribution")
if [ "$(uname -s)" = Darwin ]; then LAMPPOST_OS=macos; else LAMPPOST_OS=linux; fi

if [ "$LAMPPOST_OS" = macos ]; then
    # ---- macOS: everything comes from Homebrew ------------------------------
    # /opt/homebrew on Apple silicon, /usr/local on Intel Macs
    BREW_PREFIX=""
    for candidate in /opt/homebrew /usr/local; do
        [ -x "$candidate/bin/brew" ] && BREW_PREFIX=$candidate && break
    done
    LAMPPOST_FAMILY=brew
    BREW_BIN=${BREW_PREFIX:+$BREW_PREFIX/bin/brew}
    B=${BREW_PREFIX:-/nonexistent}

    # bash 4 or newer for LAMPPost's own scripts (macOS ships 3.2)
    BASH_BIN=$(first_file "$B/bin/bash" || true)

    APACHE_BIN=$(first_file "$B/opt/httpd/bin/httpd" || true)
    APACHE_MODDIR=$(first_dir "$B/opt/httpd/lib/httpd/modules" || true)
    MIME_TYPES=$B/etc/httpd/mime.types

    # "php" is Homebrew's current PHP; more versions are php@8.3 ... (keg-only)
    PHPFPM_BIN=$(first_file "$B/opt/php/sbin/php-fpm" || true)
    PHP_BIN=$(first_file "$B/opt/php/bin/php" || true)

    VALKEY_SERVER=$(first_file "$B/opt/valkey/bin/valkey-server" "$B/opt/redis/bin/redis-server" || true)
    VALKEY_CLI=$(first_file "$B/opt/valkey/bin/valkey-cli" "$B/opt/redis/bin/redis-cli" || true)

    MARIADBD_BIN=$(first_file "$B/opt/mariadb/bin/mariadbd" "$B/opt/mariadb/sbin/mariadbd" || true)
    MARIADB_INSTALL_DB=$(first_file "$B/opt/mariadb/bin/mariadb-install-db" || true)
    MARIADB_CLIENT=$(first_file "$B/opt/mariadb/bin/mariadb" || true)
    MARIADB_DUMP=$(first_file "$B/opt/mariadb/bin/mariadb-dump" || true)
    # Homebrew's mariadb-install-db does not find its own files without it
    MARIADB_BASEDIR=$(first_dir "$B/opt/mariadb" || true)

    # Homebrew's phpMyAdmin reads this file (it belongs to you, not to root)
    PMA_DIR=$(first_dir "$B/share/phpmyadmin" || true)
    PMA_CONF=""
    [ -f "$B/etc/phpmyadmin.config.inc.php" ] && PMA_CONF=$B/etc/phpmyadmin.config.inc.php

    TOMCAT_HOME=$(first_dir "$B/opt/tomcat/libexec" || true)
    TOMCAT_CONF=${TOMCAT_HOME:+$TOMCAT_HOME/conf}
    TOMCAT_WEBAPPS=${TOMCAT_HOME:+$TOMCAT_HOME/webapps}

    # PostgreSQL: one formula per major version (postgresql@17) - the newest
    PG_BINDIR=""
    for candidate in $(printf '%s\n' "$B"/opt/postgresql@*/bin | sort -rV); do
        [ -x "$candidate/postgres" ] && [ -x "$candidate/pg_ctl" ] && PG_BINDIR=$candidate && break
    done

    SQLITE_BIN=$(first_file "$B/opt/sqlite/bin/sqlite3" /usr/bin/sqlite3 || true)
    NODE_BIN=$(first_file "$B/bin/node" || true)
    NPM_BIN=$(first_file "$B/bin/npm" || true)
    # Tomcat's formula depends on openjdk, which is keg-only
    JAVA_BIN=$(first_file "$B/opt/openjdk/bin/java" || true)

    # Homebrew's python3, for the few small helpers below (DETACH, lock_fd)
    # and lamppost-node; LAMPPost's servers themselves are Rust programs
    PYTHON_SYSTEM=$(first_file "$B/bin/python3" || true)
    PYTHON_BIN=$PYTHON_SYSTEM
    OPENSSL_BIN=$(first_file "$B/opt/openssl@3/bin/openssl" /usr/bin/openssl || true)

    # what programs started by PHP-FPM and Apache find
    TOOL_PATH=$B/bin:/usr/local/bin:/usr/bin:/bin
    WEB_GROUP=""
    unset B
else
    # ---- Linux --------------------------------------------------------------
    # package family: rpm (Fedora, RHEL) or deb (Debian, Ubuntu)
    if command -v rpm >/dev/null 2>&1; then
        LAMPPOST_FAMILY=rpm
    elif command -v dpkg-query >/dev/null 2>&1; then
        LAMPPOST_FAMILY=deb
    else
        LAMPPOST_FAMILY=unknown
    fi
    BREW_PREFIX="" BREW_BIN="" MARIADB_BASEDIR=""
    BASH_BIN=/bin/bash

    # Apache: "httpd" on Fedora, "apache2" on Debian
    APACHE_BIN=$(first_file /usr/bin/httpd /usr/sbin/httpd /usr/sbin/apache2 || true)
    APACHE_MODDIR=$(first_dir /usr/lib64/httpd/modules /usr/lib/httpd/modules /usr/lib/apache2/modules || true)
    MIME_TYPES=/etc/mime.types

    # PHP-FPM: Debian names the binary after the PHP version (php-fpm8.3)
    PHPFPM_BIN=$(first_file /usr/bin/php-fpm /usr/sbin/php-fpm || true)
    PHP_BIN=$(first_file /usr/bin/php || true)
    if [ -z "${PHPFPM_BIN:-}" ]; then
        _fpm=$(ls -1 /usr/sbin/php-fpm[0-9]* /usr/bin/php-fpm[0-9]* 2>/dev/null | sort -V || true)
        if [ "$(printf '%s\n' "$_fpm" | grep -c .)" -gt 1 ]; then
            # several versions ("lamppost php add" installs more): the
            # distribution's own is the one its php-fpm package depends on
            _own=$(dpkg-query -W -f='${Depends}' php-fpm 2>/dev/null | grep -o 'php[0-9.]*-fpm' | head -n1 || true)
            PHPFPM_BIN=$(first_file "/usr/sbin/php-fpm${_own:3:3}" || true)
        fi
        [ -n "${PHPFPM_BIN:-}" ] || PHPFPM_BIN=$(printf '%s\n' "$_fpm" | tail -n1)
        # the php command of the same version (/usr/bin/php follows the newest)
        _own=${PHPFPM_BIN##*php-fpm}
        [ -n "$_own" ] && [ -x "/usr/bin/php$_own" ] && PHP_BIN=/usr/bin/php$_own
        unset _fpm _own
    fi

    # Valkey, or Redis where only that is installed (lamppost-db's valkey engine)
    VALKEY_SERVER=$(first_file /usr/bin/valkey-server /usr/sbin/valkey-server /usr/bin/redis-server /usr/sbin/redis-server || true)
    VALKEY_CLI=$(first_file /usr/bin/valkey-cli /usr/bin/redis-cli || true)

    # MariaDB
    MARIADBD_BIN=$(first_file /usr/bin/mariadbd /usr/sbin/mariadbd /usr/sbin/mysqld || true)
    MARIADB_INSTALL_DB=$(first_file /usr/bin/mariadb-install-db /usr/bin/mysql_install_db || true)
    MARIADB_CLIENT=$(first_file /usr/bin/mariadb /usr/bin/mysql || true)
    MARIADB_DUMP=$(first_file /usr/bin/mariadb-dump /usr/bin/mysqldump || true)

    # phpMyAdmin (Fedora spells it with capitals, Debian does not)
    PMA_DIR=$(first_dir /usr/share/phpMyAdmin /usr/share/phpmyadmin || true)
    PMA_CONF=""
    for candidate in /etc/phpMyAdmin/config.inc.php /etc/phpmyadmin/config.inc.php; do
        [ -f "$candidate" ] && PMA_CONF=$candidate && break
    done

    # Tomcat
    TOMCAT_HOME=$(first_dir /usr/share/tomcat /usr/share/tomcat10 /usr/share/tomcat9 || true)
    TOMCAT_CONF=$(first_dir /etc/tomcat /etc/tomcat10 /etc/tomcat9 || true)
    TOMCAT_WEBAPPS=$(first_dir /var/lib/tomcat/webapps /var/lib/tomcat10/webapps /var/lib/tomcat9/webapps || true)

    # PostgreSQL (lamppost-db): Fedora has the server programs in /usr/bin,
    # Debian keeps them per major version - take the newest installed one
    PG_BINDIR=""
    for candidate in /usr/bin $(printf '%s\n' /usr/lib/postgresql/*/bin | sort -rV); do
        [ -x "$candidate/postgres" ] && [ -x "$candidate/pg_ctl" ] && PG_BINDIR=$candidate && break
    done

    SQLITE_BIN=$(first_file /usr/bin/sqlite3 || true)

    # Node.js and npm (lamppost-node): the distribution's, not a version manager's
    NODE_BIN=$(first_file /usr/bin/node /usr/bin/nodejs || true)
    NPM_BIN=$(first_file /usr/bin/npm || true)

    JAVA_BIN=$(first_file /usr/bin/java || true)
    PYTHON_BIN=$(first_file /usr/bin/python3 || true)
    PYTHON_SYSTEM=$PYTHON_BIN
    OPENSSL_BIN=$(first_file /usr/bin/openssl || true)
    TOOL_PATH=/usr/local/bin:/usr/bin

    # The group that may read phpMyAdmin's configuration
    if getent group apache >/dev/null 2>&1; then
        WEB_GROUP=apache
    elif getent group www-data >/dev/null 2>&1; then
        WEB_GROUP=www-data
    else
        WEB_GROUP=""
    fi
fi

export LAMPPOST_OS LAMPPOST_FAMILY BREW_PREFIX BREW_BIN BASH_BIN APACHE_BIN APACHE_MODDIR \
       MIME_TYPES PHPFPM_BIN PHP_BIN MARIADBD_BIN MARIADB_INSTALL_DB MARIADB_CLIENT \
       MARIADB_BASEDIR PMA_DIR PMA_CONF TOMCAT_HOME TOMCAT_CONF TOMCAT_WEBAPPS JAVA_BIN \
       PYTHON_BIN PYTHON_SYSTEM OPENSSL_BIN TOOL_PATH WEB_GROUP PG_BINDIR \
       SQLITE_BIN MARIADB_DUMP NODE_BIN NPM_BIN VALKEY_SERVER VALKEY_CLI

# --- what differs between Linux and macOS -------------------------------------
proc_cmdline() {  # <pid>: its command line, arguments separated by spaces
    if [ "$LAMPPOST_OS" = macos ]; then
        ps -ww -o command= -p "$1" 2>/dev/null
    else
        [ -r "/proc/$1/cmdline" ] && tr '\0' ' ' < "/proc/$1/cmdline"
    fi
}

pid_alive() {  # <pid>: the process still exists
    if [ "$LAMPPOST_OS" = macos ]; then
        kill -0 "$1" 2>/dev/null || ps -p "$1" >/dev/null 2>&1
    else
        [ -d "/proc/$1" ]
    fi
}

listening_ports() {  # every TCP port something listens on right now, sorted
    if [ "$LAMPPOST_OS" = macos ]; then
        # netstat sees every user's sockets (lsof only your own): "127.0.0.1.80"
        netstat -an -p tcp 2>/dev/null | awk '$NF == "LISTEN" { n = split($4, a, "."); print a[n] }' | sort -un
    else
        ss -Htln 2>/dev/null | awk '{ n = split($4, a, ":"); print a[n] }' | sort -un
    fi
}

port_listening() {  # <port>: something listens on it
    if [ "$LAMPPOST_OS" = macos ]; then
        case " $(listening_ports | tr '\n' ' ') " in *" $1 "*) return 0 ;; *) return 1 ;; esac
    else
        ss -Htln "sport = :$1" | grep -q .
    fi
}

# Put in front of a program started with "&" to run it in a session of its
# own (no terminal, no hang-up when the terminal closes):
#     "${DETACH[@]}" program arguments... &
# A command, not a function, so that $! is the program's PID. macOS has no
# setsid command; Python does the same and then becomes the program.
# shellcheck disable=SC2034,SC2016  # used by the scripts that source this; Python code
if [ "$LAMPPOST_OS" = macos ]; then
    DETACH=("${PYTHON_SYSTEM:-python3}" -c 'import os, sys; os.setsid(); os.execvp(sys.argv[1], sys.argv[1:])')
else
    DETACH=(setsid)
fi

sed_i() {  # sed -i, which BSD sed spells "sed -i ''"
    if [ "$LAMPPOST_OS" = macos ]; then sed -i '' "$@"; else sed -i "$@"; fi
}

sha256_of() {  # <file>: its SHA-256 sum
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
    else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

file_size() { wc -c < "$1" | tr -d ' '; }  # <file>: bytes

# Waits for an exclusive lock on an open file descriptor. macOS has no flock
# command; Python's flock() locks the same open file the shell holds.
lock_fd() {  # <fd> <seconds>
    if command -v flock >/dev/null 2>&1; then
        flock -w "$2" "$1"
    else
        "${PYTHON_SYSTEM:-python3}" -c '
import fcntl, sys, time
fd, limit = int(sys.argv[1]), time.time() + float(sys.argv[2])
while True:
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        sys.exit(0)
    except BlockingIOError:
        if time.time() > limit:
            sys.exit(1)
        time.sleep(0.2)' "$1" "$2"
    fi
}

# macOS: is a Homebrew formula installed? Homebrew links each one as
# opt/<formula>; for "python3" (an alias) the command itself is the sign.
brew_has() {  # <formula>
    case "$1" in
        python3) [ -x "$BREW_PREFIX/bin/python3" ] ;;
        *) [ -e "$BREW_PREFIX/opt/$1" ] ;;
    esac
}

# Tomcat's own connector on 8080 only for this computer (the first one in server.xml)
tomcat_localhost_only() {  # <server.xml>
    local tmp
    grep -q 'address="127.0.0.1"' "$1" && return 0
    tmp=$(mktemp "$1.XXXXXX") || return 1
    awk '!done && /<Connector port="8080"/ { sub(/<Connector port="8080"/, "<Connector port=\"8080\" address=\"127.0.0.1\""); done = 1 } { print }' \
        "$1" > "$tmp" && cat "$tmp" > "$1"
    rm -f "$tmp"
}
