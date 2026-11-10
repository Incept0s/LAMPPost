#!/usr/bin/env bash
#
# LAMPPost uninstaller - run as your normal user:   ./uninstall.sh
#
# Stops all modules and undoes the system changes (port setting, group
# "apache", phpMyAdmin hook) and the app grid entry. Your data in
# /opt/lamppost (htdocs, databases, configs) is KEPT unless you pass --purge.
# Fedora's packages (httpd, mariadb, php, ...) stay installed, and so do
# Homebrew's on macOS.
#
set -euo pipefail
PREFIX=/opt/lamppost
SYSCTL_CONF=/etc/sysctl.d/50-lamppost.conf
PMA_CONF=/etc/phpMyAdmin/config.inc.php
MACOS=0
[ "$(uname -s)" = Darwin ] && MACOS=1

say() { printf '\033[1;33m==>\033[0m %s\n' "$*"; }

if [ "${1:-}" = "--root-part" ]; then
    [ "$(id -u)" -eq 0 ] || exit 1
    owner=$2 purge=$3
    # macOS: /opt/lamppost was all LAMPPost asked root for
    if [ "$MACOS" -eq 1 ]; then
        [ "$purge" = 1 ] && rm -rf "$PREFIX"
        exit 0
    fi
    rm -f "$SYSCTL_CONF"
    # (in a container or a locked-down kernel this cannot be written; the
    # rest of the clean-up still has to run)
    sysctl -q -w net.ipv4.ip_unprivileged_port_start=1024 2>/dev/null || true
    gpasswd -d "$owner" apache >/dev/null 2>&1 || true
    if [ -f "$PMA_CONF" ]; then
        sed -i '/^\/\* LAMPPost: use LAMPPost/,/^}$/d' "$PMA_CONF"
    fi
    # PHP versions added with "lamppost php add": their packages, the package
    # source they came from and its keys
    if [ -e /etc/yum.repos.d/lamppost-php.repo ] || [ -e /etc/apt/sources.list.d/lamppost-php.sources ]; then
        [ -x "$PREFIX/lamppost" ] && { "$PREFIX/lamppost" __root-php purge-all || true; }
        # whatever happened above: the source itself never stays behind
        rm -f /etc/yum.repos.d/lamppost-php.repo /etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-remi2025 \
              /etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-remi2026 /etc/apt/sources.list.d/lamppost-php.sources \
              /etc/apt/preferences.d/lamppost-php /usr/share/keyrings/lamppost-php.gpg
        rm -rf /var/lib/lamppost-php
    fi
    # leftovers of LIXAMPP, the old name of this project
    rm -f /etc/sysctl.d/50-lixampp.conf
    [ -f "$PMA_CONF" ] && sed -i -E '/^\/\* LIXAMPP:/,/^\}$/d' "$PMA_CONF" || true
    [ "$purge" = 1 ] && rm -rf /opt/lixampp || true
    # leftovers of earlier root-based versions
    rm -rf /usr/local/libexec/lamppost
    rm -f /usr/share/polkit-1/actions/org.lamppost.helper.policy
    [ "$purge" = 1 ] && rm -rf "$PREFIX" || true
    exit 0
fi

[ "$(id -u)" -ne 0 ] || { echo "Run as your normal user" >&2; exit 1; }
PURGE=0
[ "${1:-}" = "--purge" ] && PURGE=1 || true

if [ -x "$PREFIX/lamppost" ]; then
    say "Stopping all LAMPPost modules"
    "$PREFIX/lamppost" stop all || true
    # the addons' servers: database instances (and their containers) and apps
    [ -e "$PREFIX/addons/db" ] && { "$PREFIX/lamppost" db stop || true; }
    [ -e "$PREFIX/addons/node" ] && { "$PREFIX/lamppost" app stop || true; }
fi
# the control panel window and its tray icon (macOS: they run from the app)
pkill -f "^$PREFIX/lamppost-control" 2>/dev/null || true
pkill -f "LAMPPost.app/Contents/MacOS/lamppost-control" 2>/dev/null || true

if [ "$MACOS" -eq 1 ]; then
    say "Removing the app and the login item"
    rm -rf ~/Applications/LAMPPost.app
    launchctl bootout "gui/$(id -u)/org.lamppost.tray" 2>/dev/null || true
    rm -f ~/Library/LaunchAgents/org.lamppost.tray.plist
    # Homebrew's phpMyAdmin settings belong to you: no password for that
    for conf in /opt/homebrew/etc/phpmyadmin.config.inc.php /usr/local/etc/phpmyadmin.config.inc.php; do
        [ -f "$conf" ] && sed -i '' '/^\/\* LAMPPost: use LAMPPost/,/^}$/d' "$conf"
    done
    if [ "$PURGE" -eq 1 ]; then
        say "Removing $PREFIX - password required (sudo)"
        sudo /bin/bash "$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)/uninstall.sh" --root-part "$(id -un)" "$PURGE"
    fi
else
    say "Removing app grid entry"
    rm -f ~/.local/share/applications/lixampp-control.desktop \
          ~/.local/share/icons/hicolor/scalable/apps/lixampp.svg \
          ~/.config/autostart/lixampp-control.desktop
    rm -f ~/.local/share/applications/lamppost-control.desktop \
          ~/.local/share/icons/hicolor/scalable/apps/lamppost.svg \
          ~/.config/autostart/lamppost-control.desktop
    update-desktop-database -q ~/.local/share/applications 2>/dev/null || true

    say "Undoing system changes - password required"
    pkexec "$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)/uninstall.sh" --root-part "$(id -un)" "$PURGE"
fi

if [ "$PURGE" -eq 1 ]; then
    say "Removed $PREFIX including all websites and databases"
else
    say "Your data is still in $PREFIX (delete it with: ./uninstall.sh --purge)"
fi
