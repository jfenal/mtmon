PREFIX ?= $(HOME)/.cargo
BINDIR  = $(PREFIX)/bin

.PHONY: all install uninstall clean

all:
	cargo build --release

install: all
	install -Dm755 target/release/mtmon $(DESTDIR)$(BINDIR)/mtmon

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/mtmon

clean:
	cargo clean