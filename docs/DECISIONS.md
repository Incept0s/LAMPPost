# Decisions

A short running log of design decisions, newest last. Read it before starting
a new feature and reuse what is here instead of inventing a second way.

## Scope after 2.0 (2026-10-05)

Accepted: mail inbox, Redis/Valkey engine, linking apps to databases, log
viewer, virtual hosts, project export/import, multiple PHP versions. Built
in the order the user asks for: mail inbox, PHP versions, Valkey, log viewer. Dropped: local HTTPS CA, Apache proxy
for Node apps, one-click WordPress/Laravel.

## Mail inbox (2026-10-05)

1. **One tool reads mail.** `mail/lamppost-mail` (Python, standard library)
   does all parsing; `lamppost mail ...` and the dashboard page both call it,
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
   in `lamppost-mail`; `LAMPPOST_POWER=battery|ac` overrides it in both.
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

1. **One tool reads logs**: `lamppost-logs` (Python). `lamppost logs ...`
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
5. **Power**: the rule shared by the Python tools is `lib/lamppost_power.py`
   (`saving(prefix)`); lamppost-mail and lamppost-logs both import it. The
   panel keeps its own copy in `panel/src/power.rs` - two places, not three.
6. **Pause and a minimised window stop the tool** (SIGSTOP/SIGCONT), so
   nothing polls while nobody looks; it goes on where it was. The tool ends
   with the dialog, and with the panel (PR_SET_PDEATHSIG).
7. **A long-running helper per open dialog is fine; a program per poll is
   not** - the same line the panel has always drawn.
