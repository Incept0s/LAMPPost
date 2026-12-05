#!/bin/bash
#
# lamppost-node without the network, in a throw-away prefix: usage and
# checks, apps added, started (a Python web server stands in for Vite),
# listed, stopped and removed, the Vite/Node.js version check, "new" and
# "install" with stand-ins for node and npm, and the Node.js versions
# (default, per app, removing).
#
#   tests/node.sh
#
# Needs python3. Runs the lamppost-node built in tools/ (or
# LAMPPOST_TOOLS=<folder>).
set -euo pipefail

if [ "$(id -u)" -eq 0 ]; then
    # LAMPPost never runs as root; in a container (CI) the test goes on as "nobody"
    command -v setpriv >/dev/null || { echo "tests/node.sh: run this as a normal user (or install util-linux for setpriv)" >&2; exit 1; }
    exec setpriv --reuid=65534 --regid=65534 --clear-groups -- "$0" "$@"
fi

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TOOLS=${LAMPPOST_TOOLS:-$ROOT/tools/target/release}
# physical path: macOS's temp dir sits behind the /var -> /private/var symlink
T=$(cd "$(mktemp -d)" && pwd -P)
PREFIX=$T/prefix
APPS=$PREFIX/apps
NODES=$PREFIX/node
PASSED=0
cleanup() {
    "$PREFIX/addons/node/bin/lamppost-node" stop >/dev/null 2>&1 || true
    rm -rf "$T"
}
trap cleanup EXIT

ok() { PASSED=$((PASSED + 1)); echo "  ok    $1"; }
fail() { echo "  FAIL  $1" >&2; exit 1; }
is() {  # <description> <got> <expected>
    if [ "$2" = "$3" ]; then ok "$1"; else fail "$1: got '$2', expected '$3'"; fi
}
matches() {  # <description> <got> <extended regular expression>
    if [[ "$2" =~ $3 ]]; then ok "$1"; else fail "$1: got '$2', expected /$3/"; fi
}
run() {  # <arguments...>: OUT, ERR and RC of one "lamppost app" run
    set +e
    OUT=$("$PREFIX/addons/node/bin/lamppost-node" "$@" </dev/null 2>"$T/stderr")
    RC=$?
    set -e
    ERR=$(cat "$T/stderr")
}
listening() {  # the TCP ports something listens on (macOS has netstat, not ss)
    if [ "$(uname -s)" = Darwin ]; then netstat -an -p tcp | awk '$NF == "LISTEN" { n = split($4, a, "."); print a[n] }'
    else ss -Htln | awk '{ n = split($4, a, ":"); print a[n] }'; fi | sort -un
}
mode() { stat -c %a "$@" 2>/dev/null || stat -f %Lp "$@"; }  # permissions as 600 (GNU, then BSD stat)
next_port() {  # <from> <taken...>
    local port=$1 taken
    shift
    taken=" $* 21 25 80 443 3306 8005 8080 $(listening | tr '\n' ' ') "
    while [[ "$taken" == *" $port "* ]]; do port=$((port + 1)); done
    echo "$port"
}
fake_node() {  # <version>: an installed nodejs.org build, with node and npm stand-ins
    mkdir -p "$NODES/v$1/bin"
    cat > "$NODES/v$1/bin/node" <<'EOF'
#!/bin/sh
# stand-in for node: its version is its folder's name; for the project check
# (node -e <script> <project>) it prints what .fake-vite in the project says
case "$1" in
    --version) basename "$(dirname "$(dirname "$0")")" ;;
    -e) [ -f "$3/.fake-vite" ] && cat "$3/.fake-vite"; true ;;
esac
EOF
    cat > "$NODES/v$1/bin/npm" <<'EOF'
#!/bin/sh
# stand-in for npm: records how it was run, does a little of what npm does
{ echo "npm $* (in $(pwd))"; env | grep -E '^(NO_COLOR|FORCE_COLOR|npm_config_(color|fund|audit|update_notifier))=' | sort
  echo "PATH starts with $(echo "$PATH" | cut -d: -f1)"; } >> "$NPM_LOG"
[ -z "${FAKE_NPM_FAIL:-}" ] || { echo "npm error code E404"; echo "npm error 404 Not Found"; exit 1; }
case "$1" in
    --version) echo 10.9.2 ;;
    create) mkdir -p "$4" && printf '{ "name": "%s", "devDependencies": { "vite": "^7.1.0" } }\n' "$4" > "$4/package.json"
            echo "Scaffolding project in $PWD/$4..."; echo; echo "Done. Now run:"; echo "  cd $4" ;;
    install) mkdir -p node_modules; echo; echo "added 31 packages, and audited 32 packages in 3s"; echo "found 0 vulnerabilities" ;;
esac
EOF
    chmod 755 "$NODES/v$1/bin/node" "$NODES/v$1/bin/npm"
}

mkdir -p "$PREFIX/addons"
cp -r "$ROOT/addons/node" "$PREFIX/addons/node"
[ -x "$TOOLS/lamppost-node" ] || { echo "tests/node.sh: $TOOLS/lamppost-node is missing - run: cd tools && cargo build --release" >&2; exit 1; }
mkdir -p "$PREFIX/addons/node/bin" && cp "$TOOLS/lamppost-node" "$PREFIX/addons/node/bin/"
eval "$(bash -c '. "$1/distro.sh"; echo "FAMILY=$LAMPPOST_FAMILY DNODE=$NODE_BIN"' _ "$ROOT/src")"
case "$FAMILY" in brew) HINT="brew install node" ;; deb) HINT="sudo apt install nodejs npm" ;; *) HINT="sudo dnf install nodejs npm" ;; esac
export NPM_LOG=$T/npm.log
E=''   # an empty value at the end of an expected line

USAGE='LAMPPost apps (the lamppost-node addon): Vite and other npm dev servers,
run as "lamppost app"

  lamppost app list                           all apps in a table
  lamppost app new <name> --template <t> [--in <folder>] [--port N] [--node <id>] [--autostart]
                                              a new Vite project, installed and added
  lamppost app add <name> --path <dir> [--port N] [--command "..."] [--node <id>] [--autostart]
  lamppost app start|stop|restart [name...]   no name: every app
  lamppost app status [name]                  state as INI, for scripts
  lamppost app logs <name>                    follow its output (Ctrl+C ends)
  lamppost app install <name> [--dev] [package...]
                                              npm install in the app'"'"'s project
  lamppost app remove <name>                  unregister; the project is not touched

  lamppost app nodes [--installed]            Node.js versions: installed, available (INI)
  lamppost app node-install <distro-24|26|v26.1.0>  from the distribution (Homebrew) or nodejs.org
  lamppost app node-remove <v26.1.0>          a nodejs.org version no app uses
  lamppost app default-node [<id>]            show or change the default Node.js
  lamppost app use-node <name> <id|default>   one app'"'"'s Node.js ("default": follow it)
  lamppost app node                           the default Node.js and its npm (INI)

Each app is registered in /opt/lamppost/apps/<name>/ and runs as your user
on 127.0.0.1, from its own project folder.'

echo "Usage and checks"
run
is "no command: usage, exit code 2" "$RC:$OUT" "2:$USAGE"
run list extra
is "list takes nothing" "$RC" 2
run list
is "list: how to begin" "$RC:$OUT" "0:No apps. Create one with: lamppost app new <name> --template react
or add an existing project with: lamppost app add <name> --path <project folder>"
run add web
is "add: no path" "$RC:$OUT" "2:$USAGE"
run add Web --path /tmp
is "add: invalid name" "$RC:$ERR" "2:lamppost app: invalid name 'Web': 2-31 characters, a-z, 0-9 and '-', starting with a letter"
run add web --path "$T/nothere"
is "add: not a folder" "$RC:$ERR" "1:lamppost app: $T/nothere is not a folder"
mkdir -p "$T/plain"
run add web --path "$T/plain"
is "add: not an npm project" "$RC:$ERR" "1:lamppost app: $T/plain has no package.json - not an npm project (or give --command)"
run add web --path "$T/plain" --bogus
is "add: unknown option" "$RC:$ERR" "2:lamppost app: unknown option --bogus"
run add web --path "$T/plain" --command x --node v99.0.0
is "add: a Node.js that is not installed" "$RC:$ERR" "1:lamppost app: Node.js v99.0.0 is not installed (see: lamppost app nodes)"
run add web --path "$T/plain" --command x --port 80
is "add: a reserved port" "$RC:$ERR" "1:lamppost app: port 80 cannot be used: reserved for LAMPPost's own modules"
run new web --template angular
is "new: unknown template" "$RC:$ERR" "2:lamppost app: unknown template 'angular' (templates: react react-ts react-swc react-swc-ts vue vue-ts svelte svelte-ts preact preact-ts solid solid-ts lit lit-ts vanilla vanilla-ts)"
run start nothere
is "start: an unknown app" "$RC:$ERR" "2:lamppost app: no app 'nothere' (see: lamppost app list)"
[ -e "$APPS/web" ] && fail "nothing was added"; ok "nothing was added"

echo "Node.js versions"
fake_node 22.12.0
fake_node 20.18.0
run nodes --installed
expected_nodes=""
if [ -x "$DNODE" ]; then
    expected_nodes="[distribution]
id = distribution
version = $("$DNODE" --version | tr -d v)
source = distribution
path = $DNODE
apps = 0
default = yes

"
fi
is "nodes --installed" "$RC:$OUT" "0:${expected_nodes}[v20.18.0]
id = v20.18.0
version = 20.18.0
source = nodejs.org
path = $NODES/v20.18.0/bin/node
apps = 0
default = no

[v22.12.0]
id = v22.12.0
version = 22.12.0
source = nodejs.org
path = $NODES/v22.12.0/bin/node
apps = 0
default = no"
run default-node v99.1.0
is "default-node: not installed" "$RC:$ERR" "1:lamppost app: Node.js v99.1.0 is not installed (see: lamppost app nodes)"
run default-node v22.12.0
is "default-node: set" "$RC:$OUT" "0:The default Node.js is now 22.12.0 (v22.12.0). Apps without their own choice use it from their next start."
is "default.ini" "$(cat "$NODES/default.ini")" "[node]
default = v22.12.0"
run default-node
is "default-node: show" "$RC:$OUT" "0:v22.12.0 (22.12.0)"
PORT0=$(next_port 5173)
run node
is "node" "$RC:$OUT" "0:[node]
id = v22.12.0
path = $NODES/v22.12.0/bin/node
version = 22.12.0
npm = $NODES/v22.12.0/bin/npm
npm_version = 10.9.2
install = $HINT
next_port = $PORT0"
run node-install v22.12.0
is "node-install: there already" "$RC:$OUT" "0:Node.js 22.12.0 is installed already: v22.12.0"
run node-install 1.2.x
is "node-install: not a version" "$RC:$ERR" "2:lamppost app: not a Node.js version: 1.2.x"
run node-install latest
is "node-install: usage" "$RC" 2
run node-remove distro-24
is "node-remove: the distribution's" "$RC:$ERR" "1:lamppost app: distro-24 belongs to $([ "$FAMILY" = brew ] && echo "Homebrew - remove it with: brew uninstall node@24" || echo "your distribution - remove it with: sudo dnf remove nodejs24 nodejs24-npm")"
run node-remove v22.12.0
is "node-remove: the default" "$RC:$ERR" "1:lamppost app: Node.js v22.12.0 is the default - make another version the default first"

echo "An app"
mkdir -p "$T/site"
APP_CMD='python3 -m http.server $PORT --bind 127.0.0.1'
run add site --path "$T/site/" --command "$APP_CMD" --autostart
is "add with --command" "$RC:$OUT" "0:Added site: $T/site on http://127.0.0.1:$PORT0/"
matches "instance.ini" "$(cat "$APPS/site/instance.ini")" "^\[instance\]
engine = npm
kind = process
path = $T/site
port = $PORT0
command = python3 -m http.server \\\$PORT --bind 127.0.0.1
node = ${E}
autostart = yes
created = [0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:]{8}[+-][0-9:]{5}\$"
is "only yours" "$(mode "$APPS/site" "$APPS/site/instance.ini" | tr '\n' ' ')" "700 600 "
mkdir -p "$T/vite"
printf '{ "name": "vite-app", "devDependencies": { "vite": "^7.1.0" } }\n' > "$T/vite/package.json"
PORT1=$(next_port 5173 "$PORT0")
run add vite --path "$T/vite"
is "add a Vite project" "$RC:$OUT" "0:Added vite: $T/vite on http://127.0.0.1:$PORT1/
Install its packages before the first start: cd $T/vite && npm install"
is "its engine and default command" "$(sed -n 's/^engine = //p;s/^command = //p' "$APPS/vite/instance.ini" | tr '\n' '|')" \
    'vite|npm run dev -- --host 127.0.0.1 --port $PORT --strictPort|'
run add vite --path "$T/vite"
is "add: the name is taken" "$RC:$ERR" "1:lamppost app: an app named 'vite' already exists"
run add other --path "$T/vite" --port "$PORT1"
is "add: the port of another app" "$RC:$ERR" "1:lamppost app: port $PORT1 cannot be used: already assigned to instance 'vite'"
run list
is "list" "$RC:$OUT" "0:$(printf '%-20s %-6s %-8s %-9s %s\n' NAME PORT STATE AUTOSTART PATH site "$PORT0" stopped yes "$T/site" vite "$PORT1" stopped no "$T/vite")"
run start site
is "start" "$RC:$OUT" "0:Starting site (port $PORT0)...
site: http://127.0.0.1:$PORT0/"
is "it serves" "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT0/")" 200
PID=$(head -n1 "$APPS/site/run/app.pid")
run status site
is "status" "$RC:$OUT" "0:[site]
engine = npm
path = $T/site
port = $PORT0
state = running
pid = $PID
autostart = yes
url = http://127.0.0.1:$PORT0/"
# a new session's leader also leads its own process group; macOS's ps shows no session id
if [ "$(uname -s)" = Darwin ]; then LEADER=pgid; else LEADER=sid; fi
is "in a session of its own" "$(ps -o "$LEADER=" -p "$PID" | tr -d ' ')" "$PID"
matches "its log: when and what" "$(head -n2 "$APPS/site/logs/app.log")" "^
--- [0-9]{4}-[0-9]{2}-[0-9]{2} [0-9:]{8}: python3 -m http.server \\\$PORT --bind 127.0.0.1\$"
run start site
is "start again" "$RC:$OUT" "0:site is already running"
run start vite
is "start: packages not installed" "$RC:$OUT:$ERR" "1:Starting vite (port $PORT1)...:lamppost app: vite: its packages are not installed yet. Run: cd $T/vite && npm install"
mkdir -p "$T/vite/node_modules"
echo "7.1.3 ^20.19.0 || >=22.12.0" > "$T/vite/.fake-vite"
run use-node vite v20.18.0
is "use-node" "$RC:$OUT" "0:vite runs with Node.js 20.18.0 (v20.18.0)"
run start vite
is "start: Node.js too old for Vite" "$RC:$ERR" "1:lamppost app: vite: Vite 7.1.3 needs Node.js ^20.19.0 || >=22.12.0, but $NODES/v20.18.0/bin/node is 20.18.0.
lamppost app: Choose a newer Node.js for it: Apps tab, its menu, Node.js version - or: lamppost app use-node vite <version>"
echo "5" > "$T/vite/.fake-vite"
run use-node vite default
is "use-node default" "$RC:$OUT" "0:vite follows the default Node.js (22.12.0, v22.12.0)"
is "its node is empty again" "$(sed -n 's/^node = //p' "$APPS/vite/instance.ini")" ""
python3 -c 'import socket, sys, time; s = socket.socket(); s.bind(("127.0.0.1", int(sys.argv[1]))); s.listen(); time.sleep(60)' "$PORT1" &
BLOCKER=$!
for _ in $(seq 1 50); do listening | grep -qx "$PORT1" && break; sleep 0.1; done
run start vite
is "start: port in use" "$RC:$ERR" "1:lamppost app: vite: port $PORT1 is already in use by another program"
kill $BLOCKER; wait $BLOCKER 2>/dev/null || true
mv "$T/vite" "$T/vite-moved"
run start vite
is "start: the project folder is gone" "$RC:$ERR" "1:lamppost app: vite: the project folder $T/vite does not exist"
mv "$T/vite-moved" "$T/vite"
run node-remove v20.18.0
is "node-remove: no app uses it" "$RC:$OUT" "0:Removed Node.js v20.18.0"
run stop
is "stop: what runs" "$RC:$OUT" "0:Stopping site..."
for _ in $(seq 1 20); do listening | grep -qx "$PORT0" || break; sleep 0.1; done
listening | grep -qx "$PORT0" && fail "the port is free again"; ok "the port is free again"
[ -e "$APPS/site/run/app.pid" ] && fail "app.pid is removed"; ok "app.pid is removed"

echo "Packages and new projects"
run install vite 'evil; rm -rf /'
is "install: not a package name" "$RC:$ERR" "2:lamppost app: 'evil; rm -rf /' is not a package name (examples: react-router, @tanstack/react-query, vite@7)"
run install vite --dev ../x
is "install: no paths" "$RC" 2
: > "$NPM_LOG"
run install vite left-pad @tanstack/react-query@5
is "install packages" "$RC:$OUT" "0:Adding left-pad @tanstack/react-query@5 to vite...
added 31 packages, and audited 32 packages in 3s
Done: left-pad @tanstack/react-query@5 installed in $T/vite"
is "npm ran in the project, plainly, with the app's Node.js first on PATH" "$(cat "$NPM_LOG")" "npm install -- left-pad @tanstack/react-query@5 (in $T/vite)
FORCE_COLOR=0
NO_COLOR=1
npm_config_audit=false
npm_config_color=false
npm_config_fund=false
npm_config_update_notifier=false
PATH starts with $NODES/v22.12.0/bin"
: > "$NPM_LOG"
run install vite -D vitest
is "install --dev" "$RC:$(head -n1 "$NPM_LOG")" "0:npm install --save-dev -- vitest (in $T/vite)"
run install vite
is "install the package.json's" "$(head -n1 <<< "$OUT") | $(tail -n1 <<< "$OUT")" "Installing the packages of vite... | Done: the packages in package.json installed in $T/vite"
FAKE_NPM_FAIL=1 run install vite
is "install: npm fails" "$RC:$ERR" "1:npm error code E404
npm error 404 Not Found
lamppost app: npm install failed in $T/vite"
run install site
is "install: no package.json" "$RC:$ERR" "1:lamppost app: $T/site has no package.json"
mkdir -p "$T/projects"
PORT2=$(next_port 5173 "$PORT0" "$PORT1")
run new shop --template react-ts --in "$T/projects"
is "new" "$RC:$OUT" "0:Creating $T/projects/shop from the Vite template 'react-ts' (downloads from the npm registry)...
Installing its packages...
added 31 packages, and audited 32 packages in 3s
Added shop: $T/projects/shop on http://127.0.0.1:$PORT2/"
is "new: npm create" "$(grep '^npm create' "$NPM_LOG")" "npm create -y vite@latest shop -- --template react-ts --no-interactive (in $T/projects)"
is "new: added as a Vite app that follows the default Node.js" "$(sed -n 's/^engine = //p;s/^node = //p' "$APPS/shop/instance.ini" | tr '\n' '|')" "vite||"
run new shop --template react --in "$T/projects"
is "new: the name is taken" "$RC:$ERR" "1:lamppost app: an app named 'shop' already exists"
run new shop2 --template vue --in "$T/projects" --port 80
is "new: checks the port first" "$RC:$ERR" "1:lamppost app: port 80 cannot be used: reserved for LAMPPost's own modules"
mkdir -p "$T/projects/taken"
run new taken --template vue --in "$T/projects"
is "new: never overwrites a folder" "$RC:$ERR" "1:lamppost app: $T/projects/taken exists already - LAMPPost does not overwrite folders"

echo "Logs and removing"
run logs nothere
is "logs: an unknown app" "$RC" 2
run logs shop
is "logs: nothing yet" "$RC:$OUT" "0:shop has not written any output yet"
run remove site
matches "remove" "$RC:$OUT" "^0:Removed site\. The project folder $T/site was not touched; its settings and logs are in $APPS/\.trash/site-[0-9]{8}-[0-9]{6}\.\$"
[ -d "$T/site" ] || fail "the project is still there"; ok "the project is still there"
run list
is "list: what is left" "$(awk 'NR > 1 { print $1 }' <<< "$OUT" | tr '\n' ' ')" "shop vite "
leftovers=$(find "$PREFIX" -name 'instance.ini.*' -o -name '.download.*')
is "no temporary files are left" "$leftovers" ""

echo "node: all $PASSED checks passed"
