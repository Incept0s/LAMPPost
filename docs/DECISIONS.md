# Decisions

A short running log of design decisions, newest last. Read it before starting
a new feature and reuse what is here instead of inventing a second way.

## Scope after 2.0 (2026-10-05)

Accepted: mail inbox, Redis/Valkey engine, linking apps to databases, log
viewer, virtual hosts, project export/import, multiple PHP versions. Built
in the order the user asks for: mail inbox, PHP versions, Valkey, log viewer. Dropped: local HTTPS CA, Apache proxy
for Node apps, one-click WordPress/Laravel.

## Mail inbox (2026-10-05)

1. **One tool reads mail.** `mail/lamppost-mail` (Rust since 2026-11, see
   "Rust servers and readers"; Python before) does all parsing; `lamppost mail ...` and the dashboard page both call it,
   the page with `--json`. No MIME parser in PHP.
2. **Dashboard pages find the prefix from their own path**
   (`dirname(__DIR__, 2)`), so they run in a throw-away prefix for tests.
3. **Dashboard pages call LAMPPost tools without a shell**: `proc_open` with
   an argument array, every argument validated first. Ids are file names
   matched against a fixed pattern, never paths.
4. **Untrusted HTML** is only ever shown in a sandboxed frame from its own
   address, with `Content-Security-Policy: sandbox ...; default-src 'none'`.
   The page itself is built with `textContent` and a nonce-only CSP.
5. **Anything in the dashboard that changes something** is a POST with the
   token from `mail/web-token` (0600), checks `Sec-Fetch-Site`/`Origin`, and
   every dashboard page with private data refuses foreign host names
   (`localhost`, `*.localhost`, `127.0.0.1`, `[::1]` only).
6. **Deleting mail is permanent** (no trash): caught mail is test data.
7. **Polling outside the panel follows Config › Power** by asking a tool:
   `lamppost mail status --json` returns `interval` (5 s, or 20 s when saving
   power). The battery rule is the panel's (`panel/src/power.rs`), repeated
   in `tools/src/power.rs`; `LAMPPOST_POWER=battery|ac` overrides it in both.
   Pages poll only while their tab is visible.
8. **Private by default**: files that can hold secrets are created 0600 in
   0700 folders; an update tightens what an older release left open.
9. **Tests** are shell scripts in `tests/`, run by `make test` and by CI on
   Fedora, Debian and Ubuntu containers. They use a temporary prefix and
   ports above 1024, and switch to `nobody` when started as root.

## More PHP versions (2026-10-05)

The one exception to "distribution packages only", approved by the user.

1. **Strictly opt-in.** Nothing changes until `lamppost php add <version>`;
   it names the source and asks (`--yes` for programs). The distribution's
   PHP is never replaced and stays the default.
2. **One source per distribution, as narrow as it can be.** Fedora: Remi's
   repository through our own repo file with `includepkgs=php[0-9][0-9]*`
   (not remi-release). Debian: packages.sury.org, Ubuntu: ondrej/php PPA,
   pinned at priority 100 with `php-common` at 500 - the distribution's
   php-common Breaks other versions' packages, so that one package has to
   come from the source. Checked in containers: nothing else is taken.
3. **Keys ship with LAMPPost** (`src/php-keys/`, fingerprints in its
   README). A new Remi key (new Fedora releases) means a LAMPPost update.
4. **Root step**: `pkexec lamppost __root-php add|remove|purge-all [version]`;
   the version must match `^(5\.6|7\.[0-4]|[89]\.[0-9])$`, the package list
   is built from it. Same pattern as `__root-install`.
5. **Selection is per folder of htdocs** (`php/versions.ini`, generated
   `apache/conf/extra/httpd-php-versions.conf` with `<Directory>` blocks).
   A virtual host is a folder, so vhosts will reuse this unchanged - do not
   add a per-hostname setting.
6. **LAMPPost's own pages** (htdocs/dashboard, htdocs/adminer) and
   phpMyAdmin always run the distribution's PHP: they are written for it.
7. **One PHP-FPM per version**, started and stopped with Apache, only for
   versions something is set to; `pm = ondemand`. Its config is derived and
   rewritten at every start. All versions share `php/php.ini`.
8. **Offered versions**: 5.6 up to the newest the source has (Fedora: 7.4
   up). End of life is a table in `phpv_eol` - one line per new PHP release.
9. **Clean removal**: removing the last version removes source, keys, pin,
   the packages that came along (recorded in `/var/lib/lamppost-php` on
   Debian/Ubuntu) and puts `php-common` back; `uninstall.sh` calls the same.
10. **Changes apply with `httpd -k graceful`** after a config test, never a
    restart. Reuse `phpv_apply` as the model for generated Apache config.
11. **Tests that need root or a package source** live in `tests/container/`
    and refuse to run outside a container; CI runs them per distribution.
12. **Membership tests in scripts with `pipefail` never use `| grep -q`**
    (grep leaves early, the pipeline counts as failed) - see `phpv_in`.

## Valkey engine (2026-10-05)

1. **Engine key `valkey`**, `redis` accepted as an alias when creating.
   The driver uses `valkey-server`/`valkey-cli`, or `redis-server`/
   `redis-cli` where only those are installed (`VALKEY_SERVER`, `VALKEY_CLI`
   in distro.sh).
2. **No Podman fallback**: Fedora 43, Debian 13 and Ubuntu 24.04 all package
   Valkey, so the "distribution packages" rule holds without one.
3. **Native engines whose server rewrites its process title** must switch
   that off (`set-proc-title no`): instances are recognised by their config
   path in the command line, in lamppost-db and in the panel.
4. **Restore = stop, replace `data/dump.rdb`, start** inside the driver;
   backup is `valkey-cli --rdb` from the running server.

## Log viewer (2026-10-05)

1. **One tool reads logs**: `lamppost-logs` (Rust, `tools/`). `lamppost logs ...`
   runs it, and the panel's viewer starts `lamppost logs <log> -f --levels`
   and only displays its output. Tailing, rotation and truncation handling
   and the level of a line exist once. (The panel reads PID files itself;
   it does not read logs itself.)
2. **`--levels` line format for programs**: `E|W|I`, a tab, the line; `!`,
   a tab and a word for notes about the log (rotated, truncated, waiting,
   created). No JSON: the panel has no JSON parser and does not need one.
3. **Level of a line**: the level the line names itself (`[core:notice]`,
   `[ERROR]`, `WARNING:`) decides; only without one, words are a guess.
   Access log lines go by HTTP status (5xx error, 4xx warning).
4. **Log ids**: a module's name is its main log (`apache`), other files
   `apache-access`, `php` ...; `db:<instance>`, `app:<name>`. The list is
   in `sources()` of lamppost-logs - add new log files there only.
5. **Power**: the rule shared by the tools is `tools/src/power.rs`
   (`saving(prefix)`); lamppost-mail and lamppost-logs both use it. The
   panel keeps its own copy in `panel/src/power.rs` - two places, not three.
6. **Pause and a minimised window stop the tool** (SIGSTOP/SIGCONT), so
   nothing polls while nobody looks; it goes on where it was. The tool ends
   with the dialog, and with the panel (PR_SET_PDEATHSIG).
7. **A long-running helper per open dialog is fine; a program per poll is
   not** - the same line the panel has always drawn.

## macOS port (2026-10-29)

1. **Homebrew is the distribution.** `LAMPPOST_OS=macos`, `LAMPPOST_FAMILY=brew`
   in `distro.sh`; every path comes from `$BREW_PREFIX/opt/<formula>`
   (/opt/homebrew or /usr/local). Formulae that are keg-only (php@8.3,
   mysql@8.4, node@22, openjdk) are what makes side-by-side versions work.
2. **Same layout, same scripts.** `/opt/lamppost` stays the prefix (created
   once with `sudo`; nothing else needs root on macOS). No separate macOS
   scripts: Linux and macOS differ only where a command differs.
3. **What differs between the two lives in the second half of `distro.sh`**:
   `proc_cmdline`, `pid_alive`, `listening_ports`, `port_listening`,
   `DETACH`, `sed_i`, `sha256_of`, `file_size`, `lock_fd`,
   `tomcat_localhost_only`. Scripts never use `/proc`, `ss`, `setsid`,
   `flock`, `stat -c` or GNU `sed -i` directly any more.
4. **`"${DETACH[@]}" program &`, not a function**: a function run with `&`
   is a subshell, so `$!` would not be the server (Tomcat's PID file and an
   app's process group depend on it). macOS has no setsid; Python's
   `os.setsid()` + `execvp` keeps the PID.
5. **Bash 4+ everywhere**: macOS ships 3.2. install.sh re-runs itself with
   Homebrew's bash (installing it first), and rewrites the `#!/bin/bash` and
   `#!/usr/bin/python3` lines of the files it installs (`fix_shebang`).
6. **Listening ports from netstat** on macOS: lsof only sees your own
   processes. The panel adds lsof's names for your own.
7. **pip was the one exception on macOS** (until 2026-11): pyftpdlib and
   aiosmtpd are not in Homebrew, so they went into `/opt/lamppost/python`.
   Gone with the Rust servers; install.sh removes the folder.
8. **The panel**: the binary lives in `~/Applications/LAMPPost.app`
   (ad-hoc signed, quarantine removed by install.sh); `/opt/lamppost/lamppost-control`
   is a two-line script that starts it. The tray is the menu bar icon
   (`tray_macos.rs`, tray-icon on winit's event loop, no Dock icon); its
   menu and logic are shared with the Linux tray (`tray::entries`,
   `TrayLogic`). Process command lines come from sysctl(KERN_PROCARGS2),
   the battery from IOKit - still no program per poll.
9. **MySQL is native on macOS** (`mysql-native.sh`, Homebrew's mysql@8.4):
   the container was only ever there because no distribution packages MySQL
   next to MariaDB. MongoDB stays in Podman.
10. **CI runs the port on a real Mac** (`macos` job): clippy, `make test`, and
    a real `./install.sh` that serves the dashboard and phpMyAdmin.

## Rust servers and readers (2026-11-08)

Asked for by the user: the Python programs rewritten in Rust.

1. **`tools/` is one crate (`lamppost-tools`) with four binaries**:
   `lamppost-ftpd`, `mail-catcher`, `lamppost-mail`, `lamppost-logs`, and a
   small library for what they share (INI files, Config > Power, JSON
   output). A crate of its own, not part of `panel/`: the tests build it
   without the window's dependencies, and its own `Cargo.lock`.
2. **Drop-in**: the same paths in `/opt/lamppost`, options, exit codes,
   output (the JSON is byte for byte what Python's `json.dump` wrote) and log
   line formats - `lamppost`, the panel, `mail.php` and the tests did not
   change behaviour. Checked by diffing old and new output on the same mails.
3. **"Distribution packages only"** stays the rule for what runs a site
   (Apache, PHP, MariaDB, Tomcat). The FTP server and the mail catcher were
   LAMPPost's own scripts on pyftpdlib and aiosmtpd before; now the protocol
   code is LAMPPost's as well, and its fixes come with LAMPPost releases, not
   with `dnf upgrade`. Both listen on 127.0.0.1 by default.
4. **Few crates, no async runtime**: libc, chrono, regex, mail-parser (with
   all charsets). A thread per connection, at most 32 FTP and 64 SMTP
   connections; SIGTERM goes to one thread (`sigwait`) that writes the last
   log line and removes the PID file.
5. **FTP**: RFC 959 plus EPSV/EPRT, REST, SIZE, MDTM, MFMT, MLSD/MLST and
   SITE CHMOD; no TLS. A path is normalised as the client sees it, then the
   real path (symlinks resolved) must lie inside the user's home, or the
   command is refused. Permission letters, the 3 s delay after a failed
   login and the log lines are pyftpdlib's.
6. **Mail catcher**: any AUTH PLAIN/LOGIN is accepted (new), messages up to
   32 MB; everything else as aiosmtpd answered.
7. **Installed like the panel**: packages carry the binaries in
   `share/lamppost/tools/`; `install.sh` takes them from `tools/`,
   `tools/target/release`, or builds them with cargo. Without either, FTP,
   the mail catcher and the two readers are missing and the rest works.
8. **Tests take the binaries from `LAMPPOST_TOOLS`** (default
   `tools/target/release`). CI and `tests/in-containers.sh` build static
   musl binaries once, because Debian's and Ubuntu's Rust is older than the
   code needs. `tests/ftp.sh` (ftplib and curl) is new.

## Rust command line tool (2026-11-11)

Asked for by the user: LAMPPost's bash scripts rewritten in Rust, in phases
(1 `lamppost`, 2 PHP versions, 3 lamppost-db, 4 lamppost-node).
`install.sh` and `uninstall.sh` stay bash: they run before anything is built.

1. **Phase 1, `lamppost` itself: a fifth binary in `tools/`**
   (`src/bin/lamppost.rs`), with `distro.rs` (what `distro.sh` detects, the
   same way) and `process.rs` (PID files, command lines, ports, `setsid`) in
   the crate's library for the next phases.
2. **Drop-in, proved before the switch**: `tests/cli.sh` and
   `tests/container/modules.sh` were written against the shell script and
   passed with it first (58 and 40 checks, Fedora 43 and Debian 13); the Rust
   tool passes the same tests unchanged, and printed byte for byte the same
   for 15 read-only commands on a real installation. `tests/cli.sh` also
   compares what both find with what `distro.sh` finds.
3. **`LAMPPOST_PREFIX`** (as the panel already reads it) points the tool at
   another prefix; the tests use it. pkexec clears the environment, so the
   root part always works on `/opt/lamppost`.
4. **`src/distro.sh` stays** for `install.sh`, `uninstall.sh` and the bash
   addons, so detection exists twice until they are rewritten too; keep
   both in step (tests/cli.sh notices when they differ).
5. **`lamppost php` is a bridge until phase 2**: bash runs
   `php-versions.sh` with `distro.sh` and the three helpers it took from the
   script (`read_pid`, `pid_is`, `is_running`). Apache's start and stop only
   start bash when PHP versions are in use.
6. **System tools stay where the shell used them for something subtle**:
   `cp`/`cp -R` and `chown -R` for Tomcat's files as root (links are copied
   and changed as links, never followed), `rpm`/`dpkg-query`/`brew`, `dnf`,
   `apt-get`, `pkexec`. Everything else is native: no `ps`, `ss`, `setsid`,
   `kill` or Python per start any more (macOS keeps `netstat` for other
   users' ports).
7. **The exported variables of `distro.sh` are exported by the tool too**,
   so the servers and addons it starts see the same environment as before.
   SIGPIPE is the default again, so a reader that goes away ends the tool
   quietly, as it ended the script.
8. **Source installs need cargo for the tool**: `install.sh` checks for a
   prebuilt or buildable `lamppost` before it changes anything. The packages,
   the AppImage and the macOS download ship it prebuilt; the container tests
   copy the static (musl) build into the source tree like a package.

## PHP versions in Rust (2026-11-11)

Phase 2 of the bash rewrite: `src/php-versions.sh` became
`tools/src/php_versions.rs` (in the crate's library, so the panel could use
it), called by `lamppost php`, `lamppost __root-php` and Apache's start and
stop. The bash bridge of phase 1 is gone.

1. **Proved like phase 1**: `tests/php.sh` (43 checks, no root, nothing
   installed) and the exact checks added to `tests/container/php-versions.sh`
   passed with the shell version first; the Rust version passes them, and
   printed byte for byte the same for 22 commands on a real installation.
2. **The root step is unchanged in what it accepts and writes**: a verb and
   a version that matches the pattern, the same repository, pin and key
   files with the same contents and modes, the same `dnf`, `apt-get`,
   `apt-cache`, `dpkg-query`, `rpm`, `update-alternatives` and `systemctl`
   calls. Files are written natively (`install -m` became a fresh file with
   that mode; links are never written through).
3. **Two deliberate differences**: names (folders in `versions.ini`, folders
   of htdocs) are sorted by bytes, not by the locale the shell's `sort` and
   globs used - only odd names (capitals, punctuation) can come out in
   another order. And the last line of a hand-written `versions.ini` counts
   even without a newline at its end (the shell's `read` dropped it).
4. **macOS** (Homebrew's `php@<version>`, no root) is the same code path
   with other paths; it is compile-checked and unit-tested here, not run -
   the macOS CI job does not add PHP versions.

## The addons in Rust (2026-11-12)

Phases 3 and 4 of the bash rewrite: `addons/db/bin/lamppost-db` with its
eight `engines/*.sh`, `addons/node/bin/lamppost-node` and `src/addon-lib.sh`
became `tools/src/bin/lamppost-db/` (`main.rs`, `engines.rs`),
`tools/src/bin/lamppost-node.rs` and `tools/src/addon.rs`. What is left in
bash: `install.sh`, `uninstall.sh`, `src/distro.sh` (theirs), the packaging
scripts and the tests.

1. **Proved like the phases before**: `tests/db.sh` (83 checks),
   `tests/node.sh` (69) and `tests/container/databases.sh` passed with the
   shell versions first (the container test on Fedora 43, Debian 13 and
   Ubuntu 24.04), then with the Rust ones. A whole lamppost-db session with
   real PostgreSQL, MariaDB and SQLite instances on this machine printed the
   same with both, paths and times normalised.
2. **Still one addon program each**, in `<addon>/bin/` as before: `lamppost
   db|app` hands over to it after checking `api = 1`. It finds the prefix
   from the path it was started by (a package links the addon into the
   prefix, so the real path would lead to /usr/share). The addon packages
   carry the binary and so are no longer architecture-independent;
   `install.sh --with-<addon>` copies it from the tools it installs.
3. **The engines are one enum** with the shell drivers' functions as
   methods. External programs stay where they did the work: the servers and
   their tools, `gzip`/`gunzip` for the dumps, `podman`, `npm`, `curl` and
   `tar` for Node.js downloads, `sha256sum`/`shasum`. Apps still run under
   `bash -c` (their command is a shell command line, and that bash, leading
   the process group, is what "running" checks).
4. **A program now reaps its own children**: a server it started itself
   (a backup starts a stopped MariaDB) is collected in `pid_alive`, as the
   shell collected its background jobs - found by the side-by-side run,
   where the first Rust version waited 60 s for a zombie to "stop".
5. **One shell bug fixed on purpose**: `container.sh` defined a `podman`
   function, so `command -v podman` always succeeded and "Podman is not
   installed" could never be said. The container test checks the message.
6. **nodejs.org's release list** is read by a small JSON reader in
   `tools/src/json.rs` instead of Python. `lamppost app nodes` lists the
   distribution's newer versions by major (the shell's awk printed them in
   hash order). On macOS the installer still uses Homebrew's python3 to
   start the tray icon (`DETACH` in `distro.sh`); nothing after it does.
