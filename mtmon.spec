# Spec file for mtmon (Modern Terminal Monitor).
#
# Build (from a source tarball that includes the ratatui-graphics submodule
# sources, since `cargo package` cannot bundle a private path dependency):
#
#   tar --exclude-vcs --exclude=target -czf mtmon-0.1.0.tar.gz ...
#   rpmbuild -ta mtmon-0.1.0.tar.gz
#
# The build shells out to cargo. crates.io dependencies are resolved from the
# local cargo registry cache (or the network); the ratatui-graphics path
# dependency resolves locally inside the unpacked source tree.

Name:           mtmon
Version:        0.1.0
Release:        1%{?dist}
Summary:        Text-mode system monitor (nmon-inspired) with optional kitty graphics

License:        MIT
URL:            https://github.com/jfenal/mtmon
Source0:        %{name}-%{version}.tar.gz

BuildRequires:  cargo
BuildRequires:  rust

%description
mtmon (Modern Terminal Monitor) is a practical, modern text-mode system
monitor inspired by nmon: CPU, memory, network, NFS, disk, filesystem,
process and kernel panels, CSV capture compatible with nmon, and optional
pixel graphics on terminals that support the kitty protocol.

%prep
%setup -q

%build
# --locked pins the exact dependency versions from Cargo.lock. The ratatui-
# graphics path dependency is present in the source tree, so no crates.io
# lookup is needed for it.
#
# Fedora's rpm environment injects RUSTFLAGS with "-Cdebuginfo=2 -Cstrip=none"
# so debug symbols can be split into a separate -debuginfo subpackage. This
# package ships a single binary and no debuginfo subpackage, so that debug info
# would only bloat the main package. Override RUSTFLAGS to honor the crate's
# [profile.release] strip = true and keep the binary lean.
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTFLAGS='-Copt-level=3 -Ccodegen-units=1 -Cforce-frame-pointers=yes --cap-lints=warn'
cargo build --release --locked

%install
install -Dm755 target/release/%{name} %{buildroot}%{_bindir}/%{name}

%files
%{_bindir}/%{name}

%changelog
* Sun Dec 20 2026 Jerome Fenal <jfenal@redhat.com> - 0.1.0-1
- Initial package.