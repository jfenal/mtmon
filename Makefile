PREFIX ?= $(HOME)/.cargo
BINDIR  = $(PREFIX)/bin

# Version from the root Cargo.toml (names the rpm source tarball).
VERSION := $(shell sed -n 's/^version[[:space:]]*=[[:space:]]*"\(.*\)"/\1/p' Cargo.toml | head -1)

.PHONY: all install uninstall clean rpm

all:
	cargo build --release

install: all
	install -Dm755 target/release/mtmon $(DESTDIR)$(BINDIR)/mtmon

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/mtmon

clean:
	cargo clean

# Build an .rpm for the Fedora/RHEL family. Requires rpmbuild (rpm-build),
# cargo and rust on the host. Output: target/rpm/RPMS/<arch>/mtmon-*.rpm
#
# `cargo package` cannot supply Source0 because ratatui-graphics is a private
# path dependency (cargo would rewrite it to a crates.io requirement). Instead
# we tar up the source tree -- submodule sources included, VCS metadata and
# target/ excluded -- and build that with rpmbuild.
rpm:
	rm -rf target/rpm-stage
	mkdir -p target/rpm-stage/mtmon-$(VERSION)
	tar --exclude-vcs --exclude=target -cf - . | tar -xf - -C target/rpm-stage/mtmon-$(VERSION)
	mkdir -p target/rpm/BUILD target/rpm/RPMS target/rpm/SOURCES target/rpm/SPECS target/rpm/SRPMS
	tar -czf target/rpm/SOURCES/mtmon-$(VERSION).tar.gz -C target/rpm-stage mtmon-$(VERSION)
	rm -rf target/rpm-stage
	cp mtmon.spec target/rpm/SPECS/
	rpmbuild --define "_topdir $(CURDIR)/target/rpm" -bb target/rpm/SPECS/mtmon.spec
	@echo
	@echo "Built: $$(ls target/rpm/RPMS/*/*.rpm)"