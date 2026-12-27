#!/usr/bin/env python3
"""Prepare a plain application BAR bundle and optionally a portable distro."""

import argparse
from contextlib import contextmanager
import gzip
import hashlib
from pathlib import Path, PurePosixPath
import shutil
import stat
import sys
import tarfile
import tempfile
import zipfile


MANIFEST = "META-INF/MANIFEST.MF"
BAR_LIMIT = 256 * 1024**2
BUNDLE_LIMIT = 1024**3
MANIFEST_LIMIT = 4 * 1024**2
APP_BUNDLE = "blackcurrant-app-bundle.zip"
BRAND = "blackcurrant-bar-installer"
WITHDRAWN_BAR_NAMES = {"cloud.futurein.blackcurrant.patch.volte"}
WITHDRAWN_BAR_IDS = {"testdev_patch_volted6994893"}


def safe_name(name):
    parts = name.rstrip("/").split("/")
    if "\\" in name or any(
        part in ("", ".", "..") or ":" in part or any(ord(char) < 32 for char in part)
        for part in parts
    ):
        raise ValueError(f"Unsafe archive path {name!r}")
    return PurePosixPath(*parts)


def manifest_fields(payload):
    fields = {}
    current = None
    for line in payload.decode("utf-8-sig").splitlines():
        if line.startswith(" ") and current:
            fields[current] += line[1:]
            continue
        current = None
        key, separator, value = line.partition(":")
        key = key.strip().lower()
        if key == "archive-asset-name":
            break
        known_field = key in {
            "package-type", "package-id", "package-version", "package-name",
            "application-name", "system-type",
        } or key.startswith("patch-package-")
        if not separator or not known_field:
            continue
        if key in fields:
            raise ValueError("Duplicate BAR manifest field")
        fields[key] = value.strip()
        current = key
    return fields


def validate_bar(path):
    with zipfile.ZipFile(path) as archive:
        manifests = [entry for entry in archive.infolist() if entry.filename == MANIFEST]
        if len(manifests) != 1 or manifests[0].file_size > MANIFEST_LIMIT:
            raise ValueError("Missing, duplicate or oversized BAR manifest")
        with archive.open(manifests[0]) as manifest:
            data = manifest.read(MANIFEST_LIMIT + 1)
            if len(data) > MANIFEST_LIMIT:
                raise ValueError("Oversized BAR manifest")
    fields = manifest_fields(data)
    if (fields.get("package-type", "").lower() != "application"
            or "system-type" in fields or any(key.startswith("patch-package-") for key in fields)):
        raise ValueError("Only ordinary application BARs can go in a bundle")
    if not (fields.get("package-id") and fields.get("package-version")
            and (fields.get("application-name") or fields.get("package-name"))):
        raise ValueError("BAR manifest lacks a package ID, name or version")
    return fields


def linked(path):
    return path.is_symlink() or getattr(path, "is_junction", lambda: False)()


def package_files(root):
    if linked(root) or not root.is_dir():
        raise ValueError("Choose a regular packages directory")
    for child in sorted(root.iterdir()):
        if linked(child):
            raise ValueError(f"Links are unsupported: {child}")
        if child.name.upper() in ("MANIFEST", "MANIFEST.IN"):
            raise ValueError(f"AutoRoot or unsupported package manifest: {child}")
        if child.is_dir():
            yield from package_files(child)
        elif child.is_file() and child.suffix.lower() in (".bar", ".zip"):
            yield child


def zip_entries(archive):
    entries = archive.infolist()
    if len(entries) > 4096:
        raise ValueError("Too many entries in the input ZIP")
    seen = set()
    for entry in entries:
        name = safe_name(entry.filename)
        mode = stat.S_IFMT(entry.external_attr >> 16)
        if entry.flag_bits & 1 or mode not in (0, stat.S_IFREG, stat.S_IFDIR):
            raise ValueError(f"Unsupported encrypted or special ZIP entry {name}")
        key = name.as_posix().casefold()
        if key in seen:
            raise ValueError(f"Duplicate ZIP path {name}")
        seen.add(key)
        if name.name.upper() in ("MANIFEST", "MANIFEST.IN"):
            raise ValueError(f"AutoRoot or unsupported package manifest: {name}")
        if not entry.is_dir() and name.suffix.lower() == ".bar":
            yield name, entry


def zip_info(name, mode=0o644):
    entry = zipfile.ZipInfo(name, (2000, 1, 1, 0, 0, 0))
    entry.create_system = 3
    entry.external_attr = ((stat.S_IFDIR if name.endswith("/") else stat.S_IFREG) | mode) << 16
    entry.compress_type = zipfile.ZIP_DEFLATED
    return entry


def add_zip_file(archive, name, source, mode=0o644):
    with archive.open(zip_info(name, mode), "w") as destination, source.open("rb") as file:
        shutil.copyfileobj(file, destination, 256 * 1024)


def versioned_bars(bundle):
    """Index the BAR release bytes by package identity and numeric version."""
    indexed = {}
    total = 0
    with zipfile.ZipFile(bundle) as archive:
        for name, entry in zip_entries(archive):
            total += entry.file_size
            if entry.file_size > BAR_LIMIT or total > BUNDLE_LIMIT:
                raise ValueError("Bundle exceeds the package size limit")
            with tempfile.TemporaryDirectory() as temporary:
                path = Path(temporary) / "app.bar"
                with archive.open(entry) as source, path.open("wb") as target:
                    shutil.copyfileobj(source, target, 256 * 1024)
                fields = validate_bar(path)
                with path.open("rb") as source:
                    digest = hashlib.file_digest(source, "sha256").digest()
            package_id = fields["package-id"]
            parts = fields["package-version"].split(".")
            if len(parts) > 4 or any(not part.isascii() or not part.isdecimal() for part in parts):
                raise ValueError(f"{name}: version must have up to four numeric components")
            version = (*map(int, parts), *((0,) * (4 - len(parts))))
            if package_id in indexed:
                raise ValueError(f"{name}: duplicate package ID in versioned bundle")
            indexed[package_id] = (name, version, digest)
    return indexed


def check_version_bumps(previous, current):
    old_bars = versioned_bars(previous)
    for package_id, (name, version, digest) in versioned_bars(current).items():
        old = old_bars.get(package_id)
        if old is not None and digest != old[2] and version <= old[1]:
            raise ValueError(f"{name}: changed BAR must have a newer version than {old[0]}")


def pack_apps(packages, output):
    count = 0
    total = 0
    seen = set()

    def add(archive, name, path):
        nonlocal count, total
        size = path.stat().st_size
        key = name.as_posix().casefold()
        if key in seen:
            raise ValueError(f"Duplicate output path {name}")
        if size > BAR_LIMIT or total + size > BUNDLE_LIMIT or count >= 4096:
            raise ValueError("Bundle exceeds the package count or size limit")
        fields = validate_bar(path)
        if (fields.get("package-name", "").casefold() in WITHDRAWN_BAR_NAMES
                or fields["package-id"].casefold() in WITHDRAWN_BAR_IDS):
            raise ValueError(f"{name}: withdrawn VoLTE BAR cannot be bundled")
        add_zip_file(archive, name.as_posix(), path)
        seen.add(key)
        count += 1
        total += size

    with zipfile.ZipFile(output, "w") as bundle:
        if packages is None:
            return count
        for path in package_files(packages):
            name = safe_name(path.relative_to(packages).as_posix())
            try:
                if path.suffix.lower() == ".bar":
                    add(bundle, name, path)
                    continue
                with zipfile.ZipFile(path) as source:
                    members = list(zip_entries(source))
                    if not members:
                        raise ValueError("ZIP bundle has no application BARs")
                    for member, entry in members:
                        if entry.file_size > BAR_LIMIT or total + entry.file_size > BUNDLE_LIMIT:
                            raise ValueError("Bundle exceeds the package size limit")
                        with tempfile.TemporaryDirectory() as temporary:
                            staged = Path(temporary) / "application.bar"
                            with source.open(entry) as stream, staged.open("wb") as target:
                                remaining = entry.file_size + 1
                                while remaining and (chunk := stream.read(min(remaining, 256 * 1024))):
                                    target.write(chunk)
                                    remaining -= len(chunk)
                            if staged.stat().st_size != entry.file_size:
                                raise ValueError(f"Incomplete ZIP BAR member {member}")
                            add(bundle, name.with_suffix("") / member, staged)
            except (OSError, ValueError, UnicodeError, zipfile.BadZipFile, RuntimeError) as error:
                raise ValueError(f"{path}: {error}") from error
    return count


@contextmanager
def output_archive(path, platform):
    if platform == "windows-x64":
        with zipfile.ZipFile(path, "w") as archive:
            yield lambda name, file, mode: (
                archive.writestr(zip_info(name, mode), b"")
                if file is None else add_zip_file(archive, name, file, mode)
            )
        return
    with path.open("wb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode="w") as archive:
            def add(name, file, mode):
                entry = tarfile.TarInfo(name)
                entry.mode = mode
                if file is None:
                    entry.type = tarfile.DIRTYPE
                    archive.addfile(entry)
                else:
                    entry.size = file.stat().st_size
                    with file.open("rb") as source:
                        archive.addfile(entry, source)

            yield add


def package(args):
    if bool(args.binary) != bool(args.platform):
        raise ValueError("--platform and --binary must be used together")
    if args.cli_binary and (not args.binary or not args.cli_binary.is_file() or linked(args.cli_binary)):
        raise ValueError("--cli-binary requires a regular CLI executable and the desktop installer")
    output = args.output.resolve()
    packages = args.packages.absolute() if args.packages else None
    if packages and output.is_relative_to(packages.resolve()):
        raise ValueError("Write output outside the input packages directory")
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as temp:
        staging = Path(temp)
        bundle = staging / APP_BUNDLE
        count = pack_apps(packages, bundle)
        if args.previous_bundle:
            check_version_bumps(args.previous_bundle, bundle)
        artifacts = [bundle]
        if args.binary:
            if not args.binary.is_file() or linked(args.binary):
                raise ValueError("Use a regular installer executable")
            extension = "zip" if args.platform == "windows-x64" else "tar.gz"
            executable = BRAND + (".exe" if args.platform == "windows-x64" else "")
            distro = staging / f"{BRAND}-{args.platform}.{extension}"
            with output_archive(distro, args.platform) as add:
                add(executable, args.binary, 0o755)
                if args.cli_binary:
                    cli_name = "blackcurrant-barctl" + (".exe" if args.platform == "windows-x64" else "")
                    add(cli_name, args.cli_binary, 0o755)
                    add("AUTOMATION.md", Path(__file__).resolve().parent / "docs/DESKTOP_BAR_AUTOMATION.md", 0o644)
                add("packages/", None, 0o755)
                if count:
                    add(f"packages/{APP_BUNDLE}", bundle, 0o644)
                add("HOW-TO.md", Path(__file__).resolve().parent / "docs/DESKTOP_BAR_INSTALLER.md", 0o644)
                if args.licenses:
                    for notice in sorted(args.licenses.rglob("*")):
                        if notice.is_file() and not linked(notice):
                            name = safe_name(notice.relative_to(args.licenses).as_posix())
                            add(f"licenses/{name.as_posix()}", notice, 0o644)
            artifacts.append(distro)
        checksum = staging / "SHA256SUMS"
        with checksum.open("w", encoding="ascii", newline="\n") as sums:
            for artifact in artifacts:
                with artifact.open("rb") as file:
                    fingerprint = hashlib.file_digest(file, "sha256").hexdigest()
                sums.write(f"{fingerprint}  {artifact.name}\n")
        for artifact in (*artifacts, checksum):
            artifact.replace(output / artifact.name)
        print(f"Packed {count} application BAR(s) into {output}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", choices=("windows-x64", "linux-x64", "macos-arm64"))
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--cli-binary", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--packages", type=Path)
    parser.add_argument("--licenses", type=Path)
    parser.add_argument("--previous-bundle", type=Path, help="Require a version bump for each changed BAR")
    args = parser.parse_args()
    try:
        package(args)
    except (OSError, ValueError, zipfile.BadZipFile, RuntimeError) as error:
        parser.exit(1, f"Could not package installer: {error}\n")


if __name__ == "__main__":
    main()
