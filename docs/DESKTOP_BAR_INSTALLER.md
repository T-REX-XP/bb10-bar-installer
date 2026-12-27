# BlackCurrant BAR Installer

The desktop installer lists local BB10 application BARs and sends the selected files to one handset. It uses the stock local update service used by Sachesi. The Rust desktop interface uses FLTK and the Windows release links OpenSSL statically for BB10's legacy TLS. [Sachesi protocol reference](https://github.com/xsacha/Sachesi/blob/465ad3627ef29ec527576d089f5ec4ee5ed98ce7/src/installer.cpp)

The distributions also ship `blackcurrant-barctl` for command-line use and MCP clients. [CLI and MCP guide](DESKTOP_BAR_AUTOMATION.md)

## Install packages

Connect the handset by USB with a data cable. Unlock it and allow its USB network connection. The host needs a working driver for the handset's USB network interface.

Extract the distribution and open `blackcurrant-bar-installer.exe` on Windows or run `./blackcurrant-bar-installer` on Linux or macOS. A Linux graphical session needs the X11 and font libraries described below.

1. Copy your BARs or application ZIP into `packages` beside the executable. The installer shows names, versions, sources, availability, and a preview for packages with a supported manifest PNG icon. Choose another folder if you keep packages elsewhere. Refresh after adding or replacing files.
2. Check the packages you want to send. New packages start unchecked.
3. Use the detected handset or enter its USB IPv4 address. Use **Find handset** to repeat USB discovery after plugging the phone in. If the shortlist produces several matches, select the intended device. Click **Install selected**.
4. Confirm the handset and certificate fingerprint. For first-use trust, use a direct USB link and confirm the address belongs to your phone. Compare with a known fingerprint if available. The tool checks the approved fingerprint before every HTTPS request.
5. If the handset requests a password, enter it when prompted. A handset that grants access without a password continues automatically. The tool uses one challenge response per install attempt. If login fails, check the handset before trying again.
6. The installer checks the handset's installed package IDs and versions before uploading. **Install updates** skips equal or newer installed versions. **Reinstall same version** submits equal versions as well. The handset still decides whether it accepts the BAR. If the inventory check fails, the installer stops before uploading.
7. Follow the active package in the progress area. The upload bar advances as bytes are sent, and installation progress comes from the handset. **Installed** means the device acknowledged the package and the batch. **Unconfirmed** means a request was sent but the installer could not verify the outcome. Check the phone before attempting that package again. **Not submitted** means the batch stopped before its upload began.

This tool installs ordinary application BARs only. BlackCurrant add-on packages are native installer ZIPs and require the firmware project's separate installation workflow.

## Supported input

Use ordinary, device-compatible application BARs from a trusted source. You can group them in subfolders or plain ZIP bundles. The list shows the source of each BAR, including the archive and member name for bundled files. It uses the icon declared in the BAR manifest when available and a generic package icon otherwise. The tool submits the original BAR bytes. The handset enforces signature, version and package policy. One BAR per package ID can be selected in a batch.

The list identifies AutoRoot add-ons as unsupported. Their ZIP recipes and service configuration require the firmware add-on workflow. Firmware, radio and system-patch BARs are also unavailable for selection.

Automatic discovery tries a short list of likely peers on USB-named and IPv4 link-local adapters. It reads passive device information and the certificate fingerprint. Authentication starts only after the user confirms the target for an installation. Manual IPv4 entry covers USB configurations outside the shortlist.

## Prepare an application bundle

1. Build and sign each application BAR using its project toolchain. For BC Messenger, use its native BAR build and signed-artifact checks. [BC Messenger build and signing checks](https://github.com/T-REX-XP/bbm-go/blob/main/docs/BUILD.md)
2. Copy the finished BAR files into a staging directory such as `dist/my-apps`. Subfolders can group applications. The packer also accepts plain ZIPs of application BARs and brings their members into the new bundle. Use packages you can redistribute.
3. Run the packer from the repository root.

```sh
python package_distro.py \
  --packages dist/my-apps --output dist/app-bundle
```

The output contains `blackcurrant-app-bundle.zip` and `SHA256SUMS`. Copy the ZIP into the installer's `packages` directory and refresh. The packer validates application metadata and retains the original BAR bytes. The handset verifies the signatures and install policy.

Bump each changed application's BAR version in its native descriptor before building and signing. Pass `--previous-bundle /path/to/previous/blackcurrant-app-bundle.zip` when packaging a release to reject changed BARs with the same or a lower version.

VoLTE has been withdrawn. Release packaging rejects its BAR by manifest identity, including copies renamed or placed inside an input ZIP.

To package an installer with the same application set, pass the target platform and its built executable. The Linux archive preserves the executable permission.

```sh
python package_distro.py \
  --platform linux-x64 --binary target/release/bb10-bar-installer \
  --packages dist/my-apps --output dist/blackcurrant-linux
```

Use `windows-x64` and the Windows EXE path for a Windows ZIP, or `macos-arm64` for a macOS tarball. Pass `--licenses` with the directory of third-party notices when packaging a distributable build. Omit `--packages` for the installer with an empty `packages` folder.

## Build from source

Run Cargo from the repository root so it uses the crate's Windows linker configuration. Keep `Cargo.lock` with the source to reproduce the dependency selections.

The Windows build uses the Rust `x86_64-pc-windows-gnu` target, a recent x64 MinGW-w64 GCC with UCRT, and the static OpenSSL libraries from the MSYS2 UCRT64 package. Use a GCC toolchain that provides the `stat64` symbol required by the pinned FLTK bundle. GCC 16.2.0 from WinLibs provides it. Set `OPENSSL_DIR` to the UCRT64 prefix with `include\openssl`, `lib\libssl.a`, and `lib\libcrypto.a`. Cargo downloads the pinned static FLTK libraries at build time. [MSYS2 OpenSSL package](https://packages.msys2.org/packages/mingw-w64-ucrt-x86_64-openssl)

```powershell
cd <installer-repository>
rustup target add x86_64-pc-windows-gnu
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = (Get-Command gcc.exe).Source
$env:OPENSSL_DIR = 'C:\msys64\ucrt64'
$env:OPENSSL_NO_VENDOR = '1'
$env:OPENSSL_STATIC = '1'
cargo build --locked --release --target x86_64-pc-windows-gnu
cargo test --locked --release --target x86_64-pc-windows-gnu
```

On Linux, build with the distro OpenSSL development package and the FLTK X11, font and drawing libraries. Install the matching OpenSSL runtime and the FLTK-linked desktop libraries on the machine that runs the installer. To build OpenSSL with Cargo instead, omit `OPENSSL_NO_VENDOR` and install a C toolchain, Perl and GNU Make. Use the same Cargo build on macOS with the Xcode command-line tools and OpenSSL build prerequisites. [FLTK platform prerequisites](https://fltk-rs.github.io/fltk-rs/) · [OpenSSL build prerequisites](https://docs.rs/openssl/latest/openssl/#vendored)

For the Debian 12 x64 build, install its runtime libraries with:

```sh
sudo apt install libx11-6 libxinerama1 libxcursor1 libxfixes3 \
  libpango-1.0-0 libcairo2 libpangocairo-1.0-0 libssl3
```

```sh
cd <installer-repository>
OPENSSL_NO_VENDOR=1 cargo build --locked --release
```

## Verification

```sh
cargo test --locked --release
```

For handset acceptance, use a known signed BAR on an authorized BB10 over USB. Record the installer revision, Windows version, handset model and OS, BAR identity and version, device acknowledgement and independently verified on-device version or launch. Include a second valid BAR left unselected and confirm it was not installed. Keep passwords and session data out of evidence.
