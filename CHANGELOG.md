# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[semantic versioning](https://semver.org/).

## [Unreleased]

### Added
* **macOS** (13 and newer, Apple silicon and Intel), with Homebrew in the
  distribution's place: `./install.sh` installs Homebrew's httpd, php,
  phpmyadmin, mariadb and tomcat and needs `sudo` once, for `/opt/lamppost`.
  The control panel is `~/Applications/LAMPPost.app` with a menu bar icon;
  updates, Services and more PHP versions use Homebrew. In
  lamppost-db, MySQL is Homebrew's mysql@8.4 on macOS instead of a container.
  `make macos` builds the download, and CI installs and runs it on a Mac.
* **Mail inbox** in the web dashboard (`http://localhost/dashboard/mail.php`,
  the Mail Catcher's Admin button): the caught mails with sender, subject and
  date; each one as HTML, plain text or source; attachment download; delete
  one or all. It updates by itself while its tab is visible - every 5 s,
  every 20 s when Config › Power is saving power.
* `lamppost mail list|show|attachment|delete|clear|status`: the same from a
  terminal (`show latest` is the newest mail). The inbox page uses this tool,
  so both read mail with the same code.
* **More PHP versions** next to the distribution's: `lamppost php
  list|add|remove|use|default` and Apache › Config › "PHP versions…" in the
  control panel. A version is chosen per folder of `htdocs`, or as the
  default for all of it; each one runs its own PHP-FPM as your user and gets
  a `php<version>` command in `/opt/lamppost/php/bin`. Strictly opt-in: the
  versions come from one extra package source (Fedora: Remi's repository,
  7.4 and newer; Debian: packages.sury.org and Ubuntu: the ondrej/php PPA,
  5.6 and newer), added only when you ask, limited to PHP packages, and
  removed again with the last added version or by `uninstall.sh`.
* **Log viewer** in the control panel: the Logs menus of the modules,
  database instances and apps open one dialog that follows the chosen log
  live, with a text filter, All / Warnings / Errors, Pause, Clear (the view,
  not the file) and "Open in editor". It reads a file from its end, keeps
  the last 5000 lines and survives log rotation and truncation. It looks for
  new lines once a second - every three seconds when Config › Power is saving
  power, and not at all while paused or while the window is minimised.
* `lamppost logs [log] [-n N] [-f] [--level error|warn] [--grep text]`: the
  same in a terminal; `lamppost logs` lists the logs (`apache`, `php`,
  `db:<name>`, `app:<name>` ...). The viewer runs this tool, so both read
  logs with the same code.
* **Valkey** (Redis-compatible) as a lamppost-db engine: `lamppost db create
  cache --engine valkey` (or `--engine redis`) and in the New database
  dialog. The distribution's `valkey-server` runs as your user on 127.0.0.1
  with protected mode on, from port 6379; backup, restore, autostart and
  trash work as for the other engines, Admin opens `valkey-cli`.
* A CI job installs LAMPPost in Fedora 43, Debian 13 and Ubuntu 24.04
  containers, adds PHP versions, serves pages with them and removes them
  (`tests/container/php-versions.sh`).
* `tests/cli.sh` (58 checks, in `make test`): usage, module names, status and
  PID files that lie, starting and stopping stand-in servers (one that
  ignores SIGTERM), the port checks and the exit codes.
  `tests/container/modules.sh` (40 checks, CI and `make test-containers
  MODULES=1`): Apache, MariaDB, FTP and the mail catcher for real, a port in
  use, and Tomcat installed with `lamppost install` and started.
* `tests/php.sh` (43 checks, in `make test`): `lamppost php` without
  installing anything - the checks and their messages, `php/versions.ini`
  read and written, the generated Apache configuration, `list --ini`.
  `tests/container/php-versions.sh` now also checks the generated files and
  the messages of `add` and `remove` exactly.
* `tests/db.sh` (83 checks) and `tests/node.sh` (69 checks) in `make test`:
  lamppost-db with SQLite and stand-in servers, lamppost-node with stand-ins
  for node and npm, no network. `tests/container/databases.sh` (CI and
  `make test-containers DATABASES=1`): PostgreSQL, MariaDB and Valkey for
  real - their generated configuration, backup and restore, a port in use,
  log rotation, a cluster of another major version.
* `make test` and a CI job that runs the functional tests (`tests/*.sh`) on
  Fedora 43, Debian 13 and Ubuntu 24.04: the mail catcher is started, mails
  are sent, read and deleted through the tool and the page, and it is stopped.

### Changed
* **`lamppost` itself is a Rust program** (`tools/`) instead of a shell
  script: the same commands, options, output and exit codes, so the control
  panel and your scripts work unchanged. Starting no longer needs a shell or
  Python anywhere (macOS used Python to put servers in a session of their
  own). `lamppost php` is part of it too: the same commands, messages,
  package sources and files as before (`src/php-versions.sh` is gone).
* **The addons' `lamppost db` and `lamppost app` are Rust programs** too
  (`tools/`), with the same commands, output and files: every engine of
  lamppost-db, and lamppost-node with its Node.js versions. `lamppost app
  nodes` no longer needs Python to read nodejs.org's release list. The addon
  packages carry their program, so they are built per architecture now
  (`lamppost-db_2.0_amd64.deb` instead of `_all`).
* Installing from source needs Rust's `cargo` now for the command line tool
  too; without it `./install.sh` says so before it changes anything.
* **The FTP server, the mail catcher, `lamppost mail` and `lamppost logs` are
  Rust programs** (`tools/`) instead of Python scripts: no Python, pyftpdlib
  or aiosmtpd any more (and no pip environment on macOS - an update removes
  `/opt/lamppost/python`). Same places in `/opt/lamppost`, same options, same
  output and log format, so nothing else changes. Packages ship them
  prebuilt; `./install.sh` builds them with cargo, like the control panel.
* The mail catcher accepts any SMTP login (AUTH PLAIN and LOGIN), so an
  application set up with an SMTP user and password sends its mail to it
  unchanged.
* A text attachment in UTF-8 is downloaded as it was sent; the Python reader
  garbled some of them.
* Logs no longer opens the file in your editor first; the viewer's "Open in
  editor" does. An app's Logs no longer opens a terminal.
* On Debian and Ubuntu, "the distribution's PHP" is the version the
  distribution's `php-fpm` package names, no longer the highest one installed.
* `install.sh` and `uninstall.sh` no longer stop where `/etc/sysctl.d` is
  missing or the port setting cannot be written (containers).
* The Mail Catcher's Admin button opens the inbox; while Apache is stopped it
  opens the folder, as before.

### Fixed
* Without Podman, creating a MySQL (Linux) or MongoDB instance now says that
  Podman is missing. It used to go on, fail at "Downloading" and move a
  half-made instance to the trash: the shell version's `podman` helper made
  its check for the `podman` command always succeed.
* The tray icon could be missing after logging in: it started before GNOME's
  AppIndicator extension was ready and gave up. It now tries again every 2 s
  for a minute.

### Security
* A mail's HTML is shown in a sandboxed frame without scripts, under a
  Content-Security-Policy that loads nothing from the network; images from
  the internet only after "Load images". Attachments are always downloads.
* Caught mail is now saved readable only by your user (0600, folder 0700);
  2.0 saved it readable for every user of the computer. Updating changes the
  mails that are already there.
* Deleting from the inbox needs a token from the page, and the inbox refuses
  requests under a foreign host name.

## [2.0] - 2026-09-30

Two optional addons, each a package of its own. Without them LAMPPost
behaves exactly as 1.0.

### Added
* **lamppost-db** and a **Databases** tab: as many database instances as you
  like, each in its own folder with its own port on 127.0.0.1.
  PostgreSQL (distribution server, `initdb`/`pg_ctl` as you), SQLite (files),
  more MariaDB servers next to LAMPPost's own, and MySQL and MongoDB as
  official images in rootless Podman - the only exception to "distribution
  packages only", because no distribution package can be used for them.
* `lamppost db list|create|start|stop|restart|status|backup|remove|shell|admin|engines`:
  automatic ports, complete backups (`pg_dumpall`, `mariadb-dump`, `.backup`,
  `mysqldump`, `mongodump`), removal into `.trash` instead of deleting.
* Databases tab: numbers (instances, running, disk used, never backed up),
  engine filter, one row per instance with status, port (copies the
  connection string), size, last backup, autostart, Start/Stop, Admin, Shell,
  and a New database dialog with live checks.
* Admin: MariaDB instances get phpMyAdmin server entries; PostgreSQL, SQLite
  and MySQL open Adminer (from the distribution or adminer.org) through a
  LAMPPost page that logs in to the instance directly; MongoDB opens mongosh.
* **lamppost-node** and an **Apps** tab: Vite and other npm dev servers,
  `lamppost app list|add|start|stop|restart|status|logs|remove|node`, run with
  the distribution's Node.js after checking it against the project's Vite.
* New app: a Vite project from a template (React, Vue, Svelte, Preact, Solid,
  Lit, plain; each with TypeScript too), installed and added in one step -
  `lamppost app new`.
* Newer Node.js versions per app: the distribution's side-by-side packages
  (Fedora 20/22/24, one password prompt) or official nodejs.org builds
  (downloaded and SHA-256 checked, no password) - "Node.js…" in the Apps tab,
  "Node.js version…" per app, `lamppost app nodes|node-install|node-remove|use-node`.
* A default Node.js for apps: "Make default" in the Node.js dialog or
  `lamppost app default-node`; apps without their own choice follow it.
* The Node.js dialog asks the distribution and nodejs.org at the same time,
  says so when nodejs.org cannot be reached, and an app whose Node.js
  version was removed is marked in its row.
* Add packages: npm packages into an app from a text field, or a plain
  `npm install` - `lamppost app install`. Only registry package names are
  accepted.
* `./install.sh --with-db` and `--with-node` for source installs.
* The web dashboard (`http://localhost/`) and the Help dialog also list the
  addons: database instances with engine, version and port, apps with their
  address.
* Restore: "Restore a backup…" in an instance's menu and `lamppost db
  restore <name> [file]` for all five engines; the current state is backed
  up first, so every restore can be undone.
* Logs of database instances and apps move to `<log>.1` at start once they
  pass 5 MB.
* The title bar also counts running databases and apps.
* **Saves power on battery**: while a laptop runs unplugged, the control
  panel checks the status every 5 s instead of 1.5 s, the tray icon every
  10 s, running containers every 30 s and database sizes every 5 minutes.
  Starting and stopping stay as quick as before. Config › Power › Save power:
  On battery (default), Always or Never.

### Changed
* An idle control panel window no longer redraws itself every 1.5 s: a
  background thread watches the modules, databases and apps and wakes the
  window only when something changed (in a test, CPU time of an idle window
  fell from 3.7 s to 0.01 s per 30 s). The tray icon updates right away
  when the window starts or stops a module.
* **Updating needs no uninstall**: installing the 2.0 package over 1.0 (or any
  later update) brings the program files in `/opt/lamppost` up to date by
  itself - no setup, no password; configuration, websites and databases are
  kept and running modules keep running. An open control panel offers to
  restart. `./install.sh --update` and `--update` of the AppImage do the same.
* `lamppost db ...` and `lamppost app ...` hand over to the addons, and say
  which package to install when an addon is missing (exit code 3).
* phpMyAdmin's `config.inc.php` loads the MariaDB instances' server entries;
  existing configurations get this include once, from `lamppost db`.
* `make lint` fails on shellcheck warnings instead of reporting them as
  "shellcheck not installed".

### Fixed
* Updating the 1.0 package left the old command line tool and control panel
  in `/opt/lamppost` until `lamppost-setup` was run again.
* After an update the tray icon could not open the window any more; an
  update now also restarts a running tray icon on the new version.
* `uninstall.sh` also stops the addons' database instances (and their
  containers) and apps, instead of leaving them running.
* On a desktop without a tray (no StatusNotifier host, for example GNOME
  without the AppIndicator extension) the control panel closed itself a
  moment after it opened.
* A long status in the title bar no longer runs over the title in narrow
  windows.
* The Classic look keeps square corners on tags and segmented controls, and
  the dialogs share one width and one style for errors and notes.
* `lamppost app new` checks the port before downloading anything, and adds
  the project even when its npm install fails (repair with `lamppost app
  install`).

## [1.0] - 2026-09-26

First public release.

### Added
* Control panel for Apache, MariaDB, an FTP server, a mail catcher and Tomcat,
  with the XAMPP folder layout in `/opt/lamppost`.
* Everything runs as your own user — no root, no password prompts for starting
  and stopping.
* The panel is a single Rust binary that needs no Qt, GTK or Python runtime,
  and draws its own window frame so the title bar, its buttons and the contents
  share one theme.
* Tray icon in its own small process (about 9 MB, no graphics stack): closing
  the window really closes it and LAMPPost stays in the top bar, which is the
  only way that works on Wayland — a window there cannot hide itself.
* Two looks, switchable while running: **Modern** (rounded cards, Nunito,
  light/dark following the desktop or pinned) and **Classic** (the plain grey look of
  old Windows control panels). All text colours meet the WCAG AA contrast ratio.
* **Versions and Updates**: shows the installed version of every component and
  installs newer ones through `dnf` or `apt` with a single password prompt,
  stopping and restarting affected modules.
* Fedora and Debian support. Where the distribution keeps Apache, PHP-FPM,
  MariaDB, Tomcat and phpMyAdmin is detected (`src/distro.sh`) instead of
  assumed, and the Apache module list is generated for the Apache that is
  installed.
* Missing packages are installed on demand: starting a module that is not
  installed opens a dialog listing the required packages, which are installed
  with one password prompt (`lamppost missing` / `lamppost install` on the
  command line). The privileged step only accepts module names and derives
  the package list itself.
* Netstat shows every listening socket with its scope (local or reachable
  from the network), the full program name and which LAMPPost module it
  belongs to - or blocks.
* Dashboard at `http://localhost/` showing module status and versions.
* RPM, DEB and AppImage packages, built by CI for every release. Each ships
  `THIRD-PARTY-LICENSES.txt` with the licence notices of the 342 Rust crates
  compiled into the control panel.

### Notes
* This project was called LIXAMPP while it was a private experiment. The name
  was changed before publication because "XAMPP" is a registered trademark of
  BitRock, and the modules were renamed to what they actually are: the FTP
  server is pyftpdlib, the mail catcher is aiosmtpd, the database is MariaDB.
  `install.sh` takes over an existing LIXAMPP installation, keeping databases
  and `htdocs`.
