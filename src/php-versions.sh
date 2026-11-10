#!/bin/bash
# LAMPPost - more PHP versions next to the distribution's ("lamppost php").
#
# Sourced by the "lamppost" command line tool (PREFIX and distro.sh are
# there already) and, for the clean-up, by uninstall.sh.
#
# Strictly opt-in: nothing here touches the system until "lamppost php add
# <version>" is run. That adds ONE extra package source, limited to PHP
# packages that install next to the distribution's PHP:
#
#   Fedora   Remi's RPM repository      (only php<NN> and php<NN>-* packages)
#   Debian   packages.sury.org          (pinned below the distribution; only
#   Ubuntu   the ondrej/php PPA          php-common is taken from it besides
#                                        the php<N.N>-* packages)
#   macOS    no extra source: Homebrew's own php@8.3 ... formulae, which are
#            keg-only and so never replace "php"; installed as you, no root
#
# The distribution's PHP stays the default and keeps running LAMPPost's own
# pages. Each extra version runs its own PHP-FPM (as you, on its own socket
# in tmp/); which folder of htdocs uses which version is in php/versions.ini
# and becomes apache/conf/extra/httpd-php-versions.conf.
#
# Root is needed for the package manager only: "lamppost __root-php" runs
# through pkexec and receives nothing but a verb and a version number.

PHPV_STATE=$PREFIX/php/versions.ini
PHPV_APACHE=$PREFIX/apache/conf/extra/httpd-php-versions.conf
PHPV_REPO_RPM=/etc/yum.repos.d/lamppost-php.repo
PHPV_REPO_DEB=/etc/apt/sources.list.d/lamppost-php.sources
PHPV_PIN_DEB=/etc/apt/preferences.d/lamppost-php
PHPV_KEY_DEB=/usr/share/keyrings/lamppost-php.gpg
PHPV_ROOT_STATE=/var/lib/lamppost-php
# LAMPPost's own pages in htdocs: always the distribution's PHP
PHPV_OWN_FOLDERS="dashboard adminer"

# --- versions -----------------------------------------------------------------
phpv_valid() { [[ "${1:-}" =~ ^(5\.6|7\.[0-4]|[89]\.[0-9])$ ]]; }

phpv_in() {  # <word> <list>: no pipe, so "pipefail" cannot turn a match into a failure
    case " $(echo $2) " in *" $1 "*) return 0 ;; *) return 1 ;; esac
}

phpv_older() { [ "${1/./}" -lt "${2/./}" ]; }  # <version> <than>: 7.4 is older than 8.0

phpv_distro() {  # the distribution's PHP: "8.4"
    "${PHPFPM_BIN:-false}" -v 2>/dev/null | sed -n '1s/^PHP \([0-9]*\.[0-9]*\).*/\1/p'
}

phpv_fpm_bin() {  # <version>
    if [ "$LAMPPOST_FAMILY" = brew ]; then echo "$BREW_PREFIX/opt/php@$1/sbin/php-fpm"
    elif [ "$LAMPPOST_FAMILY" = deb ]; then echo "/usr/sbin/php-fpm$1"
    else echo "/opt/remi/php${1/./}/root/usr/sbin/php-fpm"; fi
}

phpv_cli_bin() {  # <version>
    if [ "$LAMPPOST_FAMILY" = brew ]; then echo "$BREW_PREFIX/opt/php@$1/bin/php"
    elif [ "$LAMPPOST_FAMILY" = deb ]; then echo "/usr/bin/php$1"
    else echo "/opt/remi/php${1/./}/root/usr/bin/php"; fi
}

phpv_installed() {  # <version>: an extra version (not the distribution's)
    [ "$1" != "$(phpv_distro)" ] && [ -x "$(phpv_fpm_bin "$1")" ]
}

phpv_installed_list() {  # the extra versions, oldest first
    local f v own
    own=$(phpv_distro)
    for f in /usr/sbin/php-fpm[0-9]* /opt/remi/php[0-9][0-9]/root/usr/sbin/php-fpm \
             ${BREW_PREFIX:+"$BREW_PREFIX"/opt/php@[0-9]*/sbin/php-fpm}; do
        [ -x "$f" ] || continue
        case "$f" in
            /opt/remi/*) v=${f#/opt/remi/php}; v=${v%%/*}; v=${v:0:1}.${v:1} ;;
            */opt/php@*) v=${f##*/opt/php@}; v=${v%%/*} ;;
            *) v=${f##*php-fpm} ;;
        esac
        phpv_valid "$v" && [ "$v" != "$own" ] && echo "$v"
    done | sort -V
}

# The year php.net's security fixes for a branch end (31 December). The
# package sources keep patching old branches for a while, but not forever.
phpv_eol() {  # <version>: succeeds when the branch is past its end of life
    local year
    case "$1" in
        5.6) year=2018 ;; 7.0|7.1) year=2019 ;; 7.2) year=2020 ;; 7.3) year=2021 ;; 7.4) year=2022 ;;
        8.0) year=2023 ;; 8.1) year=2025 ;; 8.2) year=2026 ;; 8.3) year=2027 ;; 8.4) year=2028 ;;
        8.5) year=2029 ;; 8.6) year=2030 ;; *) return 1 ;;
    esac
    [ "$(date +%Y)" -gt "$year" ]
}

# What can be added here: the source's oldest version differs.
phpv_offered() {
    local v own
    own=$(phpv_distro)
    for v in 5.6 7.0 7.1 7.2 7.3 7.4 8.0 8.1 8.2 8.3 8.4 8.5 8.6; do
        [ "$LAMPPOST_FAMILY" = rpm ] && phpv_older "$v" 7.4 && continue   # Remi's Fedora repository starts at 7.4
        # Homebrew drops a version soon after its end of life
        [ "$LAMPPOST_FAMILY" = brew ] && { phpv_older "$v" 8.1 || phpv_eol "$v"; } && continue
        [ "$v" = "$own" ] || phpv_installed "$v" || echo "$v"
    done
}

# --- the package source -------------------------------------------------------
phpv_os() {  # sets OS_ID and OS_CODENAME from /etc/os-release
    OS_ID=$(. /etc/os-release 2>/dev/null; echo "${ID:-}")
    OS_CODENAME=$(. /etc/os-release 2>/dev/null; echo "${UBUNTU_CODENAME:-${DEBIAN_CODENAME:-${VERSION_CODENAME:-}}}")
    # Ubuntu's relatives (Mint, Pop!_OS ...) use Ubuntu's packages
    if [ "$OS_ID" != ubuntu ] && [ "$OS_ID" != debian ] && [ "$LAMPPOST_FAMILY" = deb ]; then
        if (. /etc/os-release 2>/dev/null; [ -n "${UBUNTU_CODENAME:-}" ]); then OS_ID=ubuntu
        elif (. /etc/os-release 2>/dev/null; case " ${ID_LIKE:-} " in *" debian "*) true ;; *) false ;; esac); then OS_ID=debian
        fi
    fi
}

phpv_source_name() {
    phpv_os
    case "$LAMPPOST_FAMILY:$OS_ID" in
        rpm:fedora) echo "Remi's RPM repository (rpms.remirepo.net)" ;;
        deb:debian) echo "the DEB.SURY.ORG PHP repository (packages.sury.org)" ;;
        deb:ubuntu) echo "the ondrej/php PPA (ppa.launchpadcontent.net)" ;;
        brew:*) echo "Homebrew (the php@<version> formulae)" ;;
        *) return 1 ;;
    esac
}

# Homebrew needs no extra source: its own formulae are always "added"
phpv_source_added() { [ "$LAMPPOST_FAMILY" = brew ] || [ -e "$PHPV_REPO_RPM" ] || [ -e "$PHPV_REPO_DEB" ]; }

phpv_packages() {  # <version> <required|optional>
    local v=$1 t=${1/./} e
    if [ "$LAMPPOST_FAMILY" = deb ]; then
        if [ "$2" = required ]; then echo "php$v-fpm php$v-cli"; return; fi
        for e in mysql gd mbstring intl xml zip curl pgsql sqlite3 opcache readline; do printf 'php%s-%s ' "$v" "$e"; done
    else
        if [ "$2" = required ]; then echo "php$t-php-fpm php$t-php-cli"; return; fi
        for e in mysqlnd gd mbstring intl xml pecl-zip sodium opcache pgsql process pdo; do printf 'php%s-php-%s ' "$t" "$e"; done
    fi
}

# --- root: the package manager (pkexec lamppost __root-php <verb> [version]) ---
phpv_root_source() {  # writes the package source, limited to PHP packages
    local keys=$PREFIX/php/keys
    phpv_os
    case "$LAMPPOST_FAMILY:$OS_ID" in
        rpm:fedora)
            [ -e "$PHPV_REPO_RPM" ] && return 0
            install -m 644 "$keys/remi2025.asc" /etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-remi2025 || return 1
            install -m 644 "$keys/remi2026.asc" /etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-remi2026 || return 1
            cat > "$PHPV_REPO_RPM" <<'EOF'
# Added by LAMPPost ("lamppost php add"); removed again by "lamppost php
# remove" of the last extra version and by LAMPPost's uninstall.sh.
#
# Remi's RPM repository, limited by "includepkgs" to the PHP packages that
# install next to Fedora's PHP (php83, php83-php-fpm ...). Nothing else is
# ever taken from it, so it cannot replace a Fedora package.
[lamppost-php]
name=PHP versions for LAMPPost (Remi's RPM repository, side-by-side PHP only)
mirrorlist=https://rpms.remirepo.net/fedora/$releasever/remi/$basearch/httpsmirror
enabled=1
gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-remi2025 file:///etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-remi2026
includepkgs=php[0-9][0-9],php[0-9][0-9]-*
EOF
            ;;
        deb:debian|deb:ubuntu)
            [ -e "$PHPV_REPO_DEB" ] && return 0
            [ -n "$OS_CODENAME" ] || { echo "lamppost: this system does not name its release (os-release)" >&2; return 1; }
            local key=sury.gpg uri=https://packages.sury.org/php/ pin="origin packages.sury.org"
            if [ "$OS_ID" = ubuntu ]; then
                key=ondrej.gpg uri=https://ppa.launchpadcontent.net/ondrej/php/ubuntu pin="release o=LP-PPA-ondrej-php"
            fi
            install -D -m 644 "$keys/$key" "$PHPV_KEY_DEB" || return 1
            cat > "$PHPV_REPO_DEB" <<EOF
# Added by LAMPPost ("lamppost php add"); removed again by "lamppost php
# remove" of the last extra version and by LAMPPost's uninstall.sh.
# $PHPV_PIN_DEB keeps it below the distribution's packages.
Types: deb
URIs: $uri
Suites: $OS_CODENAME
Components: main
Signed-By: $PHPV_KEY_DEB
EOF
            cat > "$PHPV_PIN_DEB" <<EOF
# Added by LAMPPost with $PHPV_REPO_DEB.
# Priority 100: a package from this source is only installed when asked for
# (php8.3-fpm ...) or needed by one of those; it never replaces a package of
# the distribution on an upgrade.
Package: *
Pin: $pin
Pin-Priority: 100

# The one exception: the distribution's php-common refuses other versions'
# packages, this source's php-common accepts all of them.
Package: php-common
Pin: $pin
Pin-Priority: 500
EOF
            ;;
        *)
            echo "lamppost: more PHP versions are available on Fedora, Debian and Ubuntu only" >&2
            return 1 ;;
    esac
}

phpv_root_add() {  # <version>
    local v=$1 required optional p available=() before
    read -r -a required <<< "$(phpv_packages "$v" required)"
    read -r -a optional <<< "$(phpv_packages "$v" optional)"
    phpv_root_source || return 1
    if [ "$LAMPPOST_FAMILY" = deb ]; then
        local php_before
        php_before=$(readlink -f /usr/bin/php 2>/dev/null || true)
        apt-get update -qq || return 1
        for p in "${optional[@]}"; do
            apt-cache show "$p" >/dev/null 2>&1 && available+=("$p")
        done
        mkdir -p "$PHPV_ROOT_STATE"
        before=$(dpkg-query -W -f='${Package}\n' | sort)
        DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
            "${required[@]}" "${available[@]}" || return 1
        # remember what came with it, for a clean removal
        comm -13 <(printf '%s\n' "$before") <(dpkg-query -W -f='${Package}\n' | sort) >> "$PHPV_ROOT_STATE/packages"
        sort -u -o "$PHPV_ROOT_STATE/packages" "$PHPV_ROOT_STATE/packages"
        # LAMPPost starts this PHP-FPM itself, as the user: no system service
        if command -v systemctl >/dev/null 2>&1; then
            systemctl disable "php$v-fpm.service" >/dev/null 2>&1 || true
            [ -d /run/systemd/system ] && systemctl stop "php$v-fpm.service" >/dev/null 2>&1 || true
        fi
        # "php" stays the distribution's version, whatever was added
        if [ -n "$php_before" ] && [ "$(readlink -f /usr/bin/php 2>/dev/null)" != "$php_before" ]; then
            update-alternatives --set php "$php_before" >/dev/null 2>&1 && touch "$PHPV_ROOT_STATE/alternatives"
        fi
    else
        dnf install -y --setopt=install_weak_deps=False --skip-unavailable \
            "${required[@]}" "${optional[@]}" || return 1
    fi
    [ -x "$(phpv_fpm_bin "$v")" ] || {
        echo "lamppost: PHP $v was not installed - the package source does not offer it for this system" >&2
        phpv_root_cleanup
        return 1
    }
}

phpv_root_remove() {  # <version>
    local v=$1 t=${1/./}
    if [ "$LAMPPOST_FAMILY" = deb ]; then
        DEBIAN_FRONTEND=noninteractive apt-get purge -y "php$v-*" || return 1
    else
        dnf remove -y "php$t" "php$t-*" || return 1
    fi
    phpv_root_cleanup
}

# Once no extra version is left: the package source, its keys and what came
# with it go too, and the system is as it was before the first "add".
phpv_root_cleanup() {
    [ -z "$(phpv_installed_list)" ] || return 0
    if [ "$LAMPPOST_FAMILY" = deb ]; then
        local p own
        rm -f "$PHPV_REPO_DEB" "$PHPV_PIN_DEB" "$PHPV_KEY_DEB"
        apt-get update -qq || true
        # php-common back to the distribution's version
        own=$(apt-cache madison php-common 2>/dev/null | awk -F'|' 'NR == 1 { gsub(/ /, "", $2); print $2 }')
        if [ -n "$own" ] && dpkg-query -W -f='${Status}' php-common 2>/dev/null | grep -q "ok installed" &&
           [ "$(dpkg-query -W -f='${Version}' php-common)" != "$own" ]; then
            DEBIAN_FRONTEND=noninteractive apt-get install -y --allow-downgrades "php-common=$own" || true
        fi
        # helper packages that only this source has (an old library, for example)
        if [ -f "$PHPV_ROOT_STATE/packages" ]; then
            while read -r p; do
                [ -n "$p" ] || continue
                dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q "ok installed" || continue
                [ -n "$(apt-cache madison "$p" 2>/dev/null)" ] && continue   # the distribution has it too
                DEBIAN_FRONTEND=noninteractive apt-get purge -y "$p" || true
            done < "$PHPV_ROOT_STATE/packages"
        fi
        if [ -e "$PHPV_ROOT_STATE/alternatives" ]; then
            update-alternatives --auto php >/dev/null 2>&1 || true
        fi
        rm -rf "$PHPV_ROOT_STATE"
    else
        rm -f "$PHPV_REPO_RPM" /etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-remi2025 /etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-remi2026
        # the keys dnf imported - unless Remi's own repository package uses them
        if ! rpm -q remi-release >/dev/null 2>&1; then
            rpm -q gpg-pubkey --qf '%{NAME}-%{VERSION}-%{RELEASE} %{SUMMARY}\n' 2>/dev/null |
                awk '/Remi.s RPM repository/ { print $1 }' | xargs -r rpm -e 2>/dev/null || true
        fi
    fi
}

phpv_root() {  # <add|remove|purge-all> [version]
    [ "$(id -u)" -eq 0 ] || { echo "lamppost: __root-php must run as root" >&2; return 1; }
    local v
    case "${1:-}" in
        add|remove)
            phpv_valid "${2:-}" || { echo "lamppost: '${2:-}' is not a PHP version" >&2; return 2; }
            [ "$2" != "$(phpv_distro)" ] || { echo "lamppost: PHP $2 is the distribution's own" >&2; return 2; }
            "phpv_root_$1" "$2" ;;
        purge-all)
            for v in $(phpv_installed_list); do phpv_root_remove "$v" || return 1; done
            phpv_root_cleanup ;;
        *) echo "lamppost: unknown __root-php verb" >&2; return 2 ;;
    esac
}

# --- which folder uses which version (php/versions.ini) ------------------------
# DEFAULT is "distribution" or a version; FOLDERS maps a folder of htdocs to
# a version, or to "distribution" when the default is another one.
phpv_valid_folder() {  # a path below htdocs: no "..", no odd characters
    [[ "${1:-}" =~ ^[A-Za-z0-9._-]+(/[A-Za-z0-9._-]+)*$ ]] && [[ "/$1/" != */../* ]] && [[ "/$1/" != */./* ]]
}

phpv_load() {
    declare -g DEFAULT=distribution
    declare -g -A FOLDERS=()
    local section="" line key value
    [ -f "$PHPV_STATE" ] || return 0
    while IFS= read -r line; do
        line=${line%$'\r'}
        case "$line" in
            "["*"]") section=${line#[}; section=${section%]}; continue ;;
            ""|"#"*|";"*) continue ;;
        esac
        key=${line%%=*}; value=${line#*=}
        key=${key%"${key##*[! ]}"}; value=${value#"${value%%[! ]*}"}
        if [ "$section" = php ] && [ "$key" = default ]; then
            phpv_valid "$value" && DEFAULT=$value
        elif [ "$section" = folders ] && phpv_valid_folder "$key" &&
             { phpv_valid "$value" || [ "$value" = distribution ]; }; then
            FOLDERS[$key]=$value
        fi
    done < "$PHPV_STATE"
}

phpv_save() {
    local key tmp
    tmp=$(mktemp "$PHPV_STATE.XXXXXX") || return 1
    {
        echo "# Which PHP version serves what - written by \"lamppost php\"."
        echo "[php]"
        echo "default = $DEFAULT"
        echo
        echo "[folders]"
        for key in $(printf '%s\n' "${!FOLDERS[@]}" | sort); do echo "$key = ${FOLDERS[$key]}"; done
    } > "$tmp" && mv -f "$tmp" "$PHPV_STATE"
}

phpv_used() {  # the extra versions something is set to, installed ones only
    local v
    phpv_load
    { [ "$DEFAULT" = distribution ] || echo "$DEFAULT"; printf '%s\n' "${FOLDERS[@]}"; } |
        grep -v '^distribution$' | grep . | sort -uV | while read -r v; do phpv_installed "$v" && echo "$v"; done
}

# --- PHP-FPM, one per version ---------------------------------------------------
phpv_conf() { echo "$PREFIX/php/versions/$1/php-fpm.conf"; }
phpv_sock() { echo "$PREFIX/tmp/php-fpm-$1.sock"; }

phpv_pid() {  # <version>: prints the PID of its running PHP-FPM
    local pid
    pid=$(read_pid "$PREFIX/tmp/php-fpm-$1.pid")
    pid_is "$pid" "$(phpv_conf "$1")" && echo "$pid"
}

phpv_write_conf() {  # <version>: derived from the version, rewritten at every start
    local v=$1 conf
    conf=$(phpv_conf "$v")
    mkdir -p "$(dirname "$conf")" "$PREFIX/php/logs"
    {
        echo "; PHP $v for LAMPPost - generated by \"lamppost php\", rewritten at every start."
        echo "; Settings for all versions: $PREFIX/php/php.ini"
        echo "[global]"
        echo "pid = $PREFIX/tmp/php-fpm-$v.pid"
        echo "error_log = $PREFIX/php/logs/php-fpm-$v.log"
        echo "daemonize = yes"
        echo "[lamppost-$v]"
        echo "listen = $(phpv_sock "$v")"
        echo "listen.mode = 0600"
        # workers only while there are requests: an unused version costs one idle process
        echo "pm = ondemand"
        echo "pm.max_children = 10"
        echo "pm.process_idle_timeout = 60s"
        echo "catch_workers_output = yes"
        phpv_older "$v" 7.3 || echo "decorate_workers_output = no"
        echo "env[LAMPPOST] = 1"
        echo "env[PATH] = ${TOOL_PATH:-/usr/local/bin:/usr/bin}"
        echo "php_admin_value[error_log] = $PREFIX/php/logs/php_error_log"
        echo "php_admin_flag[log_errors] = on"
        # php.ini says -1 (PHP 7.1 and newer); older versions need a number
        if phpv_older "$v" 7.1; then echo "php_admin_value[serialize_precision] = 17"; fi
    } > "$conf"
}

phpv_start() {  # <version>
    local v=$1
    phpv_pid "$v" >/dev/null && return 0
    rm -f "$PREFIX/tmp/php-fpm-$v.pid" "$(phpv_sock "$v")"
    phpv_write_conf "$v"
    "$(phpv_fpm_bin "$v")" --fpm-config "$(phpv_conf "$v")" -c "$PREFIX/php/php.ini" || {
        echo "  PHP $v did not start - see $PREFIX/php/logs/php-fpm-$v.log" >&2
        return 1
    }
}

phpv_stop() {  # <version>
    local v=$1 pid
    if pid=$(phpv_pid "$v"); then
        kill -QUIT "$pid"
        for _ in $(seq 1 25); do pid_alive "$pid" || break; sleep 0.2; done
    fi
    rm -f "$PREFIX/tmp/php-fpm-$v.pid" "$(phpv_sock "$v")"
}

phpv_start_used() {  # with Apache: every version something is set to
    local v rc=0
    for v in $(phpv_used); do phpv_start "$v" || rc=1; done
    return $rc
}

phpv_stop_all() {  # with Apache
    local f v
    for f in "$PREFIX"/tmp/php-fpm-*.pid; do
        [ -e "$f" ] || continue
        v=${f##*/php-fpm-}; v=${v%.pid}
        phpv_valid "$v" && phpv_stop "$v"
    done
}

# --- Apache ---------------------------------------------------------------------
phpv_handler() {  # <version|distribution>: the SetHandler line for it
    if [ "$1" = distribution ]; then
        echo "SetHandler \"proxy:unix:$PREFIX/tmp/php-fpm.sock|fcgi://localhost\""
    else
        echo "SetHandler \"proxy:unix:$(phpv_sock "$1")|fcgi://lamppost-php-$1\""
    fi
}

phpv_directory() {  # <folder below htdocs, or ""> <version|distribution>
    echo "<Directory \"$PREFIX/htdocs${1:+/$1}\">"
    echo "    <FilesMatch \"\\.(php|phar)\$\">"
    echo "        $(phpv_handler "$2")"
    echo "    </FilesMatch>"
    echo "</Directory>"
}

# Writes httpd-php-versions.conf and makes httpd.conf load it. A folder whose
# version is not installed (any more) falls back to the default.
phpv_generate() {
    local v folder tmp
    phpv_load
    mkdir -p "$(dirname "$PHPV_APACHE")"
    tmp=$(mktemp "$PHPV_APACHE.XXXXXX") || return 1
    {
        echo "# PHP versions per folder - generated by \"lamppost php\" from"
        echo "# $PHPV_STATE. Do not edit: it is rewritten."
        echo "# Everything not named here runs with the distribution's PHP (httpd.conf)."
        for v in $(phpv_used); do
            echo
            echo "<Proxy \"fcgi://lamppost-php-$v\" enablereuse=on max=10>"
            echo "</Proxy>"
        done
        if [ "$DEFAULT" != distribution ] && phpv_installed "$DEFAULT"; then
            echo
            echo "# the default for everything in htdocs"
            phpv_directory "" "$DEFAULT"
            echo
            echo "# LAMPPost's own pages always run with the distribution's PHP"
            for folder in $PHPV_OWN_FOLDERS; do phpv_directory "$folder" distribution; done
        fi
        for folder in $(printf '%s\n' "${!FOLDERS[@]}" | sort); do
            [ "${FOLDERS[$folder]}" = distribution ] || phpv_installed "${FOLDERS[$folder]}" || continue
            echo
            phpv_directory "$folder" "${FOLDERS[$folder]}"
        done
    } > "$tmp" && mv -f "$tmp" "$PHPV_APACHE" || return 1
    if ! grep -q "httpd-php-versions.conf" "$PREFIX/apache/conf/httpd.conf"; then
        printf '\n# PHP versions per folder ("lamppost php")\nIncludeOptional conf/extra/httpd-php-versions.conf\n' \
            >> "$PREFIX/apache/conf/httpd.conf"
    fi
}

# After a change: the new configuration, the PHP-FPMs it needs, and Apache
# reloads without dropping requests (when it runs).
phpv_apply() {
    local v
    phpv_generate || return 1
    is_running apache || return 0
    for v in $(phpv_used); do phpv_start "$v" || return 1; done
    if ! "$APACHE_BIN" -f "$PREFIX/apache/conf/httpd.conf" -t >/dev/null 2>&1; then
        echo "lamppost: Apache does not accept its configuration - not reloaded:" >&2
        "$APACHE_BIN" -f "$PREFIX/apache/conf/httpd.conf" -t 2>&1 | sed 's/^/  /' >&2
        return 1
    fi
    "$APACHE_BIN" -f "$PREFIX/apache/conf/httpd.conf" -k graceful || return 1
    # versions nothing is set to any more
    for v in $(phpv_installed_list); do
        phpv_in "$v" "$(phpv_used)" || phpv_stop "$v"
    done
}

# --- the php<version> commands ---------------------------------------------------
phpv_wrapper() {  # <version>: php/bin/php8.3 runs that version with LAMPPost's php.ini
    mkdir -p "$PREFIX/php/bin"
    cat > "$PREFIX/php/bin/php$1" <<EOF
#!/bin/sh
# PHP $1 with LAMPPost's settings - written by "lamppost php add $1".
exec "$(phpv_cli_bin "$1")" -c "$PREFIX/php/php.ini" "\$@"
EOF
    chmod 755 "$PREFIX/php/bin/php$1"
}

# --- commands -------------------------------------------------------------------
phpv_folders_of() {  # <version|distribution>: its folders, comma-separated
    local folder out=()
    for folder in $(printf '%s\n' "${!FOLDERS[@]}" | sort); do
        [ "${FOLDERS[$folder]}" = "$1" ] && out+=("$folder")
    done
    local IFS=,
    echo "${out[*]}"
}

phpv_cmd_list() {
    local v own folders note source
    own=$(phpv_distro)
    phpv_load
    source=$(phpv_source_name) || source=""
    if [ "${1:-}" = --ini ]; then
        echo "[php]"
        echo "distribution = $own"
        echo "default = $DEFAULT"
        echo "source = $source"
        echo "source_added = $(phpv_source_added && echo yes || echo no)"
        echo "installed = $(phpv_installed_list | tr '\n' ' ' | sed 's/ $//')"
        echo "available = $(phpv_offered | tr '\n' ' ' | sed 's/ $//')"
        echo "available_eol = $(for v in $(phpv_offered); do phpv_eol "$v" && printf '%s ' "$v"; done | sed 's/ $//')"
        echo "distribution_folders = $(phpv_folders_of distribution)"
        # the folders of htdocs a version can be chosen for
        echo "htdocs = $(cd "$PREFIX/htdocs" 2>/dev/null && for v in */; do v=${v%/}
            phpv_valid_folder "$v" && ! phpv_in "$v" "$PHPV_OWN_FOLDERS" && printf '%s ' "$v"; done | sed 's/ $//')"
        for v in $(phpv_installed_list); do
            echo
            echo "[version:$v]"
            echo "version = $v"
            echo "running = $(phpv_pid "$v" >/dev/null && echo yes || echo no)"
            echo "eol = $(phpv_eol "$v" && echo yes || echo no)"
            echo "folders = $(phpv_folders_of "$v")"
            echo "command = $PREFIX/php/bin/php$v"
        done
        echo
        echo "[folders]"
        for v in $(printf '%s\n' "${!FOLDERS[@]}" | sort); do echo "$v = ${FOLDERS[$v]}"; done
        return 0
    fi
    printf '%-6s %-14s %s\n' "PHP" "" "Used by"
    note="everything else"
    [ "$DEFAULT" = distribution ] || note="LAMPPost's own pages"
    folders=$(phpv_folders_of distribution)
    printf '%-6s %-14s %s\n' "$own" "distribution" "$note${folders:+, $folders}"
    for v in $(phpv_installed_list); do
        folders=$(phpv_folders_of "$v")
        [ "$DEFAULT" = "$v" ] && folders="everything else${folders:+, $folders}"
        note=""
        phpv_eol "$v" && note="  (no security fixes from php.net any more)"
        printf '%-6s %-14s %s%s\n' "$v" "added" "${folders:--}" "$note"
    done
    if [ -n "$source" ]; then
        echo
        echo "Can be added: $(phpv_offered | tr '\n' ' ')"
        echo "  lamppost php add <version>   from $source"
    fi
}

phpv_cmd_add() {
    local v=${1:-} yes=0 source answer
    [ "${2:-}" = --yes ] && yes=1
    phpv_valid "$v" || { echo "lamppost: '$v' is not a PHP version (for example: 8.3)" >&2; return 2; }
    [ "$v" != "$(phpv_distro)" ] || { echo "PHP $v is your distribution's PHP - it is there already."; return 0; }
    if phpv_installed "$v"; then
        phpv_wrapper "$v"
        echo "PHP $v is installed already."
        return 0
    fi
    source=$(phpv_source_name) || {
        echo "lamppost: more PHP versions are available on Fedora, Debian, Ubuntu and macOS only" >&2; return 1; }
    phpv_in "$v" "$(phpv_offered)" || {
        echo "lamppost: PHP $v is not offered for this system (see: lamppost php list)" >&2; return 2; }
    if ! phpv_source_added; then
        echo "PHP $v is not in your distribution. It comes from $source,"
        echo "a package source that is not part of your distribution. LAMPPost adds it"
        echo "limited to PHP packages that install next to your distribution's PHP; it"
        echo "cannot replace other packages. \"lamppost php remove\" of the last added"
        echo "version takes the source away again."
        if [ $yes -eq 0 ]; then
            [ -t 0 ] || { echo "lamppost: run it with --yes to confirm" >&2; return 2; }
            read -r -p "Add this package source and install PHP $v? [y/N] " answer
            case "$answer" in y|Y|yes|Yes) ;; *) echo "Nothing changed."; return 1 ;; esac
        fi
    fi
    phpv_eol "$v" && echo "Note: php.net no longer fixes security problems in PHP $v."
    if [ "$LAMPPOST_FAMILY" = brew ]; then
        echo "Installing PHP $v with Homebrew (php@$v)"
        "$BREW_BIN" install "php@$v" && [ -x "$(phpv_fpm_bin "$v")" ] || {
            echo "lamppost: PHP $v was not installed - Homebrew may not offer php@$v any more" >&2; return 1; }
    else
        echo "Installing PHP $v (asks for your password)"
        pkexec "$PREFIX/lamppost" __root-php add "$v" || {
            echo "lamppost: PHP $v was not installed" >&2; return 1; }
    fi
    phpv_wrapper "$v"
    echo "PHP $v is ready:"
    echo "  lamppost php use $v --folder <folder in htdocs>   one website"
    echo "  lamppost php default $v                           everything in htdocs"
    echo "  $PREFIX/php/bin/php$v                    in a terminal"
}

phpv_cmd_remove() {
    local v=${1:-} force=0 folder
    [ "${2:-}" = --force ] && force=1
    phpv_valid "$v" || { echo "lamppost: '$v' is not a PHP version" >&2; return 2; }
    phpv_installed "$v" || { echo "lamppost: PHP $v was not added (see: lamppost php list)" >&2; return 2; }
    phpv_load
    if [ "$DEFAULT" = "$v" ] || [ -n "$(phpv_folders_of "$v")" ]; then
        if [ $force -eq 0 ]; then
            echo "lamppost: PHP $v is in use ($( [ "$DEFAULT" = "$v" ] && echo "default; ")$(phpv_folders_of "$v"))." >&2
            echo "  Choose another version first, or use --force: those go back to the default." >&2
            return 1
        fi
        [ "$DEFAULT" = "$v" ] && DEFAULT=distribution
        for folder in "${!FOLDERS[@]}"; do [ "${FOLDERS[$folder]}" = "$v" ] && unset "FOLDERS[$folder]"; done
        phpv_save || return 1
    fi
    phpv_apply
    phpv_stop "$v"
    if [ "$LAMPPOST_FAMILY" = brew ]; then
        echo "Removing PHP $v (brew uninstall php@$v)"
        "$BREW_BIN" uninstall "php@$v" || { echo "lamppost: PHP $v was not removed" >&2; return 1; }
    else
        echo "Removing PHP $v (asks for your password)"
        pkexec "$PREFIX/lamppost" __root-php remove "$v" || {
            echo "lamppost: PHP $v was not removed" >&2; return 1; }
    fi
    rm -f "$PREFIX/php/bin/php$v"
    rm -rf "$PREFIX/php/versions/$v"
    [ "$LAMPPOST_FAMILY" = brew ] || phpv_source_added ||
        echo "No added version is left: the extra package source is gone too."
    echo "PHP $v removed"
}

phpv_wanted() {  # <version|distribution>: a version that can be chosen
    [ "${1:-}" = distribution ] && return 0
    [ "${1:-}" = "$(phpv_distro)" ] && return 0
    phpv_valid "${1:-}" || { echo "lamppost: '${1:-}' is not a PHP version" >&2; return 2; }
    phpv_installed "$1" || { echo "lamppost: PHP $1 is not installed - first: lamppost php add $1" >&2; return 1; }
}

phpv_cmd_use() {  # <version|distribution> --folder <folder>
    local v=${1:-} folder=""
    [ "${2:-}" = --folder ] && folder=${3:-}
    folder=${folder%/}
    [ -n "$folder" ] || { echo "Usage: lamppost php use <version|distribution> --folder <folder in htdocs>" >&2; return 2; }
    phpv_wanted "$v" || return $?
    phpv_valid_folder "$folder" || { echo "lamppost: '$folder' is not a folder name LAMPPost can use (letters, digits, . _ -)" >&2; return 2; }
    [ -d "$PREFIX/htdocs/$folder" ] || { echo "lamppost: there is no folder $PREFIX/htdocs/$folder" >&2; return 2; }
    if phpv_in "${folder%%/*}" "$PHPV_OWN_FOLDERS"; then
        echo "lamppost: $folder is one of LAMPPost's own pages - they always use the distribution's PHP" >&2; return 2
    fi
    phpv_load
    [ "$v" = "$(phpv_distro)" ] && v=distribution
    if [ "$v" = "$DEFAULT" ]; then
        unset "FOLDERS[$folder]"     # the default needs no entry
    else
        FOLDERS[$folder]=$v
    fi
    phpv_save && phpv_apply || return 1
    [ "$v" = distribution ] && v="$(phpv_distro) (distribution)"
    echo "http://localhost/$folder/ now runs with PHP $v"
}

phpv_cmd_default() {  # <version|distribution>
    local v=${1:-} folder
    phpv_wanted "$v" || return $?
    phpv_load
    [ "$v" = "$(phpv_distro)" ] && v=distribution
    DEFAULT=$v
    # folders that named the new default need no entry of their own
    for folder in "${!FOLDERS[@]}"; do [ "${FOLDERS[$folder]}" = "$v" ] && unset "FOLDERS[$folder]"; done
    phpv_save && phpv_apply || return 1
    [ "$v" = distribution ] && v="$(phpv_distro) (distribution)"
    echo "Everything in htdocs without its own choice now runs with PHP $v"
}

phpv_cli() {  # lamppost php <command> ...
    local cmd=${1:-list}
    shift || true
    case "$cmd" in
        list)    phpv_cmd_list "$@" ;;
        add)     phpv_cmd_add "$@" ;;
        remove)  phpv_cmd_remove "$@" ;;
        use)     phpv_cmd_use "$@" ;;
        default) phpv_cmd_default "$@" ;;
        *)
            cat >&2 <<EOF
lamppost php - more PHP versions next to your distribution's (or Homebrew's)

  lamppost php list                              installed versions and what uses them
  lamppost php add <version>                     install one (8.3, 7.4 ...; asks first)
  lamppost php remove <version> [--force]
  lamppost php use <version> --folder <folder>   one folder of htdocs
  lamppost php use distribution --folder <folder>
  lamppost php default <version|distribution>    everything else in htdocs
EOF
            return 2 ;;
    esac
}
