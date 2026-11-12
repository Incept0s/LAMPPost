#!/usr/bin/env bash
#
# Build a .deb. Run it on Debian or Ubuntu (the control panel is compiled
# here, so it matches that system's C library):
#
#     packaging/build-deb.sh [version]
#
# "make deb" runs this for you, in a Debian container if you are not on one.
set -euo pipefail

VERSION=${1:-2.0}
ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
OUT=$ROOT/dist
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT

command -v dpkg-deb >/dev/null || { echo "dpkg-deb is missing - run this on Debian/Ubuntu" >&2; exit 1; }
ARCH=$(dpkg --print-architecture)

PANEL=${CARGO_TARGET_DIR:-$ROOT/panel/target}/release/lamppost-control
TOOLS=${CARGO_TARGET_DIR:-$ROOT/tools/target}/release
if [ ! -x "$PANEL" ] || [ ! -x "$TOOLS/lamppost" ]; then
    command -v cargo >/dev/null || { echo "no control panel binary and no cargo to build one" >&2; exit 1; }
    # Debian's own cargo can be older than the dependencies need; rustup works
    have=$(rustc --version | awk '{print $2}')
    need=1.88.0
    if [ "$(printf '%s\n%s\n' "$need" "$have" | sort -V | head -n1)" != "$need" ]; then
        echo "rustc $have is too old (need $need or newer)." >&2
        echo "Install a current toolchain: https://rustup.rs" >&2
        exit 1
    fi
    echo "==> building the control panel, the command line tool and the servers"
    (cd "$ROOT/panel" && cargo build --release)
    (cd "$ROOT/tools" && cargo build --release)
fi

echo "==> assembling the package"
install -d "$STAGE/DEBIAN" "$STAGE/usr/share/lamppost" "$STAGE/usr/bin" \
           "$STAGE/etc/sysctl.d" "$STAGE/usr/share/icons/hicolor/scalable/apps" \
           "$STAGE/usr/share/doc/lamppost"
cp -a "$ROOT"/{src,templates,htdocs,assets,install.sh,uninstall.sh,README.md,LICENSE,THIRD-PARTY.md} \
      "$STAGE/usr/share/lamppost/"
install -Dm755 "$PANEL" "$STAGE/usr/share/lamppost/panel/lamppost-control"
for tool in lamppost lamppost-ftpd mail-catcher lamppost-mail lamppost-logs; do
    install -Dm755 "$TOOLS/$tool" "$STAGE/usr/share/lamppost/tools/$tool"
done
install -Dm755 "$ROOT/packaging/lamppost-setup" "$STAGE/usr/bin/lamppost-setup"
install -Dm644 "$ROOT/packaging/50-lamppost.conf" "$STAGE/etc/sysctl.d/50-lamppost.conf"
install -Dm644 "$ROOT/assets/lamppost.svg" "$STAGE/usr/share/icons/hicolor/scalable/apps/lamppost.svg"
install -Dm644 "$ROOT/LICENSE" "$STAGE/usr/share/doc/lamppost/copyright"
# licence notices of the crates compiled into the panel and the tools
python3 "$ROOT/packaging/third-party-licenses.py" "$STAGE/usr/share/doc/lamppost/THIRD-PARTY-LICENSES.txt"

SIZE=$(du -ks "$STAGE" | cut -f1)
cat > "$STAGE/DEBIAN/control" <<EOF
Package: lamppost
Version: $VERSION
Section: web
Priority: optional
Architecture: $ARCH
Maintainer: Incept0s <noreply@users.noreply.github.com>
Installed-Size: $SIZE
Depends: apache2, php-fpm, php-cli, php-mysql, php-gd, php-mbstring, php-intl,
 php-xml, php-zip, mariadb-server, mariadb-client, openssl, iproute2,
 pkexec | policykit-1, libc6
Recommends: phpmyadmin, tomcat10, tomcat10-admin
Homepage: https://github.com/Incept0s/lamppost
Description: XAMPP-style local web stack built on your distribution's packages
 LAMPPost gives you an XAMPP-style workflow on Linux: one window with Start and
 Stop buttons for Apache, MariaDB, an FTP server, a mail catcher and Tomcat,
 plus an htdocs folder for your PHP files and the familiar XAMPP layout.
 .
 Unlike XAMPP it ships no Apache, PHP, MariaDB or Tomcat of its own. It starts
 your distribution's packages with its own configuration in /opt/lamppost, so
 your local server is always the up-to-date, security-patched software from
 your distribution. Only the small FTP server and the mail catcher are
 LAMPPost's own (Rust programs, listening on this computer only).
 Every module runs as your own user, so starting and stopping needs no
 password.
 .
 This package installs the program files. Run "lamppost-setup" once as your
 normal user to create your personal instance in /opt/lamppost.
EOF

cat > "$STAGE/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
# ports from 21 upwards for normal programs (see the file for details)
[ -x /sbin/sysctl ] || [ -x /usr/sbin/sysctl ] && sysctl -q -p /etc/sysctl.d/50-lamppost.conf 2>/dev/null || true
# a first installation still needs lamppost-setup; an update brings the
# program files in the user's /opt/lamppost up to date by itself - as that
# user, without a password, keeping configuration and data
if [ "$1" = configure ] && [ -x /opt/lamppost/lamppost ]; then
    owner=$(stat -c %U /opt/lamppost)
    if [ "$owner" != root ] && id "$owner" >/dev/null 2>&1; then
        echo "Updating LAMPPost in /opt/lamppost (for $owner)..."
        runuser -l "$owner" -c '/usr/share/lamppost/install.sh --update' >/dev/null 2>&1 ||
            echo "Could not update /opt/lamppost - run lamppost-setup as $owner."
    fi
    exit 0
fi
cat <<'EOM'

LAMPPost is installed. Run this once as your normal user (not with sudo):

    lamppost-setup

It creates your instance in /opt/lamppost and adds LAMPPost to the app grid.

EOM
exit 0
EOF

cat > "$STAGE/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = purge ]; then
    sysctl -q -w net.ipv4.ip_unprivileged_port_start=1024 2>/dev/null || true
fi
exit 0
EOF
chmod 755 "$STAGE/DEBIAN/postinst" "$STAGE/DEBIAN/postrm"

mkdir -p "$OUT"
PACKAGE="$OUT/lamppost_${VERSION}_${ARCH}.deb"
dpkg-deb --build --root-owner-group "$STAGE" "$PACKAGE" >/dev/null
echo "==> $PACKAGE"
dpkg-deb --info "$PACKAGE" | sed -n '2,8p'

# --- the addons: lamppost-db and lamppost-node (their programs are built here) ----
# Their files go to /usr/share/lamppost/addons/<addon>; /opt/lamppost/addons/<addon>
# links there. /opt/lamppost belongs to the user who ran lamppost-setup, so
# the link is made here when it exists already, and by lamppost-setup if not.
build_addon() {  # <addon> <depends> <recommends> <summary> <description...>
    local addon=$1 depends=$2 recommends=$3 summary=$4 stage
    shift 4
    stage=$(mktemp -d)
    install -d "$stage/DEBIAN" "$stage/usr/share/lamppost/addons" "$stage/usr/share/doc/lamppost-$addon"
    cp -a "$ROOT/addons/$addon" "$stage/usr/share/lamppost/addons/$addon"
    install -Dm755 "$TOOLS/lamppost-$addon" "$stage/usr/share/lamppost/addons/$addon/bin/lamppost-$addon"
    install -Dm644 "$ROOT/LICENSE" "$stage/usr/share/doc/lamppost-$addon/copyright"
    {
        echo "Package: lamppost-$addon"
        echo "Version: $VERSION"
        echo "Section: web"
        echo "Priority: optional"
        echo "Architecture: $ARCH"
        echo "Maintainer: Incept0s <noreply@users.noreply.github.com>"
        echo "Installed-Size: $(du -ks "$stage" | cut -f1)"
        echo "Depends: $depends"
        [ -z "$recommends" ] || echo "Recommends: $recommends"
        echo "Homepage: https://github.com/Incept0s/lamppost"
        echo "Description: $summary"
        printf ' %s\n' "$@"
    } > "$stage/DEBIAN/control"
    cat > "$stage/DEBIAN/postinst" <<EOF
#!/bin/sh
set -e
if [ -d /opt/lamppost ] && [ ! -e /opt/lamppost/addons/$addon ]; then
    owner=\$(stat -c %u:%g /opt/lamppost)
    install -d -o "\${owner%:*}" -g "\${owner#*:}" /opt/lamppost/addons
    ln -s /usr/share/lamppost/addons/$addon /opt/lamppost/addons/$addon
    chown -h "\$owner" /opt/lamppost/addons/$addon
fi
exit 0
EOF
    cat > "$stage/DEBIAN/postrm" <<EOF
#!/bin/sh
set -e
if [ "\$1" = remove ] || [ "\$1" = purge ]; then
    [ ! -L /opt/lamppost/addons/$addon ] || rm -f /opt/lamppost/addons/$addon
fi
exit 0
EOF
    chmod 755 "$stage/DEBIAN/postinst" "$stage/DEBIAN/postrm"
    dpkg-deb --build --root-owner-group "$stage" "$OUT/lamppost-${addon}_${VERSION}_${ARCH}.deb" >/dev/null
    rm -rf "$stage"
    echo "==> $OUT/lamppost-${addon}_${VERSION}_${ARCH}.deb"
}

build_addon db "lamppost (>= $VERSION)" \
    "postgresql, sqlite3, mariadb-server, valkey-server, valkey-tools, podman, php-pgsql, php-sqlite3, adminer" \
    "Database instances for LAMPPost: PostgreSQL, SQLite, MariaDB, MySQL, MongoDB" \
    "Adds a Databases tab and \"lamppost db\" to LAMPPost: as many database" \
    "instances as you like, each in its own folder with its own port." \
    "PostgreSQL, SQLite and extra MariaDB servers run from Debian's packages as" \
    "your user; MySQL and MongoDB, which Debian does not package, run their" \
    "official images in rootless Podman. Everything listens on 127.0.0.1 only."
build_addon node "lamppost (>= $VERSION), nodejs, npm, curl, xz-utils" "" \
    "Vite and npm dev servers for LAMPPost" \
    "Adds an Apps tab and \"lamppost app\" to LAMPPost: register Vite (React," \
    "Vue, ...) and other npm projects, and start, stop and watch their dev" \
    "servers next to the rest of the stack, with Debian's Node.js."
