#!/bin/bash
#
# "lamppost php": add a PHP version, serve a folder with it, remove it again.
#
# Runs as root INSIDE a throw-away container - it installs packages and adds
# a package source, so it refuses to run anywhere else:
#
#   podman run --rm --sysctl net.ipv4.ip_unprivileged_port_start=21 \
#       -v "$PWD":/src:ro -v <folder with the tools>:/tools:ro \
#       fedora:43 /src/tests/container/php-versions.sh
#
# (also debian:13 and ubuntu:24.04). The tools are LAMPPost's Rust programs
# (tests/in-containers.sh builds them; LAMPPOST_TOOLS=<folder> elsewhere).
# LAMPPost itself is installed and used by a normal user in there; "pkexec"
# is replaced by sudo without a password.
set -euo pipefail

[ -e /run/.containerenv ] || [ -e /.dockerenv ] || [ -n "${GITHUB_ACTIONS:-}" ] || {
    echo "tests/container/php-versions.sh: only for a throw-away container" >&2; exit 1; }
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
lamppost() { as_user "/opt/lamppost/lamppost $*"; }
page() { curl -s -m 20 "http://localhost/$1"; }

echo "Preparing the container"
if command -v dnf >/dev/null; then
    FAMILY=rpm
    dnf -y -q install --setopt=install_weak_deps=False httpd mod_ssl php-fpm php-cli mariadb-server openssl iproute \
        python3 sudo curl findutils procps-ng util-linux tar >/dev/null 2>&1
else
    FAMILY=deb
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq >/dev/null
    apt-get install -y -qq --no-install-recommends apache2 php-fpm php-cli mariadb-server openssl iproute2 \
        python3 sudo curl ca-certificates procps >/dev/null 2>&1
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

OWN=$(php -r 'echo PHP_MAJOR_VERSION, ".", PHP_MINOR_VERSION;')
OWN_PHP=$(readlink -f "$(command -v php)")
case "$OWN" in 8.3) NEW=8.4 ;; *) NEW=8.3 ;; esac
OLD=7.4
echo "The distribution's PHP is $OWN; adding $NEW and $OLD"

as_user "mkdir -p /opt/lamppost/htdocs/shop /opt/lamppost/htdocs/legacy /opt/lamppost/htdocs/plain /opt/lamppost/htdocs/ancient"
for site in shop legacy plain ancient dashboard; do
    as_user "printf '<?php echo PHP_MAJOR_VERSION, \".\", PHP_MINOR_VERSION;' > /opt/lamppost/htdocs/$site/version.php"
done
lamppost start apache >/dev/null || fail "Apache starts"
is "before: every folder runs the distribution's PHP" "$(page shop/version.php)" "$OWN"

echo "Adding versions"
if lamppost php add "$NEW" </dev/null >/dev/null 2>&1; then fail "add without --yes must not add a package source"; else ok "add asks before it adds a package source"; fi
lamppost php add "$NEW" --yes > /tmp/add.log 2>&1 || { tail -20 /tmp/add.log; fail "php add $NEW"; }
ok "php add $NEW"
lamppost php add "$OLD" --yes > /tmp/add-old.log 2>&1 || { tail -20 /tmp/add-old.log; fail "php add $OLD"; }
ok "php add $OLD (past its end of life, still offered)"
is "the php command is still the distribution's" "$(readlink -f "$(command -v php)")" "$OWN_PHP"
is "php$NEW command" "$(as_user "/opt/lamppost/php/bin/php$NEW -r 'echo PHP_MAJOR_VERSION, \".\", PHP_MINOR_VERSION;'")" "$NEW"
case "$(as_user "/opt/lamppost/php/bin/php$NEW --ini")" in
    *"/opt/lamppost/php/php.ini"*) ok "it uses LAMPPost's php.ini" ;; *) fail "it uses LAMPPost's php.ini" ;; esac
if [ "$FAMILY" = rpm ]; then
    FOREIGN=$(dnf -q repoquery --installed --qf '%{name} %{from_repo}\n' 2>/dev/null | awk '$2 == "lamppost-php" { print $1 }' | grep -v '^php[0-9][0-9]' || true)
    is "only side-by-side PHP packages came from the extra source" "$FOREIGN" ""
else
    is "an upgrade takes nothing else from the extra source" "$(apt-get -s upgrade 2>/dev/null | grep '^Inst' | grep -ci 'sury\|ondrej' || true)" "0"
    case "$(systemctl is-enabled "php$NEW-fpm" 2>/dev/null || echo off)" in enabled) fail "no system service for PHP $NEW" ;; *) ok "no system service for PHP $NEW" ;; esac
fi

if [ "$FAMILY" = deb ]; then
    lamppost php add 5.6 --yes > /tmp/add-56.log 2>&1 || { tail -20 /tmp/add-56.log; fail "php add 5.6"; }
    lamppost php use 5.6 --folder ancient >/dev/null || fail "php use 5.6 --folder ancient"
    is "the oldest offered version runs: PHP 5.6" "$(page ancient/version.php)" "5.6"
    lamppost php remove 5.6 --force >/dev/null 2>&1 || fail "php remove 5.6 --force"
else
    if lamppost php add 5.6 --yes >/dev/null 2>&1; then fail "5.6 is not offered on Fedora"; else ok "a version the source does not have is refused (5.6 on Fedora)"; fi
fi

echo "Choosing versions"
lamppost php use "$NEW" --folder shop >/dev/null || fail "php use $NEW --folder shop"
lamppost php use "$OLD" --folder legacy >/dev/null || fail "php use $OLD --folder legacy"
is "shop runs PHP $NEW" "$(page shop/version.php)" "$NEW"
is "legacy runs PHP $OLD" "$(page legacy/version.php)" "$OLD"
is "other folders keep the distribution's PHP" "$(page plain/version.php)" "$OWN"
if lamppost php use "$NEW" --folder dashboard >/dev/null 2>&1; then fail "LAMPPost's own pages cannot be changed"; else ok "LAMPPost's own pages cannot be changed"; fi
if lamppost php use "$NEW" --folder ../apache >/dev/null 2>&1; then fail "a path outside htdocs is refused"; else ok "a path outside htdocs is refused"; fi
if lamppost php use 9.9 --folder shop >/dev/null 2>&1; then fail "a version that is not installed is refused"; else ok "a version that is not installed is refused"; fi
lamppost php default "$NEW" >/dev/null || fail "php default $NEW"
is "default $NEW: other folders follow" "$(page plain/version.php)" "$NEW"
is "LAMPPost's own pages stay on the distribution's PHP" "$(page dashboard/version.php)" "$OWN"
is "legacy keeps its own choice" "$(page legacy/version.php)" "$OLD"
lamppost php use distribution --folder shop >/dev/null || fail "php use distribution --folder shop"
is "a folder can go back to the distribution's PHP" "$(page shop/version.php)" "$OWN"
lamppost restart apache >/dev/null || fail "Apache restarts"
is "after a restart: default" "$(page plain/version.php)" "$NEW"
is "after a restart: legacy" "$(page legacy/version.php)" "$OLD"
LIST=$(lamppost php list)
case "$LIST" in *"$OLD "*"legacy"*"no security fixes"*) ok "list shows versions, folders and the end of life" ;; *) echo "$LIST"; fail "php list" ;; esac
case "$LIST" in *"$OWN "*"distribution"*"shop"*) ok "list shows the folder set back to the distribution's PHP" ;; *) echo "$LIST"; fail "php list" ;; esac
LIST=$(lamppost php list --ini)
case "$LIST" in *"default = $NEW"*"[version:$OLD]"*"folders = legacy"*) ok "list --ini for the control panel" ;; *) echo "$LIST"; fail "php list --ini" ;; esac

echo "Removing"
if lamppost php remove "$NEW" >/dev/null 2>&1; then fail "a version in use is not removed"; else ok "a version in use is not removed without --force"; fi
lamppost php remove "$NEW" --force > /tmp/remove.log 2>&1 || { tail -20 /tmp/remove.log; fail "php remove $NEW --force"; }
is "its folders are back on the distribution's PHP" "$(page plain/version.php)" "$OWN"
is "the other added version still works" "$(page legacy/version.php)" "$OLD"
[ -e /etc/yum.repos.d/lamppost-php.repo ] || [ -e /etc/apt/sources.list.d/lamppost-php.sources ] || fail "the source stays while a version is left"
ok "the package source stays while a version is left"
lamppost php remove "$OLD" --force > /tmp/remove-old.log 2>&1 || { tail -20 /tmp/remove-old.log; fail "php remove $OLD --force"; }
is "everything is back on the distribution's PHP" "$(page legacy/version.php)" "$OWN"
LEFT=$(ls /etc/yum.repos.d/lamppost-php.repo /etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-* /etc/apt/sources.list.d/lamppost-php.sources \
    /etc/apt/preferences.d/lamppost-php /usr/share/keyrings/lamppost-php.gpg /var/lib/lamppost-php 2>/dev/null || true)
is "the package source, its keys and the pin are gone" "$LEFT" ""
if [ "$FAMILY" = rpm ]; then
    is "no added PHP package is left" "$(rpm -qa 'php[0-9][0-9]*' | wc -l)" "0"
    is "the imported keys are gone" "$(rpm -q gpg-pubkey --qf '%{SUMMARY}\n' 2>/dev/null | grep -c 'Remi' || true)" "0"
else
    is "no added PHP package is left" "$(dpkg-query -W -f='${Package} ${Status}\n' 'php[0-9].[0-9]-*' 2>/dev/null | grep 'ok installed' | grep -vc "^php$OWN-" || true)" "0"
    is "php-common is the distribution's again" "$(apt-cache policy php-common | awk '/Installed:/ { print $2 }')" "$(apt-cache madison php-common | awk -F'|' 'NR == 1 { gsub(/ /, "", $2); print $2 }')"
fi
is "the php command is still the distribution's" "$(readlink -f "$(command -v php)")" "$OWN_PHP"
is "the dashboard still works" "$(curl -s -o /dev/null -w '%{http_code}' http://localhost/dashboard/)" "200"
lamppost stop apache >/dev/null
is "nothing of PHP-FPM is left running" "$(pgrep -c php-fpm || true)" "0"

echo "Uninstalling LAMPPost with a version still added"
lamppost php add "$NEW" --yes > /tmp/add-again.log 2>&1 || { tail -20 /tmp/add-again.log; fail "php add $NEW again"; }
as_user "cd lamppost && ./uninstall.sh" > /tmp/uninstall.log 2>&1 || { tail -20 /tmp/uninstall.log; fail "uninstall.sh"; }
LEFT=$(ls /etc/yum.repos.d/lamppost-php.repo /etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-* /etc/apt/sources.list.d/lamppost-php.sources \
    /etc/apt/preferences.d/lamppost-php /usr/share/keyrings/lamppost-php.gpg /var/lib/lamppost-php 2>/dev/null || true)
is "uninstall.sh removes the package source" "$LEFT" ""
if [ "$FAMILY" = rpm ]; then
    is "uninstall.sh removes the added PHP" "$(rpm -qa 'php[0-9][0-9]*' | wc -l)" "0"
else
    is "uninstall.sh removes the added PHP" "$(dpkg-query -W -f='${Package} ${Status}\n' 'php[0-9].[0-9]-*' 2>/dev/null | grep 'ok installed' | grep -vc "^php$OWN-" || true)" "0"
fi

echo "php-versions: all $PASSED checks passed (distribution PHP $OWN, added $NEW and $OLD)"
