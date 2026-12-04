<div align="center">

<img src="assets/lamppost.svg" width="96" alt="LAMPPost logo">

# LAMPPost

**An XAMPP-style local web stack, built on your distribution's own packages.**

[Website](https://incept0s.github.io/lamppost/) · [Download](../../releases/latest)

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Fedora](https://img.shields.io/badge/Fedora-43%2B-51a2da.svg)](https://fedoraproject.org/)
[![Debian](https://img.shields.io/badge/Debian-13%2B-a80030.svg)](https://www.debian.org/)
[![macOS](https://img.shields.io/badge/macOS-13%2B-555555.svg)](#macos)
[![Packages](https://img.shields.io/badge/packages-RPM%20%7C%20DEB%20%7C%20AppImage-f27121.svg)](../../releases)

[![Skills](https://skillicons.dev/icons?i=linux,redhat,debian,ubuntu,rust,php,mysql,postgres,sqlite,mongodb,nodejs,vite,python,bash&theme=dark)](https://skillicons.dev)

<img src="docs/screenshots/modern-light.png" width="780" alt="The LAMPPost Control Panel">

</div>

## What this is

If you know XAMPP from Windows, you know the idea: one window with Start and
Stop buttons for Apache, a database, FTP, mail and Tomcat, plus a folder where
you drop your PHP files. LAMPPost is that window for Linux and macOS.

The difference is what runs underneath. XAMPP ships its own copies of Apache,
MariaDB and PHP, and they are only as current as the next XAMPP release.
LAMPPost ships **none** of them. It starts the packages your system already
has, with its own configuration, its own folders and its own log files, all in
one place. So your local server runs the same up-to-date, security-patched
software as the rest of your machine, and your package manager keeps it that
way. On macOS, Homebrew plays the distribution's part. The only servers
LAMPPost brings itself are the small ones no distribution packages as such:
the FTP server and the mail catcher, two Rust programs of its own.

**No root, no password.** Once it is set up, starting and stopping modules
never asks for a password: every module runs as your own user.

## What you get

| Module | What actually runs | Ports |
|--------|--------------------|-------|
| **Apache** | Apache HTTP Server + PHP-FPM | 80, 443 |
| **MariaDB** | MariaDB server, with phpMyAdmin | 3306 |
| **FTP Server** | LAMPPost's own (Rust), with its own user list | 21 |
| **Mail Catcher** | LAMPPost's own (Rust) — catches mail instead of sending it, saves it as `.eml` | 25 |
| **Tomcat** | Apache Tomcat | 8080, 8005 |

Everything listens on `127.0.0.1` only, so nothing is reachable from your
network unless you change that yourself.

Two optional addons, each a package of its own, add tabs to the panel:

| Addon | Adds | Details |
|-------|------|---------|
| **lamppost-db** | As many database instances as you like: PostgreSQL, SQLite, more MariaDB servers, Valkey (Redis), MySQL and MongoDB | [Databases addon](#databases-addon) |
| **lamppost-node** | Vite (React, Vue, …) and other npm dev servers | [Apps addon](#apps-addon) |

Without them LAMPPost is exactly the module list above.

## Download

Every [release](../../releases) has all three formats. They contain the same
program; pick whichever fits your system.

| Format | For | Install |
|--------|-----|---------|
| **RPM** | Fedora, RHEL | `sudo dnf install ./lamppost-*.rpm` then `lamppost-setup` |
| **DEB** | Debian 13+, Ubuntu 24.04+ | `sudo apt install ./lamppost_*.deb` then `lamppost-setup` |
| **AppImage** | anything else | `chmod +x LAMPPost-*.AppImage` then `./LAMPPost-*.AppImage --setup` |
| **macOS** | macOS 13+ with [Homebrew](https://brew.sh) | unpack `LAMPPost-*-macos.tar.gz`, then `./install.sh` in it - see [macOS](#macos) |

**Updating**, for example from 1.0 to 2.0, needs no uninstall and no setup:
install the new package over the old one (`sudo dnf install ./lamppost-2.0-*.rpm`
or `sudo apt install ./lamppost_2.0_*.deb`, or simply your system update when
the packages come from a repository). The package brings the program files in
`/opt/lamppost` up to date by itself; your configuration, websites and
databases stay as they are, and running modules keep running. An open control
panel then offers **Restart**. With the AppImage, run the new one once with
`--update`.

The addons are separate packages next to the main one: `lamppost-db` and
`lamppost-node` (`sudo dnf install ./lamppost-db-*.rpm`, or `sudo apt install
./lamppost-db_*.deb`). Your package manager brings what they need. The
AppImage does not include the addons yet; use the packages or a source
install for them.

`lamppost-setup` (or `--setup`) asks for your password once: it installs the
missing packages of your distribution, allows normal programs to use ports from
21 upwards, and creates `/opt/lamppost`. After that, starting and stopping never
needs root; only installing updates or a module's missing packages asks again.

A Flatpak is **not** planned: a sandboxed app cannot start your system's
Apache or install packages, which is the whole point of LAMPPost.

### From source

```bash
git clone https://github.com/Incept0s/lamppost.git
cd lamppost
./install.sh
```

The `lamppost` command line tool, the control panel, the FTP server, the mail
catcher and the `lamppost mail` and `lamppost logs` readers are Rust programs,
so `cargo` is needed to build them (`sudo dnf install cargo` or `sudo apt
install cargo`, or [rustup](https://rustup.rs) if your distribution's Rust is
older than 1.88). Without it `./install.sh` stops before it changes
anything; the packages, the AppImage and the macOS download bring the
programs prebuilt.

Running `./install.sh` again is safe: it updates the program files and keeps
your configuration, databases and everything in `htdocs`. To update after a
`git pull` without a password and while modules run, use `./install.sh --update`. Add `--force-config`
to regenerate the configuration files (the old ones are kept as `*.bak`).

`./install.sh --with-db` and `./install.sh --with-node` install the addons
from the source tree as well. Their programs are checked for, not installed:
PostgreSQL, SQLite, Podman and Node.js come from your package manager.

Log out and back in once after the first install, so the new group membership
takes effect.

### macOS

LAMPPost runs on macOS 13 (Ventura) and newer, on Apple silicon and Intel
Macs. Everything it starts comes from [Homebrew](https://brew.sh), which
takes the place of the distribution: install Homebrew first, then unpack the
macOS download (or clone this repository) and run

```bash
./install.sh
```

It installs what is missing with `brew install` (Homebrew's bash, httpd,
php, phpmyadmin, mariadb, tomcat, python3, openssl@3) and asks for your
password once, with `sudo`, only to create `/opt/lamppost`. After that,
nothing ever needs a password: macOS lets every program use ports below 1024,
Homebrew installs as you, and every module runs as you.

What is different from Linux:

* **The control panel** is `~/Applications/LAMPPost.app` (Launchpad,
  Spotlight). Closing the window leaves LAMPPost in the **menu bar**, where
  the tray icon is on Linux; Config › "Start the tray icon at login" adds a
  launch agent in `~/Library/LaunchAgents`.
* **The FTP server and the mail catcher** are LAMPPost's own Rust programs,
  as on Linux (like `lamppost` itself and the addons), so they need nothing
  from Homebrew or pip. (Up to 2.0 they
  were Python programs with packages from pip in `/opt/lamppost/python`; an
  update removes that folder.)
* **Updates** (the Updates dialog, or `brew upgrade`) are Homebrew's.
  **Services** shows Homebrew's own services (`brew services`) for Apache,
  PHP, MariaDB, MySQL and Tomcat, which would take the same ports.
* **More PHP versions** come from Homebrew's `php@8.3`, `php@8.4` ...
  formulae (`lamppost php add 8.3`): no extra package source, no password.
* **lamppost-db**: PostgreSQL, Valkey, SQLite and MariaDB are Homebrew's,
  and so is **MySQL** (`mysql@8.4`, installed next to MariaDB) - no
  container. MongoDB still runs in Podman, whose Linux VM must see
  `/opt/lamppost`: `podman machine init -v "$HOME:$HOME" -v
  /opt/lamppost:/opt/lamppost`, then `podman machine start`.
* **lamppost-node**: extra Node.js versions are Homebrew's `node@22` ...
  (`lamppost app node-install distro-22`) or nodejs.org's macOS builds.
* The addons come from the source tree: `./install.sh --with-db
  --with-node`.

`./uninstall.sh` removes the app, the login item and the phpMyAdmin hook;
`--purge` also removes `/opt/lamppost` (with `sudo`). Homebrew's packages stay
installed.

To build the macOS download yourself, run `make macos` on a Mac.

## Requirements

* Fedora 43+, Debian 13+, Ubuntu 24.04+ (other distributions may work; the
  package names are detected, not hard-coded), or macOS 13+ with Homebrew
* A desktop session for the control panel — no Qt, GTK or Python runtime
  needed, the panel is a single 13 MB binary (and the FTP server, the mail
  catcher and the readers are small binaries of their own)
* About 1.5 GB of disk space for the packages
* For the tray icon on GNOME: the
  [AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/)

## Using it

Open **LAMPPost Control Panel** from the app grid (on macOS: **LAMPPost** in
Launchpad), press **Start** next to Apache and MariaDB, and open
<http://localhost/>.

* **Admin** opens the module (the dashboard, phpMyAdmin, the mail inbox).
* **Config** opens its configuration file in your editor.
* **Logs** opens the log viewer on that log: it follows the file live, with
  a text filter, a filter for warnings and errors, Pause, and "Open in
  editor". Every module, database instance and app is in its list.
* **Updates** shows the installed versions and installs newer ones.
* **Netstat** lists every listening port, shows whether it is reachable from
  the network, and flags programs that block a port LAMPPost needs.
  **Services** shows the distribution's own Apache, MariaDB and Tomcat
  services, which would compete for the same ports.
* If a module's packages are missing (Tomcat, for example, is only a
  recommended package of the `.deb`), **Start** opens a dialog that lists
  exactly which packages it needs and installs them after one password
  prompt. The module starts right afterwards.
* Closing the window leaves LAMPPost in the tray; **Quit** ends the panel
  (running modules keep running, exactly like XAMPP).

Put your website in `/opt/lamppost/htdocs`. It belongs to you, so no `sudo`
when saving files.

### From the terminal

```bash
/opt/lamppost/lamppost start              # Apache + MariaDB
/opt/lamppost/lamppost start ftp mail     # just those two
/opt/lamppost/lamppost stop               # everything
/opt/lamppost/lamppost status
/opt/lamppost/lamppost missing tomcat     # packages a module still needs
/opt/lamppost/lamppost install tomcat     # install them (asks for the password once)
/opt/lamppost/lamppost logs               # which logs there are
/opt/lamppost/lamppost logs apache -f     # the end of one, and what is added (Ctrl+C ends it)
/opt/lamppost/lamppost logs php --level error -n 200   # also: --level warn, --grep <text>, db:<name>, app:<name>
/opt/lamppost/lamppost mail list          # the caught mails; also: show, attachment, delete, clear
```

XAMPP's module names still work: `mysql`, `filezilla` and `mercury` are
accepted as aliases.

### More PHP versions

Your distribution's PHP is the default and always stays. When a project needs
another version, add it and choose it per folder of `htdocs`:

```bash
/opt/lamppost/lamppost php list                       # what is there, what can be added
/opt/lamppost/lamppost php add 8.3                    # asks first, then for your password
/opt/lamppost/lamppost php use 8.3 --folder shop      # http://localhost/shop/ runs PHP 8.3
/opt/lamppost/lamppost php default 8.3                # everything else in htdocs
/opt/lamppost/lamppost php use distribution --folder shop
/opt/lamppost/lamppost php remove 8.3
/opt/lamppost/php/bin/php8.3 -v                       # that version in a terminal
```

In the control panel: Apache › **Config** › **PHP versions…**

**This is the one place where LAMPPost goes beyond your distribution's
packages, and only when you ask for it.** No distribution ships several PHP
versions, so they come from the people who package PHP for the distributions:

| Distribution | Source | Versions |
|---|---|---|
| Fedora | [Remi's RPM repository](https://rpms.remirepo.net/) | 7.4 and newer |
| Debian | [packages.sury.org](https://packages.sury.org/php/) | 5.6 and newer |
| Ubuntu | the [ondrej/php PPA](https://launchpad.net/~ondrej/+archive/ubuntu/php) | 5.6 and newer |

What that means, and how LAMPPost limits it:

* A package source outside your distribution can install software as root
  whenever you update your system. LAMPPost adds it **limited to PHP packages
  that install next to your distribution's PHP**: on Fedora nothing else can
  come from it at all; on Debian and Ubuntu it ranks below your distribution,
  so it never replaces one of its packages on an upgrade. The one exception
  there is the small helper package `php-common`, which has to come from the
  same source.
* The source's signing keys ship with LAMPPost (`src/php-keys/`), they are
  not downloaded as root.
* Old versions are marked "end of life": php.net no longer fixes security
  problems in them. The packagers keep patching some of them for a while,
  but treat such a version as what it is - for old projects on your own
  computer only.
* Every added version runs its own PHP-FPM as your user, only while Apache
  runs and something is set to it. LAMPPost's own pages (dashboard, Adminer)
  always use the distribution's PHP, and so does phpMyAdmin.
* All versions share `/opt/lamppost/php/php.ini`.
* Removing the last added version removes the package source, its keys and
  everything that came with it. `./uninstall.sh` does the same.

### The mail inbox

Mail from PHP's `mail()` and anything sent to SMTP `localhost:25` is never
delivered: it is caught and shown at <http://localhost/dashboard/mail.php>
(the Mail Catcher's **Admin** button). The inbox lists sender, subject and
date, shows a mail as HTML, plain text or source, downloads attachments and
deletes one mail or all of them. It updates by itself while its tab is
visible - every 5 seconds, every 20 when LAMPPost is saving power
(Config › Power).

A mail's HTML is shown in a sandboxed frame: its scripts never run, and
images from the internet load only after **Load images**.

```bash
/opt/lamppost/lamppost mail list
/opt/lamppost/lamppost mail show latest             # or an id from the list; --html, --text, --raw
/opt/lamppost/lamppost mail attachment latest 1 --out invoice.pdf
/opt/lamppost/lamppost mail delete <id>
/opt/lamppost/lamppost mail clear
```

## Where everything lives

```
/opt/lamppost/
    htdocs/                      your websites -> http://localhost/
    apache/conf/httpd.conf       Apache configuration
    apache/logs/                 access_log, error_log
    php/php.ini                  PHP configuration
    php/php                      PHP command line with this php.ini
    mariadb/my.cnf, mariadb/data/  database configuration and data
    mariadb/bin/mysql            database client for LAMPPost's database
    phpMyAdmin/config.inc.php    phpMyAdmin settings -> /phpmyadmin/
    ftp/lamppost-ftp.ini         FTP users and passwords -> ftp://localhost/
    mail/, mailoutput/           mail catcher and its log, caught mails (*.eml, readable only by you)
    tomcat/                      Tomcat base -> http://localhost:8080/
    lamppost                     command line tool
    lamppost-control             control panel
    distro.sh                    where this system keeps Apache, PHP, MariaDB
    addons/db, addons/node       the addons, when installed
    databases/<name>/            one folder per database instance (lamppost-db)
    htdocs/adminer/              LAMPPost's Adminer page (lamppost-db)
    apps/<name>/                 one folder per registered app (lamppost-node)
    node/                        extra Node.js versions and the default (lamppost-node)
```

The layout follows XAMPP's, so tutorials that say "put it in `htdocs`" work
without translation.

## Databases addon

`lamppost-db` adds a **Databases** tab and `lamppost db`. Each instance is one
folder in `/opt/lamppost/databases/<name>/` with its own data, configuration,
logs, socket, backups and port, and its `instance.ini` is the single source
of truth for it.

<div align="center">
<img src="docs/screenshots/databases.png" width="780" alt="The Databases tab">
</div>

| Engine | How it runs | First port | Web admin |
|--------|-------------|------------|-----------|
| **PostgreSQL** | your distribution's server, `initdb` + `pg_ctl` as you | 5432 | Adminer |
| **SQLite** | a file, no server | – | Adminer |
| **MariaDB** | more servers from your distribution's MariaDB, next to LAMPPost's own on 3306 (which is not touched) | 3307 | phpMyAdmin |
| **Valkey** (Redis) | your distribution's `valkey-server` (or `redis-server` where only that is installed), as you | 6379 | `valkey-cli` in a terminal |
| **MySQL** | the official `mysql:8.4` image in rootless Podman | 3308 | Adminer |
| **MongoDB** | the official `mongo:8` image in rootless Podman | 27017 | `mongosh` in a terminal |

```bash
/opt/lamppost/lamppost db create shop --engine postgresql     # next free port from 5432
/opt/lamppost/lamppost db create notes --engine sqlite
/opt/lamppost/lamppost db create cache --engine valkey         # or --engine redis; from port 6379
/opt/lamppost/lamppost db start shop                          # or: lamppost db start (all)
/opt/lamppost/lamppost db list
/opt/lamppost/lamppost db backup shop                         # into databases/shop/backups/
/opt/lamppost/lamppost db restore shop                        # the newest backup (or name a file)
/opt/lamppost/lamppost db shell shop                          # psql, mariadb, sqlite3, valkey-cli, mysql or mongosh
/opt/lamppost/lamppost db remove shop                         # stop, then move to databases/.trash/
```

* **Ports** are picked automatically: the engine's first port, or the next one
  that no other instance has in its `instance.ini` (running or not), that is
  not one of LAMPPost's own and that nothing listens on. `--port` picks one
  yourself.
* **No passwords**, like LAMPPost's MariaDB: PostgreSQL's superuser `postgres`
  and the `root` user of MariaDB and MySQL have none, and MongoDB and Valkey
  run without authentication (Valkey with protected mode on). All of it is
  reachable from `127.0.0.1` only.
* **Backups** are complete dumps: `pg_dumpall`, `mariadb-dump`/`mysqldump
  --all-databases`, SQLite's online `.backup`, `mongodump --archive`, a
  Valkey snapshot (`valkey-cli --rdb`).
  **Restore a backup…** in an instance's menu (or `lamppost db restore`) puts
  one back. The current state is backed up first, so a restore can be undone
  by restoring that copy.
* **Removing never deletes.** The folder moves to `databases/.trash/`; delete
  it there when you are sure.
* **Admin**: MariaDB instances get their own entries in LAMPPost's phpMyAdmin.
  PostgreSQL, SQLite and MySQL open Adminer at `http://localhost/adminer/`
  through a small LAMPPost page that logs in to the instance directly. Adminer
  itself is not part of LAMPPost: Debian and Ubuntu package it (`sudo apt
  install adminer`); on Fedora, save `adminer.php` from
  [adminer.org](https://www.adminer.org/) as `/opt/lamppost/htdocs/adminer/adminer.php`.
  PostgreSQL in Adminer needs PHP's PostgreSQL support (`php-pgsql`).
* **Autostart**: instances with the switch on start when the control panel
  opens, like the modules' autostart.

### Why MySQL and MongoDB run in containers

Everything else in LAMPPost is a package of your distribution; these two are
the one exception, because there is no such package to use. MySQL cannot be
installed next to MariaDB (the packages conflict), and Debian does not
package it at all. MongoDB is in neither Fedora nor Debian, because its
licence (the SSPL) is not accepted there.

So they run their official images in **rootless Podman**: as your user, like
everything else, published on `127.0.0.1` only. The image is downloaded the
first time you create such an instance (roughly 250–300 MB each) and updated
with `podman pull`. The data stays in the instance's `data/` folder and belongs
to you. Podman is only a recommended package: without it, the other engines
work as usual. MySQL (GPL) and MongoDB (SSPL) are not distributed by LAMPPost;
Podman downloads them from Docker Hub under their own licences.

## Apps addon

`lamppost-node` adds an **Apps** tab and `lamppost app`: start a new Vite
project or register one you have, then start and stop its dev server next to
the rest of the stack - no terminal needed.

<div align="center">
<img src="docs/screenshots/apps.png" width="780" alt="The Apps tab">
</div>

* **New app** creates a project from a Vite template (React, Vue, Svelte,
  Preact, Solid, Lit or plain JavaScript, each also with TypeScript), installs
  its packages and adds it, ready to start.
* **Add packages…** in an app's menu installs npm packages into it: type
  `react-router @tanstack/react-query` and press Install. **Install packages**
  runs a plain `npm install`, for example for a project you just cloned.

```bash
/opt/lamppost/lamppost app new shop --template react --in ~/projects   # create, install, add
/opt/lamppost/lamppost app add blog --path ~/projects/blog             # or register an existing one
/opt/lamppost/lamppost app install shop react-router                   # add a package (--dev for dev tools)
/opt/lamppost/lamppost app start shop                                  # http://127.0.0.1:5173/
/opt/lamppost/lamppost app logs shop                                   # follow its output
/opt/lamppost/lamppost app remove shop                                 # unregister; the project stays as it is
```

* Package names are checked before npm sees them: a name (`react`), a scoped
  name (`@tanstack/react-query`) and a version (`react-router@7`) are fine;
  options, paths, URLs and git sources are refused.

* The command is `npm run dev -- --host 127.0.0.1 --port $PORT --strictPort`
  unless you give `--command`; `$PORT` is the app's port from `instance.ini`.
* Apps run with your **distribution's Node.js** by default, so the panel and a
  terminal start them the same way even if you also use nvm.
* **Newer Node.js versions**: the **Node.js…** button lists what can be
  installed, and **Make default** there chooses the version apps use unless
  they pick their own in their menu (**Node.js version…**). Apps that follow
  the default switch with it; running ones restart.
  From your distribution when it packages several side by side (Fedora: 20,
  22, 24 - installed with one password prompt, updated by `dnf`), or the
  official builds from nodejs.org (the current release and the supported
  long-term ones), downloaded into `/opt/lamppost/node/` without a password.
  The nodejs.org builds are checked against the SHA-256 sums nodejs.org
  publishes, which catches broken downloads but relies on nodejs.org itself;
  and they are not updated by your package manager - download the newer one
  in the same dialog. On the command line: `lamppost app nodes`,
  `app node-install 26`, `app default-node v26.10.0`, `app use-node <app> v26.10.0`.
  The default is LAMPPost's own: the system's `node` command stays as it is.
* Before starting, LAMPPost checks the project's Vite against that Node.js (Vite
  names the versions it needs) and says so clearly if Node.js is too old.
* Vite's hot reload works directly on the app's port. A proxy through Apache
  (`shop.localhost`) is not included: it would need changes to existing
  Apache configurations.

## Appearance

The panel draws its own window frame — title bar, buttons and all — so there
is one consistent theme instead of a system title bar above a dark window.
Config › Appearance switches the look while it runs:

* **Modern** — rounded cards, the Nunito font, status lights and the installed
  version under every module. Colours follow your desktop's light/dark
  setting, or you can pin light or dark. Every text colour is checked against
  the WCAG AA contrast ratio (4.5:1).
* **Classic** — the plain grey look of old Windows control panels, for the full
  nostalgia.

<div align="center">
<img src="docs/screenshots/modern-dark.png" width="390" alt="Dark mode">
<img src="docs/screenshots/classic.png" width="390" alt="Classic look">
</div>

## Updates

The **Updates** button lists every component with its installed version and
what your distribution currently offers.

Checking costs nothing and needs no password. Installing runs `dnf upgrade` or
`apt-get install --only-upgrade` through `pkexec`, so you confirm once in a
password window. If a module is running while it is being updated, LAMPPost
offers to stop it and start it again afterwards.

<div align="center">
<img src="docs/screenshots/updates.png" width="640" alt="The updates window">
</div>

## Security — please read

LAMPPost is a **development tool for your own computer**. Like XAMPP, it is
configured for convenience, not for the open internet:

* The database user `root` has **no password**, and phpMyAdmin logs in
  automatically. Anyone who can run programs on your machine can read your
  databases.
* PHP shows errors in the browser, and the dashboard exposes `phpinfo()`.
* Every module listens on `127.0.0.1` only. If you change that, you are
  putting an unhardened stack on your network.
* Ports from 21 upwards are opened for normal programs system-wide
  (`net.ipv4.ip_unprivileged_port_start = 21`), so LAMPPost can use port 80
  without root. This also lets any other program of any user bind those ports.
  `./uninstall.sh` puts the limit back to 1024.
* `lamppost php add` adds a package source outside your distribution (see
  [More PHP versions](#more-php-versions)); it asks before it does, and old
  PHP versions no longer get security fixes from php.net.
* Caught mail is readable only by your user, and the inbox page answers on
  `localhost` only. It never runs a mail's scripts, but it does show whatever
  a mail claims - treat links in test mail as you would in real mail.
* The addons follow the same rule: database instances and apps listen on
  `127.0.0.1` only, and their databases have no passwords either. The Adminer
  page at `/adminer/` answers requests from this computer only.

Do not run this on a server. To report a security problem, see
[SECURITY.md](SECURITY.md).

## Troubleshooting

**A module will not start, the log says a port is in use.** Something else
owns it — usually a system service or real XAMPP. Check with the **Netstat**
button, then stop the other one: `sudo systemctl stop httpd` (or `apache2`),
or `sudo /opt/lampp/lampp stop` for XAMPP.

**A module says "not installed".** Its packages are missing - on the `.deb`,
Tomcat and phpMyAdmin are only recommended. Press **Start** and confirm the
installation dialog, or run `/opt/lamppost/lamppost install tomcat`.

**phpMyAdmin says it cannot read its configuration.** The `apache` group (on
Debian: `www-data`) is not active in your session yet. Log out and back in
once.

**The tray icon is missing on GNOME.** Install the AppIndicator extension
linked under [Requirements](#requirements).

**Admin says Adminer is not installed.** Debian and Ubuntu: `sudo apt install
adminer`. Fedora does not package it: save `adminer.php` from
[adminer.org](https://www.adminer.org/) as `/opt/lamppost/htdocs/adminer/adminer.php`.
For PostgreSQL, PHP also needs `php-pgsql`; restart Apache afterwards.

**A MySQL or MongoDB instance fails with "are all the IDs mapped in the user
namespace?"** Rootless Podman needs sub-IDs for your user. They exist for
users created normally; check with `grep "^$USER:" /etc/subuid`.

**An app will not start: "Vite … needs Node.js …".** The project's Vite is
newer than its Node.js. Install a newer version with **Node.js…** in the Apps
tab and choose it for the app (its menu, **Node.js version…**) or make it the
default.

**XAMPP and LAMPPost at the same time.** They use the same ports, so only one
can run at a time. Both can stay installed.

## How it works

* **No root while running.** A sysctl setting allows normal programs to use
  ports from 21 up, so Apache on port 80 runs as you. There is no setuid helper
  and no polkit rule that could be abused; `/opt/lamppost` belongs to your user.
* **Root only for package installs, and narrowly.** Setup, updates and missing
  packages go through `pkexec` and your package manager. For missing packages
  the privileged step receives module names only and works out the package list
  itself, so nothing else can be slipped in.
* **Distribution packages, with one opt-in exception.** More PHP versions
  (`lamppost php add`) come from one extra package source, limited to PHP -
  see [More PHP versions](#more-php-versions). Nothing of it exists on your
  system until you add a version.
* **No bundled servers.** The panel writes configuration files and starts your
  distribution's binaries with them (`httpd -f`, `mariadbd --defaults-file`,
  …). Security updates arrive through your package manager like everything
  else.
* **Distribution differences are detected, not assumed.** `src/distro.sh`
  finds Apache, PHP-FPM, MariaDB, Tomcat and phpMyAdmin wherever the system
  keeps them, and the Apache module list is generated for the Apache you have.
* **The panel is a viewer.** All start/stop logic lives in the `lamppost`
  command line tool; the panel calls it and watches PID files and ports.
  Anything the panel can do, you can do from a terminal.
* **The tray icon is its own process.** Closing the window really closes it
  (Wayland does not let a window hide itself), and `lamppost-control --tray`
  keeps LAMPPost in the top bar using about 9 MB, with no graphics stack at
  all. Opening the window from the tray starts it again; **Quit** ends both.
* **Idle means idle.** A background thread looks at PID files and `/proc`,
  and the window redraws only when something changed. On a laptop running
  on battery, everything looks less often (the window every 5 s instead of
  1.5 s, the tray every 10 s, containers every 30 s, database sizes every
  5 minutes). **Config › Power › Save power** chooses *On battery* (the
  default), *Always* or *Never*.

## Project status

Version 2.0: the lamppost-db and lamppost-node addons.

| | |
|---|---|
| Tested | Fedora 44 (daily use); Debian 13 install, start and on-demand package install in a container before release. Addons: every engine, backup and restore, and new Vite apps on Fedora 44; the addon packages on Debian 13, including Adminer and phpMyAdmin |
| Should work | RHEL-family and Ubuntu 24.04+, same package layout; macOS 13+ with Homebrew, installed and run by CI on a Mac |
| Packages | RPM, DEB and AppImage, and the macOS download, built by CI for every tagged release |
| Not planned | Flatpak (a sandbox cannot control host services), Windows |

The command line tool, the control panel, the FTP server, the mail catcher
and the readers are written in Rust, which is what makes the single-file
AppImage and the dependency-free packages possible.

## Contributing

Bug reports and patches are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md).
If something in the panel confused you, that is a bug worth reporting too.

## License and trademarks

LAMPPost is MIT licensed — see [LICENSE](LICENSE). Bundled and used
third-party software, and the trademark notices, are listed in
[THIRD-PARTY.md](THIRD-PARTY.md). Every package also carries
`THIRD-PARTY-LICENSES.txt` with the licence notices of all Rust crates compiled
into the control panel and LAMPPost's other programs.

Short version: XAMPP and Apache Friends are registered trademarks of BitRock.
LAMPPost is an independent project, not affiliated with or endorsed by them,
and contains no XAMPP code. It is inspired by XAMPP's idea and folder layout.
