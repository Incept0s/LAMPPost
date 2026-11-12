# Contributing

Thanks for taking a look. This is a small spare-time project, so the rules are
short.

## Reporting a bug

Open an issue and include:

* your distribution and version (`cat /etc/os-release`) and desktop (GNOME, KDE, …)
* what you did and what happened instead
* the panel's log (the bottom half of the window) and, if it is about a
  module, the relevant file from `/opt/lamppost/*/logs/` - for a database
  instance `/opt/lamppost/databases/<name>/logs/`, for an app
  `/opt/lamppost/apps/<name>/logs/app.log`

If the control panel confused you or a message was unclear, that is worth an
issue too. Bad wording is a bug.

## Sending a patch

1. `make lint` and `make test` must pass (`bash -n` and `shellcheck` for the
   installer and the tests, clippy and the unit tests of the Rust programs,
   then the functional tests in `tests/`).
2. Test on a real Fedora or Debian machine and say in the pull request what
   you tested.
3. Match the surrounding style: plain Rust (plain bash for `install.sh` and
   `uninstall.sh`), no new dependencies, comments that explain *why* rather
   than what. A change to what a command prints or does comes with a test.
4. One change per pull request.

## Things that are welcome

* More database engines for lamppost-db: one more case in
  `tools/src/bin/lamppost-db/engines.rs`, and its checks in
  `tests/container/databases.sh`.

* Support for more distributions: add the paths to `tools/src/distro.rs` and
  `src/distro.sh` (the installer's copy; `tests/cli.sh` checks that both
  agree) and the package names to `install.sh` and `panel/src/packages.rs`.
* Translations of the control panel.
* Testing on RHEL-family and Ubuntu systems.

## Things that are out of scope

* Bundling Apache, MariaDB or PHP. LAMPPost deliberately uses the
  distribution's packages. The documented exceptions are MySQL and MongoDB
  (official images in rootless Podman, because no distribution package can be
  used) and the optional official Node.js builds of the Apps addon.
* Anything that needs a permanent root helper or a passwordless polkit rule.
* Windows support.

## Development

```bash
git clone https://github.com/Incept0s/lamppost.git
cd lamppost
./install.sh            # installs into /opt/lamppost
./install.sh --with-db --with-node   # with both addons
make lint               # before every commit
make test               # the functional tests (tests/*.sh), no root needed
make test-containers MODULES=1 PHP=1   # also with real servers, on Fedora, Debian, Ubuntu
make rpm                # build an RPM locally
make deb                # build a .deb (uses a Debian container when needed)
make appimage           # build an AppImage
```

The control panel can be run straight from the source tree, against the
installed instance:

```bash
cd panel && cargo run --release
```

Rust 1.88 or newer is needed. Distribution packages of the servers are never
bundled - if you need a different Apache or PHP, install it with your package
manager and LAMPPost will use it.
