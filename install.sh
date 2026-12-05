#!/usr/bin/env bash
#
# LAMPPost installer - run as your normal user:   ./install.sh
#
# Linux (Fedora, Debian, Ubuntu) and macOS, where everything comes from
# Homebrew (https://brew.sh - install it first).
#
# Safe to run again (e.g. after changing the control panel): existing
# configuration files, databases and your files in htdocs are never
# overwritten. Use --force-config to re-create the configuration files
# (the old ones are kept as *.bak).
#
# Asks for your password once (system setup; on macOS only to create
# /opt/lamppost). After that, starting and stopping LAMPPost never needs a
# password: every module runs as your user.
#
# Updating (for example from 1.0 to 2.0): the RPM and DEB packages do this by
# themselves; from the source tree run it again, or with --update:
#   --update      only the program files in /opt/lamppost (command line tool,
#                 control panel, servers, dashboard, addons): no password, and
#                 running modules keep running
#
# Optional addons from this source tree:
#   --with-db     lamppost-db: more database instances (PostgreSQL, SQLite,
#                 MariaDB, and MySQL/MongoDB in Podman) and the Databases tab
#   --with-node   lamppost-node: Vite and other npm dev servers, the Apps tab
#
set -euo pipefail

SRC="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
PREFIX=/opt/lamppost
SYSCTL_CONF=/etc/sysctl.d/50-lamppost.conf

say()  { printf '\033[1;33m==>\033[0m %s\n' "$*"; }
die()  { printf '\033[1;31mError:\033[0m %s\n' "$*" >&2; exit 1; }

# where this system keeps Apache, PHP, MariaDB, Tomcat and phpMyAdmin
# shellcheck source=src/distro.sh
. "$SRC/src/distro.sh"

# macOS ships bash 3.2; LAMPPost's scripts need Homebrew's bash (4 or newer)
if [ "$LAMPPOST_OS" = macos ]; then
    [ -n "$BREW_PREFIX" ] || die "LAMPPost on macOS needs Homebrew - install it first: https://brew.sh"
    if [ "${BASH_VERSINFO[0]}" -lt 4 ]; then
        if [ ! -x "$BREW_PREFIX/bin/bash" ]; then
            [ "$(id -u)" -ne 0 ] || die "run install.sh as your normal user, not as root"
            say "Installing Homebrew's bash (macOS's own is too old)"
            "$BREW_BIN" install bash || die "brew install bash failed"
        fi
        exec "$BREW_PREFIX/bin/bash" "$0" "$@"
    fi
fi

PMA_CONF=${PMA_CONF:-/etc/phpMyAdmin/config.inc.php}
[ "$LAMPPOST_OS" = macos ] || WEB_GROUP=${WEB_GROUP:-apache}
# Fedora/RHEL follow the system-wide crypto policy, Debian does not know it
if [ "$LAMPPOST_FAMILY" = rpm ]; then
    SSL_CIPHERS="PROFILE=SYSTEM"
else
    SSL_CIPHERS="HIGH:!aNULL:!MD5:!3DES"
fi
# The FTP server and the mail catcher are LAMPPost's own programs (tools/),
# so no package brings them.
if [ "$LAMPPOST_FAMILY" = brew ]; then
    # Homebrew formulae; python3 runs the small helpers in distro.sh (DETACH)
    PACKAGES=(bash httpd php phpmyadmin mariadb tomcat python3 openssl@3)
elif [ "$LAMPPOST_FAMILY" = deb ]; then
    PACKAGES=(apache2 php-fpm php-cli php-mysql php-gd php-mbstring php-intl php-xml
              php-zip mariadb-server mariadb-client phpmyadmin tomcat10 tomcat10-admin
              openssl iproute2)
else
    PACKAGES=(httpd mod_ssl php-fpm php-cli php-mysqlnd php-gd php-mbstring php-intl
              php-xml php-pecl-zip php-sodium mariadb-server mariadb phpMyAdmin
              tomcat tomcat-webapps tomcat-admin-webapps openssl iproute)
fi

# Let the distribution's (or Homebrew's) phpMyAdmin load LAMPPost's settings -
# only when it runs under LAMPPost's PHP-FPM (env LAMPPOST=1), never for the
# system Apache. Root on Linux; on macOS the file is yours.
pma_hook() {
    if [ -n "$PMA_CONF" ] && [ -f "$PMA_CONF" ] && ! grep -q "LAMPPOST" "$PMA_CONF"; then
        cat >> "$PMA_CONF" <<'EOF'

/* LAMPPost: use LAMPPost's settings when running under LAMPPost (added by install.sh) */
if (getenv('LAMPPOST') === '1' && is_readable('/opt/lamppost/phpMyAdmin/config.inc.php')) {
    include '/opt/lamppost/phpMyAdmin/config.inc.php';
}
EOF
    fi
}

# ---------------------------------------------------------------------------
# root part (runs through pkexec - sudo on macOS - called by the user part below)
# ---------------------------------------------------------------------------
if [ "${1:-}" = "--root-part" ]; then
    owner=$2
    [ "$(id -u)" -eq 0 ] || die "--root-part must run as root"
    id "$owner" >/dev/null 2>&1 || die "unknown user $owner"
    [ "$owner" != root ] || die "LAMPPost must belong to a normal user"
    group=$(id -gn "$owner")

    # macOS: ports below 1024 are open to every program (on all interfaces;
    # see "for this computer only" below) and Homebrew's files belong to
    # you - creating /opt/lamppost is all there is to do
    if [ "$LAMPPOST_OS" = macos ]; then
        install -d -m 755 -o "$owner" -g "$group" "$PREFIX"
        chown -R "$owner:$group" "$PREFIX"
        exit 0
    fi

    # Normal programs may use ports from 21 up (FTP 21, mail 25, web 80/443),
    # so every LAMPPost module can run as the user - no root, no password.
    mkdir -p "$(dirname "$SYSCTL_CONF")"
    cat > "$SYSCTL_CONF" <<'EOF'
# LAMPPost: allow normal programs to use ports from 21 upwards (FTP 21,
# SMTP 25, HTTP 80, HTTPS 443), so LAMPPost runs without root.
# Removed by LAMPPost's uninstall.sh (default is 1024).
net.ipv4.ip_unprivileged_port_start = 21
EOF
    # in a container or a locked-down kernel this can fail; that is only fatal
    # when ports from 21 upwards are not allowed already
    if ! sysctl -q -p "$SYSCTL_CONF" 2>/dev/null; then
        current=$(cat /proc/sys/net/ipv4/ip_unprivileged_port_start 2>/dev/null || echo 1024)
        [ "$current" -le 21 ] || die "could not allow ports from 21 upwards (sysctl failed)"
        echo "note: the port setting was already in place"
    fi

    # the distribution's phpMyAdmin config is readable for its web group only
    [ -n "$WEB_GROUP" ] && usermod -aG "$WEB_GROUP" "$owner" || true

    # LIXAMPP (the old name of this project) - take the installation over
    if [ -d /opt/lixampp ] && [ ! -e "$PREFIX" ]; then
        mv /opt/lixampp "$PREFIX"
    fi
    rm -f /etc/sysctl.d/50-lixampp.conf
    [ -f "$PMA_CONF" ] && sed_i -E '/^\/\* LIXAMPP:/,/^\}$/d' "$PMA_CONF" || true

    install -d -m 755 -o "$owner" -g "$group" "$PREFIX"

    # Tomcat's configuration is root-only on some distributions, so copy it here
    if [ -n "${TOMCAT_CONF:-}" ] && [ -d "$TOMCAT_CONF" ]; then
        install -d -m 755 "$PREFIX/tomcat/conf" "$PREFIX/tomcat/webapps"
        for f in server.xml web.xml context.xml catalina.properties catalina.policy \
                 logging.properties jaspic-providers.xml; do
            [ -e "$PREFIX/tomcat/conf/$f" ] || cp "$TOMCAT_CONF/$f" "$PREFIX/tomcat/conf/$f" 2>/dev/null || true
        done
        for app in ROOT manager host-manager; do
            [ -e "$PREFIX/tomcat/webapps/$app" ] || \
                cp -r "${TOMCAT_WEBAPPS:-/var/lib/tomcat/webapps}/$app" "$PREFIX/tomcat/webapps/$app" 2>/dev/null || true
        done
    fi
    # Files created by root in earlier LAMPPost versions (logs, pid files)
    chown -R "$owner:$group" "$PREFIX"

    # Earlier LAMPPost versions used a root helper + Polkit rule - not needed anymore
    rm -rf /usr/local/libexec/lamppost
    rm -f /usr/share/polkit-1/actions/org.lamppost.helper.policy

    pma_hook
    exit 0
fi

# ---------------------------------------------------------------------------
# user part
# ---------------------------------------------------------------------------
[ "$(id -u)" -ne 0 ] || die "run install.sh as your normal user, not as root"
FORCE_CONFIG=0
SKIP_PACKAGES=0
UPDATE=0
WITH_ADDONS=()
for arg in "$@"; do
    case "$arg" in
        --force-config)  FORCE_CONFIG=1 ;;
        # used by lamppost-setup from the RPM: dnf already installed them
        --skip-packages) SKIP_PACKAGES=1 ;;
        --with-db)       WITH_ADDONS+=(db) ;;
        --with-node)     WITH_ADDONS+=(node) ;;
        # an update of an existing installation: see the top of this file
        --update)        UPDATE=1; SKIP_PACKAGES=1 ;;
        *) die "unknown option: $arg (use --force-config, --skip-packages, --update, --with-db, --with-node)" ;;
    esac
done
for addon in "${WITH_ADDONS[@]}"; do
    [ -d "$SRC/addons/$addon" ] ||
        die "the lamppost-$addon addon is not part of this copy of LAMPPost - use the lamppost-$addon package or the source tree"
done
ME=$(id -un)
if [ "$LAMPPOST_OS" = macos ]; then
    # /etc/localtime -> /var/db/timezone/zoneinfo/Europe/Berlin
    TZ_NAME=$(readlink /etc/localtime 2>/dev/null | sed -n 's|.*/zoneinfo/||p')
    TZ_NAME=${TZ_NAME:-UTC}
else
    TZ_NAME=$(timedatectl show -p Timezone --value 2>/dev/null || echo UTC)
fi

if [ "$UPDATE" -eq 1 ]; then
    [ -x "$PREFIX/lamppost" ] || die "there is no LAMPPost installation in $PREFIX to update - run the setup instead"
    [ -O "$PREFIX" ] || die "$PREFIX belongs to another user - run the update as that user"
elif [ -x "$PREFIX/lamppost" ] && "$PREFIX/lamppost" status 2>/dev/null | grep -q running; then
    die "LAMPPost modules are running - stop them first:  $PREFIX/lamppost stop"
fi
# the command line tool is a Rust program (tools/): prebuilt in a package, or
# built here - checked before anything is changed
if [ ! -x "$SRC/tools/lamppost" ] && [ ! -x "$SRC/tools/target/release/lamppost" ] &&
   ! command -v cargo >/dev/null 2>&1; then
    die "the command line tool is not built and there is no Rust toolchain to build it - install Rust (cargo) and run this again, or use a package"
fi

if [ "$SKIP_PACKAGES" -eq 0 ]; then
    say "Checking packages"
    missing=()
    for p in "${PACKAGES[@]}"; do
        if [ "$LAMPPOST_FAMILY" = brew ]; then
            brew_has "$p" || missing+=("$p")
        elif [ "$LAMPPOST_FAMILY" = deb ]; then
            dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q "ok installed" || missing+=("$p")
        else
            rpm -q "$p" >/dev/null 2>&1 || missing+=("$p")
        fi
    done
    if [ ${#missing[@]} -gt 0 ] && [ "$LAMPPOST_FAMILY" = brew ]; then
        say "Installing with Homebrew: ${missing[*]}"
        "$BREW_BIN" install "${missing[@]}" || die "brew install failed"
    elif [ ${#missing[@]} -gt 0 ]; then
        say "Installing missing packages: ${missing[*]} - password required"
        if [ "$LAMPPOST_FAMILY" = deb ]; then
            pkexec sh -c "apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y $(printf '%s ' "${missing[@]}")"
        else
            pkexec dnf install -y "${missing[@]}"
        fi
    fi
    # the paths may only exist now that the packages are installed
    . "$SRC/src/distro.sh"
fi

# an update keeps the system setup of the first installation
if [ "$UPDATE" -eq 1 ]; then
    :
elif [ "$LAMPPOST_OS" = macos ]; then
    if [ ! -d "$PREFIX" ] || [ ! -O "$PREFIX" ]; then
        say "Creating $PREFIX - password required (sudo)"
        sudo "$BASH_BIN" "$SRC/install.sh" --root-part "$ME" || die "could not create $PREFIX"
    fi
    pma_hook
else
    say "System setup (ports, group, phpMyAdmin hook) - password required"
    pkexec "$SRC/install.sh" --root-part "$ME"
fi

# Program files are replaced by writing a copy and renaming it over the old
# one: a program that is running (the open control panel, a script a module
# was started with) keeps its old file and uses the new one from its next start.
put() {  # <source> <destination> <mode>
    cp "$1" "$2.new" && fix_shebang "$2.new" && chmod "$3" "$2.new" && mv -f "$2.new" "$2"
}

# macOS: LAMPPost's scripts run with Homebrew's bash and Python, not with
# macOS's bash 3.2 and the /usr/bin/python3 that needs Xcode
fix_shebang() {  # <file>
    [ "$LAMPPOST_OS" = macos ] || return 0
    case "$(head -n1 "$1" 2>/dev/null | tr -d '\0')" in
        '#!/bin/bash') sed_i "1s|.*|#!$BASH_BIN|" "$1" ;;
        '#!/usr/bin/python3') sed_i "1s|.*|#!$PYTHON_BIN|" "$1" ;;
    esac
}

# Folders of the old LIXAMPP layout ("FileZilla"/"Mercury" were names of
# programs LAMPPost does not ship; the database is MariaDB, not MySQL).
MIGRATED=0
for old_new in "FileZillaFTP:ftp" "MercuryMail:mail" "mysql:mariadb"; do
    old=$PREFIX/${old_new%%:*}; new=$PREFIX/${old_new#*:}
    if [ -d "$old" ] && [ ! -d "$new" ]; then mv "$old" "$new"; MIGRATED=1; fi
done
if [ -f "$PREFIX/ftp/lixampp-ftp.ini" ]; then
    # keep the FTP password from the old installation
    FTP_PASSWORD=$(sed -n 's/^password *= *//p' "$PREFIX/ftp/lixampp-ftp.ini" | head -n1)
    mv "$PREFIX/ftp/lixampp-ftp.ini" "$PREFIX/ftp/lamppost-ftp.ini"
fi
[ -f "$PREFIX/lixampp-control.ini" ] && mv "$PREFIX/lixampp-control.ini" "$PREFIX/lamppost-control.ini" || true
[ -f "$PREFIX/mail/mercury.pid" ] && rm -f "$PREFIX/mail/mercury.pid" || true
rm -f "$PREFIX/lixampp" "$PREFIX/lixampp-control" "$PREFIX/icons/lixampp.svg" \
      "$PREFIX/mail/mercury-catcher" "$PREFIX/ftp/lixampp-ftpd" \
      "$PREFIX/panel/lixampp_theme.py" "$PREFIX/panel/lixampp_updates.py"
rm -rf "$PREFIX/panel/__pycache__"
if [ "$MIGRATED" -eq 1 ]; then
    # the old configuration files still point at /opt/lixampp
    say "Taking over the old LIXAMPP installation (your databases and htdocs are kept)"
    say "Configuration files are rewritten for the new paths; the old ones stay as *.bak"
    FORCE_CONFIG=1
fi

render() {  # <template> <destination> - never overwrites unless --force-config
    local tpl=$1 dst=$2
    if [ -e "$dst" ]; then
        [ "$FORCE_CONFIG" -eq 1 ] || return 0
        cp -p "$dst" "$dst.bak"
    fi
    mkdir -p "$(dirname "$dst")"
    sed -e "s|@PREFIX@|$PREFIX|g" -e "s|@USER@|$ME|g" -e "s|@TZ@|$TZ_NAME|g" \
        -e "s|@MODDIR@|${APACHE_MODDIR:-/usr/lib64/httpd/modules}|g" \
        -e "s|@MIME_TYPES@|${MIME_TYPES:-/etc/mime.types}|g" \
        -e "s|@TOOL_PATH@|${TOOL_PATH:-/usr/local/bin:/usr/bin}|g" \
        -e "s|@PMA_DIR@|${PMA_DIR:-/usr/share/phpMyAdmin}|g" \
        -e "s|@SSL_CIPHERS@|$SSL_CIPHERS|g" \
        -e "s|@FTP_PASSWORD@|${FTP_PASSWORD:-}|g" "$tpl" > "$dst"
}

say "Creating the LAMPPost folder structure in $PREFIX"
mkdir -p "$PREFIX"/{apache/conf/extra,apache/conf/ssl.crt,apache/conf/ssl.key,apache/logs} \
         "$PREFIX"/{htdocs,mariadb/data,mariadb/bin,php/logs,phpMyAdmin} \
         "$PREFIX"/{tmp/sessions,tmp/phpmyadmin,ftp/logs,mail,mailoutput,mailtodisk} \
         "$PREFIX"/{tomcat/conf,tomcat/webapps,tomcat/logs,tomcat/temp,tomcat/work,tomcat/lib,icons}
chmod 700 "$PREFIX/apache/conf/ssl.key" "$PREFIX/tmp/sessions" "$PREFIX/tmp/phpmyadmin"

say "Detecting the Apache modules of this system"
APACHE_MODULES="mpm_event unixd authz_core authz_host authz_user authn_core authn_file
                auth_basic access_compat log_config mime dir autoindex alias rewrite
                headers env setenvif expires filter deflate status vhost_alias proxy
                proxy_fcgi socache_shmcb ssl http2"
builtin=$("${APACHE_BIN:-/usr/bin/httpd}" -l 2>/dev/null | tr -d ' ' | sed -n 's/^mod_\(.*\)\.c$/\1/p')
{
    echo "# Apache modules for $APACHE_BIN - generated by install.sh."
    echo "# Built-in modules are skipped; they cannot be loaded again."
    echo
    for m in $APACHE_MODULES; do
        if printf '%s\n' "$builtin" | grep -qx "$m"; then
            echo "# $m is built into this Apache"
        elif [ -f "${APACHE_MODDIR:-/usr/lib64/httpd/modules}/mod_$m.so" ]; then
            printf 'LoadModule %s_module %s/mod_%s.so\n' "$m" "${APACHE_MODDIR}" "$m"
        else
            echo "# mod_$m.so was not found in ${APACHE_MODDIR}"
        fi
    done
} > "$PREFIX/apache/conf/extra/httpd-modules.conf"

say "Writing configuration files (existing ones are kept)"
render "$SRC/templates/apache/conf/httpd.conf"              "$PREFIX/apache/conf/httpd.conf"
render "$SRC/templates/apache/conf/extra/httpd-ssl.conf"    "$PREFIX/apache/conf/extra/httpd-ssl.conf"
render "$SRC/templates/apache/conf/extra/httpd-vhosts.conf" "$PREFIX/apache/conf/extra/httpd-vhosts.conf"
render "$SRC/templates/php/php.ini"                         "$PREFIX/php/php.ini"
render "$SRC/templates/php/php-fpm.conf"                    "$PREFIX/php/php-fpm.conf"
render "$SRC/templates/mariadb/my.cnf"                        "$PREFIX/mariadb/my.cnf"
render "$SRC/templates/phpMyAdmin/config.inc.php"           "$PREFIX/phpMyAdmin/config.inc.php"
render "$SRC/templates/tomcat/conf/tomcat-users.xml"        "$PREFIX/tomcat/conf/tomcat-users.xml"
if [ ! -e "$PREFIX/ftp/lamppost-ftp.ini" ] || [ "$FORCE_CONFIG" -eq 1 ]; then
    FTP_PASSWORD=$("${OPENSSL_BIN:-openssl}" rand -base64 12 | tr -d '/+=' | cut -c1-12)
    render "$SRC/templates/ftp/lamppost-ftp.ini"    "$PREFIX/ftp/lamppost-ftp.ini"
    chmod 600 "$PREFIX/ftp/lamppost-ftp.ini"
    say "FTP login: user \"lamppost\", password \"$FTP_PASSWORD\" (in ftp/lamppost-ftp.ini)"
fi

# macOS lets normal programs open ports below 1024 only on all interfaces,
# not on 127.0.0.1 alone: Apache listens on all of them and answers only
# this computer. <If> is applied last, after .htaccess files and <Location>.
if [ "$LAMPPOST_OS" = macos ]; then
    for conf in httpd.conf extra/httpd-ssl.conf; do
        sed_i -E 's/^Listen 127\.0\.0\.1:([0-9]+)$/Listen \1/; /^Listen \[::1\]:[0-9]+$/d' "$PREFIX/apache/conf/$conf"
    done
    grep -q '^# for this computer only' "$PREFIX/apache/conf/httpd.conf" || cat >> "$PREFIX/apache/conf/httpd.conf" <<'CONF'

# for this computer only (macOS: Apache listens on all interfaces)
<If "! -R '127.0.0.0/8' && ! -R '::1'">
    Require all denied
</If>
CONF
fi

# Migrate configs from the earlier root-based LAMPPost (only our own lines)
sed_i -E '/^# Apache starts as root \(for port 80\/443\)/,/^Group apache$/d' "$PREFIX/apache/conf/httpd.conf"
sed_i -E '/^(user = |group = apache|listen\.owner = |listen\.group = apache)/d; s/^listen\.mode = 0660$/listen.mode = 0600/' \
    "$PREFIX/php/php-fpm.conf"
rm -f "$PREFIX/ftp/proftpd."{conf,pid,scoreboard,delay} \
      "$PREFIX/ftp/logs/proftpd.log" "$PREFIX/ftp/logs/xferlog"

if [ ! -f "$PREFIX/apache/conf/ssl.crt/server.crt" ]; then
    say "Creating a self-signed HTTPS certificate for localhost"
    "${OPENSSL_BIN:-openssl}" req -x509 -newkey rsa:2048 -nodes -days 3650 -sha256 \
        -subj "/CN=localhost/O=LAMPPost" \
        -addext "subjectAltName=DNS:localhost,IP:127.0.0.1,IP:::1" \
        -addext "basicConstraints=critical,CA:FALSE" \
        -keyout "$PREFIX/apache/conf/ssl.key/server.key" \
        -out "$PREFIX/apache/conf/ssl.crt/server.crt" 2>/dev/null
    chmod 600 "$PREFIX/apache/conf/ssl.key/server.key"
fi

say "Tomcat base directory"
for f in server.xml web.xml context.xml catalina.properties catalina.policy logging.properties jaspic-providers.xml; do
    [ -e "$PREFIX/tomcat/conf/$f" ] || cp "${TOMCAT_CONF:-/etc/tomcat}/$f" "$PREFIX/tomcat/conf/$f" 2>/dev/null || true
done
if [ -f "$PREFIX/tomcat/conf/server.xml" ]; then
    # only reachable from this computer
    tomcat_localhost_only "$PREFIX/tomcat/conf/server.xml"
    for app in ROOT manager host-manager; do
        [ -e "$PREFIX/tomcat/webapps/$app" ] || \
            cp -r "${TOMCAT_WEBAPPS:-/var/lib/tomcat/webapps}/$app" "$PREFIX/tomcat/webapps/$app" 2>/dev/null || true
    done
else
    say "Note: no Tomcat configuration found - the Tomcat module will not start."
    say "      Everything else works; install the tomcat package (macOS: formula) to get it."
fi

say "Installing web root and dashboard"
if ! ls "$PREFIX/htdocs"/index.* >/dev/null 2>&1; then
    cp "$SRC/htdocs/index.php" "$PREFIX/htdocs/index.php"
fi
mkdir -p "$PREFIX/htdocs/dashboard"
cp "$SRC/htdocs/dashboard/"*.php "$PREFIX/htdocs/dashboard/"
cp "$SRC/assets/lamppost.svg" "$PREFIX/htdocs/dashboard/lamppost.svg"

say "Installing control panel, servers, command line tool and shortcuts"
# The control panel is a single Rust binary: prebuilt in a package, or built
# here from panel/ (fonts and icons are baked into it).
PANEL_BIN=""
for candidate in "$SRC/panel/lamppost-control" "$SRC/panel/target/release/lamppost-control"; do
    [ -x "$candidate" ] && PANEL_BIN=$candidate && break
done
if [ -z "$PANEL_BIN" ] && command -v cargo >/dev/null 2>&1; then
    say "Building the control panel (cargo build --release)"
    if (cd "$SRC/panel" && cargo build --release); then
        PANEL_BIN=$SRC/panel/target/release/lamppost-control
    fi
fi
if [ -n "$PANEL_BIN" ] && [ "$LAMPPOST_OS" = macos ]; then
    # an app in ~/Applications (Launchpad, Spotlight, the Dock); the panel
    # runs from there, and $PREFIX/lamppost-control starts it
    APP=$HOME/Applications/LAMPPost.app
    mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
    put "$PANEL_BIN" "$APP/Contents/MacOS/lamppost-control" 755
    install -m 644 "$SRC/assets/lamppost.icns" "$APP/Contents/Resources/lamppost.icns"
    sed -e "s|@VERSION@|$(sed -n 's/^VERSION *:= *//p' "$SRC/Makefile" 2>/dev/null || echo 2.0)|g" \
        "$SRC/packaging/macos/Info.plist" > "$APP/Contents/Info.plist"
    # from a downloaded archive the files carry the quarantine flag, and
    # Gatekeeper would refuse the app; you have just chosen to install it
    xattr -dr com.apple.quarantine "$APP" 2>/dev/null || true
    # Apple silicon runs signed programs only; an ad-hoc signature is enough here
    codesign --force --sign - "$APP" >/dev/null 2>&1 || say "Note: could not sign $APP (codesign)"
    printf '#!/bin/sh\n# LAMPPost: the control panel lives in its app (written by install.sh)\nexec "%s" "$@"\n' \
        "$APP/Contents/MacOS/lamppost-control" > "$PREFIX/lamppost-control.new"
    chmod 755 "$PREFIX/lamppost-control.new" && mv -f "$PREFIX/lamppost-control.new" "$PREFIX/lamppost-control"
elif [ -n "$PANEL_BIN" ]; then
    put "$PANEL_BIN" "$PREFIX/lamppost-control" 755
else
    say "Note: no control panel binary and no Rust toolchain to build one."
    say "      Everything works from the terminal ($PREFIX/lamppost start|stop|status)."
    say "      For the window, install Rust (cargo) and run this again, or use a package."
fi
# leftovers of the old Python control panel
rm -rf "$PREFIX/panel" "$PREFIX/fonts"
put "$SRC/src/distro.sh" "$PREFIX/distro.sh" 644
# signing keys of the package sources "lamppost php add" can enable
mkdir -p "$PREFIX/php/keys"
for key in "$SRC"/src/php-keys/*; do put "$key" "$PREFIX/php/keys/$(basename "$key")" 644; done
# The command line tool, the FTP server, the mail catcher and the mail and
# log readers are Rust programs (tools/): prebuilt in a package, or built here.
TOOLS=(lamppost ftp/lamppost-ftpd mail/mail-catcher mail/lamppost-mail lamppost-logs)
TOOLS_DIR=""
for candidate in "$SRC/tools" "$SRC/tools/target/release"; do
    [ -x "$candidate/lamppost" ] && TOOLS_DIR=$candidate && break
done
if [ -z "$TOOLS_DIR" ] && command -v cargo >/dev/null 2>&1 && [ -f "$SRC/tools/Cargo.toml" ]; then
    say "Building the command line tool, the FTP server, the mail catcher and the readers (cargo build --release)"
    if (cd "$SRC/tools" && cargo build --release); then
        TOOLS_DIR=$SRC/tools/target/release
    fi
fi
[ -n "$TOOLS_DIR" ] || die "could not build the command line tool (cargo build --release in $SRC/tools)"
for tool in "${TOOLS[@]}"; do
    put "$TOOLS_DIR/$(basename "$tool")" "$PREFIX/$tool" 755
    if [ "$LAMPPOST_OS" = macos ]; then
        # as for the panel's app: no quarantine flag, an ad-hoc signature
        xattr -d com.apple.quarantine "$PREFIX/$tool" 2>/dev/null || true
        codesign --force --sign - "$PREFIX/$tool" >/dev/null 2>&1 || true
    fi
done
# leftovers of the shell versions of "lamppost" and "lamppost php"
rm -f "$PREFIX/php-versions.sh" "$PREFIX/addon-lib.sh"
# leftovers of the Python versions of these programs (2.0 and older)
rm -f "$PREFIX/lib/lamppost_power.py"
rm -rf "$PREFIX/lib/__pycache__" "$PREFIX/python"
rmdir "$PREFIX/lib" 2>/dev/null || true
# caught mail is private: 2.0 saved it readable for every user of this computer
chmod 700 "$PREFIX/mailoutput"
find "$PREFIX/mailoutput" -maxdepth 1 -type f -name 'mail-*.eml' -exec chmod 600 {} +
sed "s|@PREFIX@|$PREFIX|g" "$SRC/src/mailtodisk" > "$PREFIX/mailtodisk/mailtodisk"
chmod 755 "$PREFIX/mailtodisk/mailtodisk"
install -m 644 "$SRC/assets/lamppost.svg" "$PREFIX/icons/lamppost.svg"
MARIADB_BINDIR=$(dirname "${MARIADB_CLIENT:-/usr/bin/mariadb}")
for tool in mysql:mariadb mariadb:mariadb mysqldump:mariadb-dump mysqladmin:mariadb-admin; do
    name=${tool%%:*}; real=${tool#*:}
    [ -x "$MARIADB_BINDIR/$real" ] || real=${real/mariadb/mysql}
    printf '#!/bin/sh\n# LAMPPost: %s for the LAMPPost database\nexec %s/%s --defaults-file=%s/mariadb/my.cnf "$@"\n' \
        "$name" "$MARIADB_BINDIR" "$real" "$PREFIX" > "$PREFIX/mariadb/bin/$name"
    chmod 755 "$PREFIX/mariadb/bin/$name"
done
printf '#!/bin/sh\n# LAMPPost: PHP command line with LAMPPost'"'"'s php.ini\nexec %s -c %s/php/php.ini "$@"\n' "${PHP_BIN:-/usr/bin/php}" "$PREFIX" > "$PREFIX/php/php"
chmod 755 "$PREFIX/php/php"
cp "$SRC/README.md" "$PREFIX/readme_en.txt"

# Addons. A package keeps its files in /usr/share/lamppost/addons/<addon>
# and is linked in here (the package's own install does that too, when
# /opt/lamppost already exists); --with-<addon> copies it from this tree.
# Either way only program files live in addons/ - the instances are in
# databases/ and apps/ and are never touched here.
mkdir -p "$PREFIX/addons"
for addon in db node; do
    packaged=/usr/share/lamppost/addons/$addon
    target=$PREFIX/addons/$addon
    if [ -d "$packaged" ] && { [ "$SRC/addons/$addon" = "$packaged" ] || [ ! -e "$target" ]; }; then
        [ -L "$target" ] || { rm -rf "$target"; ln -s "$packaged" "$target"; }
        say "Addon lamppost-$addon: from its package"
    elif [[ " ${WITH_ADDONS[*]} " == *" $addon "* ]] ||
         { [ -d "$target" ] && [ ! -L "$target" ] && [ -d "$SRC/addons/$addon" ]; }; then
        # asked for, or installed from a source tree before: (re)install it
        if [ -L "$target" ]; then
            say "Addon lamppost-$addon comes from its package - the package's version stays"
        else
            say "Installing the lamppost-$addon addon"
            rm -rf "$target.new"
            cp -a "$SRC/addons/$addon" "$target.new" && rm -rf "$target" && mv "$target.new" "$target"
            # its program is one of LAMPPost's Rust programs (tools/)
            mkdir -p "$target/bin" && put "$TOOLS_DIR/lamppost-$addon" "$target/bin/lamppost-$addon" 755
            if [ "$LAMPPOST_OS" = macos ]; then
                xattr -d com.apple.quarantine "$target/bin/lamppost-$addon" 2>/dev/null || true
                codesign --force --sign - "$target/bin/lamppost-$addon" >/dev/null 2>&1 || true
            fi
        fi
    fi
done

if [ ! -d "$PREFIX/mariadb/data/mysql" ]; then
    say "Initializing the MariaDB database (user root, no password - like XAMPP)"
    "$MARIADB_INSTALL_DB" --defaults-file="$PREFIX/mariadb/my.cnf" \
        ${MARIADB_BASEDIR:+--basedir="$MARIADB_BASEDIR"} \
        --auth-root-authentication-method=normal --skip-test-db \
        > "$PREFIX/mariadb/install-db.log" 2>&1 \
        || die "mariadb-install-db failed - see $PREFIX/mariadb/install-db.log"
fi

if [ "$LAMPPOST_OS" = linux ]; then
say "Adding LAMPPost to the app grid"
mkdir -p ~/.local/share/applications ~/.local/share/icons/hicolor/scalable/apps
install -m 644 "$SRC/assets/lamppost.svg" ~/.local/share/icons/hicolor/scalable/apps/lamppost.svg
sed "s|@PREFIX@|$PREFIX|g" "$SRC/src/lamppost-control.desktop" > ~/.local/share/applications/lamppost-control.desktop
rm -f ~/.local/share/applications/lixampp-control.desktop \
      ~/.local/share/icons/hicolor/scalable/apps/lixampp.svg
if [ -f ~/.config/autostart/lixampp-control.desktop ]; then
    rm -f ~/.config/autostart/lixampp-control.desktop
    sed "s|@PREFIX@|$PREFIX|g" "$SRC/src/lamppost-control.desktop" \
        > ~/.config/autostart/lamppost-control.desktop
    sed_i 's|^Exec=.*|Exec='"$PREFIX"'/lamppost-control --tray|' \
        ~/.config/autostart/lamppost-control.desktop
fi
update-desktop-database -q ~/.local/share/applications 2>/dev/null || true
gtk-update-icon-cache -q -f -t ~/.local/share/icons/hicolor 2>/dev/null || true
fi

# A tray icon that still runs the replaced program (for example 1.0's, which
# cannot open the new window any more) is restarted on the new one, with the
# environment it had (display, D-Bus) - that works from a package update too.
# An open window is left alone: it offers to restart itself.
restart_old_tray() {
    local pid env=()
    if [ "$LAMPPOST_OS" = macos ]; then
        # no way to tell an old program from a new one here: restart the
        # menu bar icon on whatever is installed now
        for pid in $(pgrep -u "$(id -u)" -f 'lamppost-control --tray'); do
            kill -TERM "$pid" 2>/dev/null || continue
            for _ in $(seq 1 25); do pid_alive "$pid" || break; sleep 0.2; done
            "${DETACH[@]}" "$PREFIX/lamppost-control" --tray </dev/null >/dev/null 2>&1 &
            say "Restarted the menu bar icon on the new version"
        done
        return 0
    fi
    for pid in $(pgrep -u "$(id -u)" -x lamppost-contro); do
        [ "$(readlink "/proc/$pid/exe")" = "$PREFIX/lamppost-control (deleted)" ] || continue
        tr '\0' ' ' < "/proc/$pid/cmdline" | grep -q -- '--tray' || continue
        mapfile -d '' env < "/proc/$pid/environ" || continue
        kill -TERM "$pid" 2>/dev/null || continue
        for _ in $(seq 1 25); do [ -d "/proc/$pid" ] || break; sleep 0.2; done
        env -i "${env[@]}" setsid "$PREFIX/lamppost-control" --tray </dev/null >/dev/null 2>&1 &
        say "Restarted the tray icon on the new version"
    done
}

if [ "$UPDATE" -eq 1 ]; then
    restart_old_tray
    say "LAMPPost in $PREFIX is up to date. Running modules keep running; an open control panel offers to restart."
    exit 0
fi
if [ -n "$WEB_GROUP" ] && ! id -nG | tr ' ' '\n' | grep -qx "$WEB_GROUP"; then
    say "Log out and back in once, so phpMyAdmin can read its configuration (new group '$WEB_GROUP')"
fi
if [ "$LAMPPOST_OS" = macos ]; then
    say "Done! Open LAMPPost from Launchpad or ~/Applications, or run: $PREFIX/lamppost start"
else
    say "Done! Open \"LAMPPost Control Panel\" from the app grid, or run: $PREFIX/lamppost start"
fi
