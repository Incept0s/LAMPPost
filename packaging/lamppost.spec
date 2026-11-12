%global appname lamppost
# the Rust binary is stripped at build time; no -debuginfo/-debugsource packages
%global debug_package %{nil}

Name:           lamppost
Version:        2.0
Release:        1%{?dist}
Summary:        An XAMPP-style local web stack built on Fedora's own packages

License:        MIT
URL:            https://github.com/Incept0s/lamppost
Source0:        %{name}-%{version}.tar.gz

# the control panel, the FTP server and the mail catcher are Rust programs,
# so the package is architecture specific
BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  make
BuildRequires:  python3

# the stack LAMPPost starts for you
Requires:       httpd
Requires:       mod_ssl
Requires:       php-fpm
Requires:       php-cli
Requires:       php-mysqlnd
Requires:       php-gd
Requires:       php-mbstring
Requires:       php-intl
Requires:       php-xml
Requires:       php-pecl-zip
Requires:       php-sodium
Requires:       mariadb-server
Requires:       mariadb
Requires:       phpMyAdmin
Requires:       tomcat
Requires:       tomcat-webapps
Requires:       tomcat-admin-webapps
# the setup script
Requires:       polkit
# runuser: an update brings the user's /opt/lamppost up to date as that user
Requires(posttrans): util-linux
Requires:       iproute
Requires:       openssl
Requires:       bash

%description
LAMPPost gives you an XAMPP-style workflow on Fedora: one window with Start and
Stop buttons for Apache, MariaDB, an FTP server, a mail catcher and Tomcat,
plus an htdocs folder for your PHP files and the familiar XAMPP folder layout.

Unlike XAMPP it ships no Apache, PHP, MariaDB or Tomcat of its own. It starts
Fedora's packages with its own configuration in /opt/lamppost, so your local
server is always the up-to-date, security-patched software from your
distribution. Only the small FTP server and the mail catcher are LAMPPost's
own (Rust programs, listening on this computer only). Every module runs as
your own user, so starting and stopping never needs a password.

This package installs the program files. Run "lamppost-setup" once as your
normal user to create your personal instance in /opt/lamppost.

%package db
Summary:        Database instances for LAMPPost: PostgreSQL, SQLite, MariaDB, Valkey, MySQL, MongoDB
Requires:       lamppost >= %{version}
Requires:       postgresql-server
Requires:       postgresql
Requires:       sqlite
Recommends:     mariadb-server
Recommends:     valkey
# MySQL and MongoDB run in rootless Podman containers (no Fedora package)
Recommends:     podman
# Adminer (the Admin button for PostgreSQL) needs PHP's PostgreSQL support
Recommends:     php-pgsql

%description db
Adds a Databases tab and "lamppost db" to LAMPPost: as many database
instances as you like, each in its own folder with its own port. PostgreSQL,
SQLite and extra MariaDB servers run from Fedora's packages as your user;
MySQL and MongoDB, which Fedora does not package, run their official images
in rootless Podman. Everything listens on 127.0.0.1 only.

%package node
Summary:        Vite and npm dev servers for LAMPPost
Requires:       lamppost >= %{version}
Requires:       nodejs
Requires:       npm
# official Node.js builds from nodejs.org: download and unpack
Requires:       curl
Requires:       xz

%description node
Adds an Apps tab and "lamppost app" to LAMPPost: register Vite (React, Vue,
...) and other npm projects, and start, stop and watch their dev servers
next to the rest of the stack, with Fedora's Node.js - or a newer one from
Fedora's side-by-side packages or from nodejs.org.

%prep
%autosetup -n %{name}-%{version}

%build
# the control panel (fonts and icons are baked into the binary)
cd panel
cargo build --release
cd ..
# the command line tool, the FTP server, the mail catcher and the readers
cd tools
cargo build --release
cd ..
# licence notices of the crates compiled into these programs
python3 packaging/third-party-licenses.py THIRD-PARTY-LICENSES.txt

%install
install -d %{buildroot}%{_datadir}/%{appname}
cp -a src templates htdocs assets install.sh uninstall.sh README.md LICENSE THIRD-PARTY.md \
      %{buildroot}%{_datadir}/%{appname}/
install -Dpm0755 panel/target/release/lamppost-control \
      %{buildroot}%{_datadir}/%{appname}/panel/lamppost-control
for tool in lamppost lamppost-ftpd mail-catcher lamppost-mail lamppost-logs; do
    install -Dpm0755 tools/target/release/$tool %{buildroot}%{_datadir}/%{appname}/tools/$tool
done
install -Dpm0755 packaging/lamppost-setup %{buildroot}%{_bindir}/lamppost-setup
install -Dpm0644 packaging/50-lamppost.conf %{buildroot}%{_sysconfdir}/sysctl.d/50-lamppost.conf
install -Dpm0644 assets/lamppost.svg \
      %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/%{appname}.svg
# the addons (subpackages); /opt/lamppost/addons/<addon> links here
install -d %{buildroot}%{_datadir}/%{appname}/addons
cp -a addons/db addons/node %{buildroot}%{_datadir}/%{appname}/addons/
for addon in db node; do
    install -Dpm0755 tools/target/release/lamppost-$addon %{buildroot}%{_datadir}/%{appname}/addons/$addon/bin/lamppost-$addon
done

%post
# ports from 21 upwards for normal programs (see the file for details)
/usr/lib/systemd/systemd-sysctl %{_sysconfdir}/sysctl.d/50-lamppost.conf >/dev/null 2>&1 || :

# After the whole transaction (so addons installed with it are there too):
# a first installation still needs lamppost-setup; an update brings the
# program files in the user's /opt/lamppost up to date by itself - as that
# user, without a password, keeping configuration and data.
%posttrans
if [ -x /opt/lamppost/lamppost ]; then
    owner=$(stat -c %%U /opt/lamppost)
    if [ "$owner" != root ] && id "$owner" >/dev/null 2>&1; then
        echo "Updating LAMPPost in /opt/lamppost (for $owner)..."
        runuser -l "$owner" -c '/usr/share/lamppost/install.sh --update' >/dev/null 2>&1 ||
            echo "Could not update /opt/lamppost - run lamppost-setup as $owner."
    fi
else
    cat <<'EOM'

LAMPPost is installed. Run this once as your normal user (not with sudo):

    lamppost-setup

It creates your instance in /opt/lamppost and adds LAMPPost to the app grid.

EOM
fi

%postun
if [ $1 -eq 0 ]; then
    sysctl -q -w net.ipv4.ip_unprivileged_port_start=1024 >/dev/null 2>&1 || :
fi

# /opt/lamppost belongs to the user who ran lamppost-setup. If it is there
# already, link the addon in (otherwise lamppost-setup does it later).
%define link_addon() \
if [ -d /opt/lamppost ] && [ ! -e /opt/lamppost/addons/%1 ]; then \
    install -d -o "$(stat -c %%u /opt/lamppost)" -g "$(stat -c %%g /opt/lamppost)" /opt/lamppost/addons \
    ln -s %{_datadir}/%{appname}/addons/%1 /opt/lamppost/addons/%1 \
    chown -h "$(stat -c %%u /opt/lamppost)":"$(stat -c %%g /opt/lamppost)" /opt/lamppost/addons/%1 \
fi \
%{nil}

%define unlink_addon() \
if [ $1 -eq 0 ] && [ -L /opt/lamppost/addons/%1 ]; then \
    rm -f /opt/lamppost/addons/%1 \
fi \
%{nil}

%post db
%link_addon db

%postun db
%unlink_addon db

%post node
%link_addon node

%postun node
%unlink_addon node

%files
%license LICENSE THIRD-PARTY-LICENSES.txt
%doc README.md THIRD-PARTY.md
%{_datadir}/%{appname}/
%exclude %{_datadir}/%{appname}/addons
%{_bindir}/lamppost-setup
%config(noreplace) %{_sysconfdir}/sysctl.d/50-lamppost.conf
%{_datadir}/icons/hicolor/scalable/apps/%{appname}.svg

%files db
%dir %{_datadir}/%{appname}/addons
%{_datadir}/%{appname}/addons/db/

%files node
%dir %{_datadir}/%{appname}/addons
%{_datadir}/%{appname}/addons/node/

%changelog
* Wed Sep 30 2026 Incept0s <noreply@users.noreply.github.com> - 2.0-1
- New optional subpackages lamppost-db (database instances) and
  lamppost-node (Vite and npm dev servers)

* Sat Sep 26 2026 Incept0s <noreply@users.noreply.github.com> - 1.0-1
- First public release
