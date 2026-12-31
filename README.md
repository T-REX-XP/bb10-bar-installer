# BlackCurrant Installer

Standalone Rust desktop app with separate **Online modules** and **BAR installer** tabs. Online modules opens by default and lists each module's icon, short description and version. In the BAR tab, choose one `.bar` file and install it on a BlackBerry 10 handset over the USB device connection. The CLI/MCP server shares its BAR validation and handset transport core.

The Online modules tab reads the [BC Manager community registry](https://github.com/T-REX-XP/bc-manager/blob/main/registry/registry.json). An entry marked `installable` needs a versioned HTTPS ZIP artifact with a byte size and SHA-256. The desktop app verifies the downloaded size, hash, and AutoRoot `Package-Id`, then uses a previously trusted root SSH host key and a user-selected private key to call `/var/rootdata/installer` on an existing AutoRoot v4 handset. `ssh` and `scp` must be installed locally. The current registry entry is `source-only` and has no artifact, so it appears in the list but cannot be installed.

## Build and test

Install Rust, Python 3 and the platform build dependencies for FLTK and vendored OpenSSL. Run from this repository root:

```sh
cargo test --locked --no-default-features
cargo build --locked --no-default-features --bin blackcurrant-barctl
python test_automation.py target/debug/blackcurrant-barctl
cargo build --locked --release --bins
```

On Windows, append `.exe` to the smoke test path. See [desktop instructions](docs/DESKTOP_BAR_INSTALLER.md) and [CLI/MCP instructions](docs/DESKTOP_BAR_AUTOMATION.md).

## Distributions

The [release workflow](.github/workflows/release.yml) tests and builds on Linux x64, Windows x64 and macOS arm64. Pushes to `main` and manual workflow runs publish three platform archives and `SHA256SUMS` with the version `2026.12.27.<GitHub run number>`. Pull requests build artifacts without publishing a release. Each archive contains one desktop installer executable. The CLI remains available from source.

To package locally, run:

```sh
python package_distro.py --platform linux-x64 --binary target/release/bb10-bar-installer --output dist
```

Choose `windows-x64` or `macos-arm64` for the other platforms. Optional `--packages PATH` bundles distributable application BARs. The packer checks their manifests and can compare BAR version bumps against `--previous-bundle PATH`.
