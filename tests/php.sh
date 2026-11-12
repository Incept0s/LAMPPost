#!/bin/bash
#
# "lamppost php" without installing anything, in a throw-away prefix: the
# checks of versions and folders and their messages, php/versions.ini as
# read (comments, CRLF, entries that are dropped) and as written, the Apache
# configuration generated from it, "list" and "list --ini" (what the control
# panel reads), and "add" asking before it adds a package source.
#
#   tests/php.sh
#
# Runs the "lamppost" built in tools/ (cargo build --release, or
# LAMPPOST_TOOLS=<folder>); LAMPPOST_CLI=<program> tests another one.
# Adding and removing real versions is tests/container/php-versions.sh.
# Nothing is installed: "add" is only run where it has to stop and ask.
set -euo pipefail

if [ "$(id -u)" -eq 0 ]; then
    # LAMPPost never runs as root; in a container (CI) the test goes on as "nobody"
    command -v setpriv >/dev/null || { echo "tests/php.sh: run this as a normal user (or install util-linux for setpriv)" >&2; exit 1; }
    exec setpriv --reuid=65534 --regid=65534 --clear-groups -- "$0" "$@"
fi

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TOOLS=${LAMPPOST_TOOLS:-$ROOT/tools/target/release}
CLI=${LAMPPOST_CLI:-$TOOLS/lamppost}
[ -x "$CLI" ] || { echo "tests/php.sh: $CLI is missing - run: cd tools && cargo build --release" >&2; exit 1; }
T=$(mktemp -d)
PREFIX=$T/prefix
PASSED=0
trap 'rm -rf "$T"' EXIT

ok() { PASSED=$((PASSED + 1)); echo "  ok    $1"; }
fail() { echo "  FAIL  $1" >&2; exit 1; }
is() {  # <description> <got> <expected>
    if [ "$2" = "$3" ]; then ok "$1"; else fail "$1: got '$2', expected '$3'"; fi
}
run() {  # <arguments...>: OUT, ERR and RC of one "lamppost php" run
    set +e
    OUT=$(LAMPPOST_PREFIX=$PREFIX "$CLI" "$@" </dev/null 2>"$T/stderr")
    RC=$?
    set -e
    ERR=$(cat "$T/stderr")
}

mkdir -p "$PREFIX"/{apache/conf/extra,php,tmp} "$PREFIX"/htdocs/{blog,legacy,shop,"odd name",adminer,dashboard/css}
cp "$ROOT/src/distro.sh" "$PREFIX/"
printf 'ServerRoot "%s/apache"\n' "$PREFIX" > "$PREFIX/apache/conf/httpd.conf"
HTTPD_CONF=$(cat "$PREFIX/apache/conf/httpd.conf")

# what this system has, found the way distro.sh finds it
eval "$(bash -c '. "$1/distro.sh"; echo "FAMILY=$LAMPPOST_FAMILY BREW=$BREW_PREFIX FPM=$PHPFPM_BIN"' _ "$PREFIX")"
OWN=$("${FPM:-false}" -v 2>/dev/null | sed -n '1s/^PHP \([0-9]*\.[0-9]*\).*/\1/p' || true)
for f in /usr/sbin/php-fpm[0-9]* /opt/remi/php[0-9][0-9]/root/usr/sbin/php-fpm ${BREW:+"$BREW"/opt/php@[0-9]*/sbin/php-fpm}; do
    [ -x "$f" ] || continue
    case "$f" in
        /opt/remi/*) v=${f#/opt/remi/php}; v=${v%%/*}; v=${v:0:1}.${v:1} ;;
        */opt/php@*) v=${f##*/opt/php@}; v=${v%%/*} ;;
        *) v=${f##*php-fpm} ;;
    esac
    [ "$v" = "$OWN" ] || { echo "php: SKIPPED (PHP $v is added on this system; the test expects none)"; exit 0; }
done
ID=$(. /etc/os-release 2>/dev/null; echo "${ID:-}")
case "$FAMILY:$ID" in
    rpm:fedora) SOURCE="Remi's RPM repository (rpms.remirepo.net)" ;;
    deb:debian) SOURCE="the DEB.SURY.ORG PHP repository (packages.sury.org)" ;;
    deb:ubuntu) SOURCE="the ondrej/php PPA (ppa.launchpadcontent.net)" ;;
    brew:*) SOURCE="Homebrew (the php@<version> formulae)" ;;
    *) SOURCE="" ;;
esac
ADDED=no
{ [ "$FAMILY" = brew ] || [ -e /etc/yum.repos.d/lamppost-php.repo ] || [ -e /etc/apt/sources.list.d/lamppost-php.sources ]; } && ADDED=yes
older() { [ "${1/./}" -lt "${2/./}" ]; }
eol() {
    local year
    case "$1" in
        5.6) year=2018 ;; 7.0|7.1) year=2019 ;; 7.2) year=2020 ;; 7.3) year=2021 ;; 7.4) year=2022 ;;
        8.0) year=2023 ;; 8.1) year=2025 ;; 8.2) year=2026 ;; 8.3) year=2027 ;; 8.4) year=2028 ;;
        8.5) year=2029 ;; 8.6) year=2030 ;; *) return 1 ;;
    esac
    [ "$(date +%Y)" -gt "$year" ]
}
OFFERED=$(for v in 5.6 7.0 7.1 7.2 7.3 7.4 8.0 8.1 8.2 8.3 8.4 8.5 8.6; do
    [ "$FAMILY" = rpm ] && older "$v" 7.4 && continue
    [ "$FAMILY" = brew ] && { older "$v" 8.1 || eol "$v"; } && continue
    [ "$v" = "$OWN" ] || echo "$v"
done | tr '\n' ' ')
OFFERED_EOL=$(for v in $OFFERED; do eol "$v" && printf '%s ' "$v"; done | sed 's/ $//' || true)
NOT_OWN=8.3; [ "$OWN" = 8.3 ] && NOT_OWN=8.4
echo "System: PHP ${OWN:-none} ($FAMILY${ID:+, $ID}); can be added: $OFFERED"

ini() {  # <default> <distribution folders> <[folders] lines>: the expected "list --ini"
    printf '%s\n' "[php]" "distribution = $OWN" "default = $1" "source = $SOURCE" "source_added = $ADDED" \
        "installed = " "available = ${OFFERED% }" "available_eol = $OFFERED_EOL" "distribution_folders = $2" \
        "htdocs = blog legacy shop" "" "[folders]"
    [ -z "$3" ] || printf '%s\n' "$3"
}
list_head() {  # <note>: the expected first lines of "list"
    printf '%-6s %-14s %s\n' "PHP" "" "Used by"
    printf '%-6s %-14s %s\n' "$OWN" "distribution" "$1"
    if [ -n "$SOURCE" ]; then
        echo
        echo "Can be added: $OFFERED"
        echo "  lamppost php add <version>   from $SOURCE"
    fi
}
directory() {  # <folder>: the expected block (and the blank line before it) for a
    # folder on the distribution's PHP
    printf '\n\n<Directory "%s">\n    <FilesMatch "\\.(php|phar)$">\n        SetHandler "proxy:unix:%s/tmp/php-fpm.sock|fcgi://localhost"\n    </FilesMatch>\n</Directory>' \
        "$PREFIX/htdocs${1:+/$1}" "$PREFIX"
}
HEADER="# PHP versions per folder - generated by \"lamppost php\" from
# $PREFIX/php/versions.ini. Do not edit: it is rewritten.
# Everything not named here runs with the distribution's PHP (httpd.conf)."
INCLUDE='
# PHP versions per folder ("lamppost php")
IncludeOptional conf/extra/httpd-php-versions.conf'
saved() {  # <default> <[folders] lines>: the expected php/versions.ini
    printf '%s\n' "# Which PHP version serves what - written by \"lamppost php\"." "[php]" "default = $1" "" "[folders]"
    [ -z "$2" ] || printf '%s\n' "$2"
}

echo "Commands and their checks"
run php frobnicate
is "unknown command: usage on stderr, exit code 2" "$RC:$ERR" "2:lamppost php - more PHP versions next to your distribution's (or Homebrew's)

  lamppost php list                              installed versions and what uses them
  lamppost php add <version>                     install one (8.3, 7.4 ...; asks first)
  lamppost php remove <version> [--force]
  lamppost php use <version> --folder <folder>   one folder of htdocs
  lamppost php use distribution --folder <folder>
  lamppost php default <version|distribution>    everything else in htdocs"
run php add
is "add: no version" "$RC:$ERR" "2:lamppost: '' is not a PHP version (for example: 8.3)"
run php add 8.10
is "add: not a version" "$RC:$ERR" "2:lamppost: '8.10' is not a PHP version (for example: 8.3)"
if [ -n "$OWN" ]; then
    run php add "$OWN"
    is "add: the distribution's own" "$RC:$OUT" "0:PHP $OWN is your distribution's PHP - it is there already."
fi
if [ "$FAMILY" = rpm ] || [ "$FAMILY" = brew ]; then
    run php add 5.6 --yes
    is "add: a version not offered here" "$RC:$ERR" "2:lamppost: PHP 5.6 is not offered for this system (see: lamppost php list)"
fi
if [ -n "$SOURCE" ] && [ "$ADDED" = no ]; then
    NEW=$(echo $OFFERED | tr ' ' '\n' | tail -n1)
    run php add "$NEW"
    is "add: explains the package source" "$OUT" "PHP $NEW is not in your distribution. It comes from $SOURCE,
a package source that is not part of your distribution. LAMPPost adds it
limited to PHP packages that install next to your distribution's PHP; it
cannot replace other packages. \"lamppost php remove\" of the last added
version takes the source away again."
    is "add: without a terminal it needs --yes" "$RC:$ERR" "2:lamppost: run it with --yes to confirm"
fi
run php remove x
is "remove: not a version" "$RC:$ERR" "2:lamppost: 'x' is not a PHP version"
run php remove "$NOT_OWN"
is "remove: a version that was not added" "$RC:$ERR" "2:lamppost: PHP $NOT_OWN was not added (see: lamppost php list)"
run php use "$NOT_OWN"
is "use: no folder" "$RC:$ERR" "2:Usage: lamppost php use <version|distribution> --folder <folder in htdocs>"
run php use bogus --folder shop
is "use: not a version" "$RC:$ERR" "2:lamppost: 'bogus' is not a PHP version"
run php use "$NOT_OWN" --folder shop
is "use: a version that is not installed" "$RC:$ERR" "1:lamppost: PHP $NOT_OWN is not installed - first: lamppost php add $NOT_OWN"
for folder in ../apache "odd name" shop/./x /etc a//b; do
    run php use distribution --folder "$folder"
    is "use: refuses the folder '$folder'" "$RC:$ERR" "2:lamppost: '$folder' is not a folder name LAMPPost can use (letters, digits, . _ -)"
done
run php use distribution --folder nothere
is "use: a folder that does not exist" "$RC:$ERR" "2:lamppost: there is no folder $PREFIX/htdocs/nothere"
run php use distribution --folder dashboard/css
is "use: LAMPPost's own pages" "$RC:$ERR" "2:lamppost: dashboard/css is one of LAMPPost's own pages - they always use the distribution's PHP"
run php default bogus
is "default: not a version" "$RC:$ERR" "2:lamppost: 'bogus' is not a PHP version"
run php default "$NOT_OWN"
is "default: a version that is not installed" "$RC:$ERR" "1:lamppost: PHP $NOT_OWN is not installed - first: lamppost php add $NOT_OWN"
run __root-php add 8.3
is "__root-php refuses a normal user" "$RC:$ERR" "1:lamppost: __root-php must run as root"
[ -e "$PREFIX/php/versions.ini" ] && fail "nothing above wrote php/versions.ini"; ok "nothing above wrote php/versions.ini"

echo "Listing, with nothing chosen"
run php
is "php: lists by default" "$RC:$OUT" "0:$(list_head "everything else")"
run php list --ini
is "list --ini" "$RC:$OUT" "0:$(ini distribution "" "")"

echo "Choosing the distribution's PHP"
run php use distribution --folder shop/
is "use: a folder on the default needs no entry" "$RC:$OUT" "0:http://localhost/shop/ now runs with PHP $OWN (distribution)"
is "versions.ini is written" "$(cat "$PREFIX/php/versions.ini")" "$(saved distribution "")"
is "the Apache configuration is generated" "$(cat "$PREFIX/apache/conf/extra/httpd-php-versions.conf")" "$HEADER"
is "httpd.conf includes it" "$(cat "$PREFIX/apache/conf/httpd.conf")" "$HTTPD_CONF
$INCLUDE"
run php default distribution
is "default: the distribution's PHP" "$RC:$OUT" "0:Everything in htdocs without its own choice now runs with PHP $OWN (distribution)"
is "httpd.conf includes it once" "$(grep -c 'httpd-php-versions.conf' "$PREFIX/apache/conf/httpd.conf")" 1
if [ -n "$OWN" ]; then
    run php default "$OWN"
    is "default: the distribution's version by number" "$RC:$OUT" "0:Everything in htdocs without its own choice now runs with PHP $OWN (distribution)"
fi

echo "versions.ini written by hand"
printf '%s\n' "# written by hand" "[php]" "default = 7.4" "default = nonsense" "" "[folders]" \
    "shop = distribution" " legacy = 7.4" "blog=8.3" "trail = 8.3 " "../etc = 8.3" "odd = 9.99" \
    "garbage" "shop/./x = 8.3" "deep/er = 8.0" "; a comment" "[other]" "x = 8.3" | sed 's/$/\r/' > "$PREFIX/php/versions.ini"
run php list --ini
is "read: comments, CRLF and invalid entries are skipped" "$RC:$OUT" "0:$(ini 7.4 shop "blog = 8.3
deep/er = 8.0
shop = distribution")"
run php list
is "list: the distribution's PHP keeps LAMPPost's own pages" "$OUT" "$(list_head "LAMPPost's own pages, shop")"
run php use distribution --folder legacy
is "use: a folder on another default gets an entry" "$RC:$OUT" "0:http://localhost/legacy/ now runs with PHP $OWN (distribution)"
is "versions.ini: rewritten, sorted, invalid entries gone" "$(cat "$PREFIX/php/versions.ini")" "$(saved 7.4 "blog = 8.3
deep/er = 8.0
legacy = distribution
shop = distribution")"
is "Apache: versions not installed fall back, folders on the distribution's PHP are named" \
    "$(cat "$PREFIX/apache/conf/extra/httpd-php-versions.conf")" "$HEADER$(directory legacy)$(directory shop)"
run php default distribution
is "default: back to the distribution's PHP" "$RC:$OUT" "0:Everything in htdocs without its own choice now runs with PHP $OWN (distribution)"
is "versions.ini: entries that named the new default are gone" "$(cat "$PREFIX/php/versions.ini")" "$(saved distribution "blog = 8.3
deep/er = 8.0")"
is "Apache: nothing left to name" "$(cat "$PREFIX/apache/conf/extra/httpd-php-versions.conf")" "$HEADER"
is "httpd.conf still includes it once" "$(grep -c 'httpd-php-versions.conf' "$PREFIX/apache/conf/httpd.conf")" 1
run php list --ini
is "list --ini: folders on versions that are not installed stay listed" "$OUT" "$(ini distribution "" "blog = 8.3
deep/er = 8.0")"
leftovers=$(cd "$PREFIX" && find php apache -name '*.XXXXXX' -o -name 'versions.ini.*' -o -name 'httpd-php-versions.conf.*')
is "no temporary files are left" "$leftovers" ""

echo "php: all $PASSED checks passed"
