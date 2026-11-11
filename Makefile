# LAMPPost - development helpers.
# Users do not need make: ./install.sh does everything.

VERSION := 2.0
NAME    := lamppost
TARBALL := $(NAME)-$(VERSION).tar.gz
TOPDIR  := $(CURDIR)/rpmbuild
ADDON_SCRIPTS := $(wildcard addons/*/bin/* addons/*/engines/*.sh)
# tests/in-containers.sh is the runner for the others, not a test itself
TESTS := $(filter-out tests/in-containers.sh,$(wildcard tests/*.sh))
# run as root inside a throw-away container only (see their headers)
CONTAINER_TESTS := $(wildcard tests/container/*.sh)

.PHONY: help install uninstall lint test test-containers panel tools tarball rpm deb appimage macos dist clean

help:
	@echo "make install    - install LAMPPost from this source tree (./install.sh)"
	@echo "make uninstall  - remove LAMPPost (keeps /opt/lamppost)"
	@echo "make lint       - check the shell scripts, clippy for the Rust programs"
	@echo "make test       - functional tests in a throw-away folder (tests/*.sh)"
	@echo "make test-containers - the same on Fedora, Debian and Ubuntu, like CI (needs podman)"
	@echo "make panel      - build the control panel (cargo build --release)"
	@echo "make tools      - build the FTP server, mail catcher and readers (tools/)"
	@echo "make rpm        - build an RPM into rpmbuild/RPMS/"
	@echo "make deb        - build a .deb into dist/ (uses a Debian container when needed)"
	@echo "make appimage   - build an AppImage into dist/"
	@echo "make macos      - build the macOS download into dist/ (on a Mac)"
	@echo "make dist       - build all three packages"
	@echo "make clean      - remove build output"

install:
	./install.sh

uninstall:
	./uninstall.sh

lint:
	bash -n install.sh uninstall.sh src/distro.sh src/addon-lib.sh src/php-versions.sh $(ADDON_SCRIPTS) $(TESTS) $(CONTAINER_TESTS) tests/in-containers.sh
	cd panel && cargo build --release --quiet
	cd tools && cargo clippy --release --quiet --all-targets -- -D warnings && cargo test --release --quiet
	@if command -v shellcheck >/dev/null; then \
	    shellcheck -S warning -x install.sh uninstall.sh src/distro.sh src/addon-lib.sh src/php-versions.sh $(ADDON_SCRIPTS) $(TESTS) $(CONTAINER_TESTS) tests/in-containers.sh; \
	else echo "shellcheck not installed - skipped"; fi
	@if command -v php >/dev/null; then \
	    php -l htdocs/index.php > /dev/null && php -l htdocs/dashboard/index.php > /dev/null && \
	    php -l htdocs/dashboard/mail.php > /dev/null && echo "PHP syntax ok"; \
	else echo "php not installed - skipped"; fi
	@echo "lint ok"

# start -> check -> stop of what can run without an installation; CI runs
# this on Fedora, Debian, Ubuntu and macOS (where "bash" is Homebrew's: the
# tests' own #!/bin/bash would be macOS's bash 3.2)
test: tools
	@for t in $(TESTS); do echo "== $$t"; bash $$t || exit 1; done

# add MODULES=1 for tests/container/modules.sh, PHP=1 for tests/container/php-versions.sh
# (slow: they install LAMPPost)
test-containers:
	tests/in-containers.sh $(if $(MODULES),--modules) $(if $(PHP),--php)

tarball:
	@mkdir -p $(TOPDIR)/SOURCES
	git archive --format=tar.gz --prefix=$(NAME)-$(VERSION)/ \
	    -o $(TOPDIR)/SOURCES/$(TARBALL) HEAD 2>/dev/null || \
	  tar --exclude-vcs --exclude=rpmbuild --transform 's,^\.,$(NAME)-$(VERSION),' \
	      -czf $(TOPDIR)/SOURCES/$(TARBALL) .
	@echo "$(TOPDIR)/SOURCES/$(TARBALL)"

rpm: tarball
	rpmbuild --define "_topdir $(TOPDIR)" -bb packaging/$(NAME).spec
	@find $(TOPDIR)/RPMS -name "*.rpm"

panel:
	cd panel && cargo build --release

# the tests run these; LAMPPOST_TOOLS=<folder> uses binaries built elsewhere
# (CI and tests/in-containers.sh build static ones once for every distribution)
tools:
	@if [ -n "$$LAMPPOST_TOOLS" ]; then echo "tools from $$LAMPPOST_TOOLS"; \
	else cd tools && cargo build --release; fi

deb: panel tools
	@if command -v dpkg-deb >/dev/null; then \
	    packaging/build-deb.sh $(VERSION); \
	else \
	    echo "not a Debian system - building in a container"; \
	    podman run --rm -v $(CURDIR):/src:Z -w /src docker.io/library/debian:13 sh -c \
	      'apt-get update -qq && apt-get install -y -qq --no-install-recommends build-essential dpkg-dev curl ca-certificates python3 >/dev/null && \
	       curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable >/dev/null 2>&1 && \
	       . $$HOME/.cargo/env && CARGO_TARGET_DIR=/tmp/target packaging/build-deb.sh $(VERSION)'; \
	fi

appimage: panel tools
	packaging/build-appimage.sh $(VERSION)

macos:
	packaging/build-macos.sh $(VERSION)

dist: rpm deb appimage
	@ls -lh dist/ rpmbuild/RPMS/*/*.rpm 2>/dev/null

clean:
	rm -rf $(TOPDIR) dist build panel/target tools/target
