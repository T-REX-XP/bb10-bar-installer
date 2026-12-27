# BlackCurrant BAR Installer

Standalone Rust desktop installer and `blackcurrant-barctl` CLI/MCP server for ordinary BlackBerry 10 application BARs. The GUI, CLI and MCP server share the same validation and handset transport core.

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

The [release workflow](.github/workflows/release.yml) tests and builds on Linux x64, Windows x64 and macOS arm64. Pushes to `main` and manual workflow runs publish three platform archives and `SHA256SUMS` with the version `2026.12.27.<GitHub run number>`. Pull requests build artifacts without publishing a release. The archive includes the desktop executable, CLI executable, instructions and an empty `packages` directory. Add ordinary application BARs separately.

To package locally, run:

```sh
python package_distro.py --platform linux-x64 --binary target/release/bb10-bar-installer --cli-binary target/release/blackcurrant-barctl --output dist
```

Choose `windows-x64` or `macos-arm64` for the other platforms. Optional `--packages PATH` bundles distributable application BARs. The packer checks their manifests and can compare BAR version bumps against `--previous-bundle PATH`.
