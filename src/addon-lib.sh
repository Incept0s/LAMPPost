#!/bin/bash
# Shared by LAMPPost's addons (lamppost-db and lamppost-node). Sourced, not run.
#
# An instance is one folder, <root>/<name>/, and its instance.ini is the single
# source of truth for it. The caller sets PREFIX, ROOT (the folder that holds
# its instances) and PROG (the name used in messages).
#
# instance.ini is a plain INI file with one [instance] section, "key = value"
# lines and lower-case keys - the format the control panel's ini.rs reads.

# Ports of LAMPPost's own modules: never handed out to an instance
LP_RESERVED_PORTS=(21 25 80 443 3306 8005 8080)

lp_err() { echo "$PROG: $*" >&2; }

lp_install_hint() {  # <package...>: the command that installs them here
    case "$LAMPPOST_FAMILY" in
        brew) echo "brew install $*" ;;
        deb)  echo "sudo apt install $*" ;;
        *)    echo "sudo dnf install $*" ;;
    esac
}

# Instance names: lower case, start with a letter, 2 to 31 characters. They
# become folder names, container names and host names, so nothing else.
lp_valid_name() { [[ "${1:-}" =~ ^[a-z][a-z0-9-]{1,30}$ ]]; }

# --- instance.ini -------------------------------------------------------------
ini_get() {  # <file> <key>: the value, or nothing
    [ -f "$1" ] || return 0
    K=$2 awk '
        { line = $0; sub(/^[ \t]+/, "", line) }
        index(line, ENVIRON["K"]) == 1 {
            rest = substr(line, length(ENVIRON["K"]) + 1)
            if (rest ~ /^[ \t]*=/) {
                sub(/^[ \t]*=[ \t]*/, "", rest); sub(/[ \t\r]+$/, "", rest)
                print rest; exit
            }
        }' "$1"
}

ini_set() {  # <file> <key> <value>: replaces the key or appends it
    local file=$1 tmp
    [ -f "$file" ] || printf '[instance]\n' > "$file" || return 1
    tmp=$(mktemp "$file.XXXXXX") || return 1
    K=$2 V=$3 awk '
        { line = $0; sub(/^[ \t]+/, "", line) }
        !done && index(line, ENVIRON["K"]) == 1 && substr(line, length(ENVIRON["K"]) + 1) ~ /^[ \t]*=/ {
            print ENVIRON["K"] " = " ENVIRON["V"]; done = 1; next
        }
        { print }
        END { if (!done) print ENVIRON["K"] " = " ENVIRON["V"] }' "$file" > "$tmp" || { rm -f "$tmp"; return 1; }
    mv "$tmp" "$file"
}

ini_true() {  # <file> <key>: yes/true/1/on (the panel writes either style)
    case "$(ini_get "$1" "$2" | tr '[:upper:]' '[:lower:]')" in
        yes|true|1|on) return 0 ;;
        *) return 1 ;;
    esac
}

# --- processes ----------------------------------------------------------------
read_pid() { [ -f "$1" ] && head -n1 "$1" | tr -dc '0-9'; }

# A PID file alone can lie (stale file, recycled PID), so the process must
# also carry the instance's own path in its command line - the same check
# the lamppost tool uses for its modules.
pid_is() {  # <pid> <text that must appear in its command line>
    [[ "${1:-}" =~ ^[0-9]+$ ]] || return 1
    proc_cmdline "$1" | grep -qF -- "$2"
}

# --- ports --------------------------------------------------------------------
lp_listening_ports() { listening_ports; }  # every TCP port something listens on right now

# Which instance (of either addon, running or not) has this port in its
# instance.ini? Prints "<name>" and succeeds when one does.
lp_port_owner() {  # <port> [instance to ignore]
    local f
    for f in "$PREFIX"/databases/*/instance.ini "$PREFIX"/apps/*/instance.ini; do
        [ -f "$f" ] || continue
        [ "$(basename "$(dirname "$f")")" = "${2:-}" ] && continue
        if [ "$(ini_get "$f" port)" = "$1" ]; then
            basename "$(dirname "$f")"
            return 0
        fi
    done
    return 1
}

# Can a new instance use this port? Prints the reason when not.
lp_port_usable() {  # <port> [listening ports, one per line]
    local port=$1 listening=${2-} owner
    if ! [[ "$port" =~ ^[0-9]+$ ]] || [ "$port" -lt 1 ] || [ "$port" -gt 65535 ]; then
        echo "not a valid port number"; return 1
    fi
    if printf '%s\n' "${LP_RESERVED_PORTS[@]}" | grep -qx "$port"; then
        echo "reserved for LAMPPost's own modules"; return 1
    fi
    if owner=$(lp_port_owner "$port"); then
        echo "already assigned to instance '$owner'"; return 1
    fi
    [ -n "$listening" ] || listening=$(lp_listening_ports)
    if printf '%s\n' "$listening" | grep -qx "$port"; then
        echo "in use by another program right now"; return 1
    fi
}

lp_assigned_ports() {  # the ports in every instance.ini of both addons
    local files=()
    shopt -s nullglob
    files=("$PREFIX"/databases/*/instance.ini "$PREFIX"/apps/*/instance.ini)
    shopt -u nullglob
    [ ${#files[@]} -gt 0 ] || return 0
    awk '{ sub(/^[ \t]+/, "") } /^port[ \t]*=/ { sub(/^port[ \t]*=[ \t]*/, ""); sub(/[ \t\r]+$/, ""); if ($0 != "") print }' "${files[@]}"
}

lp_next_port() {  # <base port>: the first usable port from there upwards
    local port taken
    # everything that rules a port out, gathered once: ports of other
    # instances, LAMPPost's own and what listens right now
    taken=$({ lp_assigned_ports; printf '%s\n' "${LP_RESERVED_PORTS[@]}"; lp_listening_ports; } | sort -un)
    for (( port = $1; port <= 65535; port++ )); do
        printf '%s\n' "$taken" | grep -qx "$port" || { echo "$port"; return 0; }
    done
    return 1
}

# Server logs are only ever appended to; at start a log over 5 MB moves to
# <log>.1 (replacing the one before), so a long-lived instance stays small.
lp_rotate_log() {  # <log file>
    local size
    [ -f "$1" ] || return 0
    size=$(file_size "$1") || return 0
    [ "$size" -gt $(( 5 * 1024 * 1024 )) ] && mv -f "$1" "$1.1"
    return 0
}

# --- folders ------------------------------------------------------------------
lp_lock() {  # serialises create and remove, so two runs never pick one port
    mkdir -p "$ROOT" || return 1
    exec 9>"$ROOT/.lock" || return 1
    lock_fd 9 30 || { lp_err "another lamppost command is still running"; return 1; }
}

lp_instances() {  # the names of all instances, one per line
    local d
    for d in "$ROOT"/*/; do
        d=$(basename "$d")
        lp_valid_name "$d" && [ -f "$ROOT/$d/instance.ini" ] && echo "$d"
    done
}

# Removing never deletes: the folder moves to <root>/.trash/<name>-<time>.
lp_trash() {  # <name>: prints where it went
    local target
    mkdir -p "$ROOT/.trash" || return 1
    target=$ROOT/.trash/$1-$(date +%Y%m%d-%H%M%S)
    [ -e "$target" ] && target=$target-$$
    mv "$ROOT/$1" "$target" && echo "$target"
}
