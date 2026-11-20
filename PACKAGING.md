<!-- Modified for ode in 2026; derived from iamb. See NOTICE for attribution. -->
# Notes For Package Maintainers

## Linking Against System Packages

The default Cargo features for __ode__ will bundle SQLite. Package maintainers
may want to link against the system's native SQLite instead. To do so, you'll
want to build without the default features, and explicitly add back in `desktop`
(assuming you want notifications and native file picking):

```
% cargo build --release --no-default-features --features=desktop
```

## Release Optimization

Standard release builds use optimization level 2, ThinLTO, one codegen unit,
symbol stripping, and panic unwinding:

```
% cargo build --release --locked
```

The `release-lto` profile additionally enables full LTO:

```
% cargo build --profile release-lto
```

Note that this [can fail][ring-lto] in some build environments if both Clang
and GCC are present.

## Automated Packages

The Binaries and Release workflows use Rust 1.96.1 and build the default desktop
features on native runners: Ubuntu 24.04 for x86-64 and ARM64 GNU/Linux, macOS 15
for Intel and Apple Silicon, and Windows for x86-64 MSVC. Linux artifacts use
glibc rather than musl, allowing the native desktop file picker to retain its
Wayland integration. Linux build dependencies include `build-essential`,
`pkg-config`, `libwayland-dev`, and `libxkbcommon-dev`.

Each target produces a binary and a `.tar.gz` archive. Both Linux targets also
produce Debian and RPM packages. The archive is checked against the already-built
executable; packaging tools select the root `ode` package explicitly so test
workspace members cannot change the selected application. Binaries use the
`release` profile; tagged releases use `release-lto`.

## Documentation

In addition to the compiled binary, there are other files in the repo that
you'll want to install as part of a package:

<!-- Please keep in sync w/ the `deb`/`generate-rpm` sections of `Cargo.toml` -->
| Repository Path         | Installed Path (may vary per OS)                |
| ----------------------- | ----------------------------------------------- |
| /ode.desktop           | /usr/share/applications/ode.desktop            |
| /config.example.toml    | /usr/share/ode/config.example.toml             |
| /config.full.toml       | /usr/share/ode/config.full.toml                |
| /docs/ode.svg          | /usr/share/icons/hicolor/scalable/apps/ode.svg |
| /docs/ode.1            | /usr/share/man/man1/ode.1                      |
| /docs/ode.5            | /usr/share/man/man5/ode.5                      |
| /docs/ode.metainfo.xml | /usr/share/metainfo/ode.metainfo.xml           |

[ring-lto]: https://github.com/briansmith/ring/issues/1444
[rustls]: https://crates.io/crates/rustls
