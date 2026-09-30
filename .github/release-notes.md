LAMPPost 2.0 adds two optional addons, each a package of its own. Without them LAMPPost works exactly as 1.0.

## lamppost-db: database instances

A **Databases** tab and `lamppost db`: as many database instances as you like, each in its own folder with its own port on 127.0.0.1.

| Engine | How it runs | First port |
|--------|-------------|------------|
| PostgreSQL | your distribution's server, as your user | 5432 |
| SQLite | a file, no server | – |
| MariaDB | more servers next to LAMPPost's own (which is not touched) | 3307 |
| MySQL | official `mysql:8.4` image in rootless Podman | 3308 |
| MongoDB | official `mongo:8` image in rootless Podman | 27017 |

* Automatic ports, autostart, removal into a trash folder instead of deleting.
* **Backups and restore** with one click - the current state is backed up before every restore, so it can be undone.
* **Admin**: phpMyAdmin for MariaDB instances, Adminer for PostgreSQL, SQLite and MySQL, mongosh for MongoDB.

MySQL and MongoDB are the one exception to "distribution packages only": MySQL conflicts with MariaDB as a package and Debian does not ship it, MongoDB is in neither Fedora nor Debian. Podman is only a recommended package.

## lamppost-node: Vite and npm dev servers

An **Apps** tab and `lamppost app`:

* **New app** creates a Vite project from a template (React, Vue, Svelte, Preact, Solid, Lit or plain, each also with TypeScript), installs it and starts it.
* **Add packages** from a text field (`react-router @tanstack/react-query`), or a plain `npm install`.
* **Node.js versions**: the distribution's side-by-side versions (Fedora: 20, 22, 24) or official builds from nodejs.org, checksum-verified. Each app picks its version, or follows a default you choose.
* LAMPPost checks the project's Vite against its Node.js before starting and says clearly what is missing.

## Also in 2.0

* The web dashboard and the Help dialog list the addons' databases and apps.
* The control panel no longer closes itself on desktops without a tray icon area (for example GNOME without the AppIndicator extension).
* The title bar also counts running databases and apps; narrow windows no longer overlap.
* Lighter when idle: the window redraws only when something changed, and on a laptop running on battery LAMPPost checks less often (Config › Power: On battery, Always or Never).
* `uninstall.sh` also stops the addons' servers.

## Install

| Format | Install |
|--------|---------|
| RPM (Fedora 43+) | `sudo dnf install ./lamppost-2.0-*.rpm ./lamppost-db-2.0-*.rpm ./lamppost-node-2.0-*.rpm` then `lamppost-setup` |
| DEB (Debian 13+, Ubuntu 24.04+) | `sudo apt install ./lamppost_2.0_*.deb ./lamppost-db_2.0_all.deb ./lamppost-node_2.0_all.deb` then `lamppost-setup` |
| AppImage | as before; it does not include the addons yet |

The addons are optional: install only the ones you want.

**Updating from 1.0:** no uninstall, no setup - install the 2.0 package over 1.0. It updates the program files in `/opt/lamppost` by itself and keeps your configuration, websites and databases; running modules keep running, and an open control panel offers to restart. AppImage users run the new AppImage once with `--update`.
