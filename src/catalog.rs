//! Discover local application BARs and hold temporary copies of bundled BARs.

use crate::bar::{self, Package, PackageIcon};
use std::collections::BTreeSet;
use std::fs::{self, File, Metadata};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use tempfile::{NamedTempFile, TempDir};
use zip::ZipArchive;

const MAX_BAR_BYTES: u64 = 256 * 1024 * 1024;
const MAX_STAGED_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 4096;
const MAX_DEPTH: usize = 16;
const MANIFEST_LIMIT: u64 = 64 * 1024;
const AUTOROOT: &str = "Unsupported AutoRoot add-on package";
const AUTOROOT_MARKERS: [&str; 10] = [
    "pkg.bar",
    "data/patch",
    "data/links",
    "data/perms",
    "data/prefixes",
    "init/patch",
    "init/links",
    "init/perms",
    "init/trusted",
    "init/start.sh",
];

#[derive(Debug)]
pub struct Catalog {
    pub items: Vec<CatalogItem>,
    pub warnings: Vec<String>,
    temporary: Option<TempDir>,
}

#[derive(Debug)]
pub struct CatalogItem {
    pub name: String,
    pub version: String,
    pub source: String,
    pub package: Option<Package>,
    pub icon: Option<PackageIcon>,
    pub status: String,
}

impl CatalogItem {
    fn unavailable(source: String, status: String) -> Self {
        let label = source
            .rsplit_once(" :: ")
            .map_or(source.as_str(), |(_, member)| member);
        let name = label
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(label)
            .to_string();
        Self {
            name,
            version: String::new(),
            source,
            package: None,
            icon: None,
            status,
        }
    }

    fn from_bar(path: &Path, source: String) -> Self {
        match bar::inspect(path) {
            Ok((package, icon)) => Self {
                name: package.name.clone(),
                version: package.version.clone(),
                source,
                package: Some(package),
                icon,
                status: "Ready".into(),
            },
            Err(error) => Self::unavailable(source, error),
        }
    }
}

pub fn default_folder() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|directory| directory.join("packages")))
        .unwrap_or_else(|| PathBuf::from("packages"))
}

/// Inspect one user-selected application BAR without scanning its parent folder.
pub fn single_bar(path: &Path) -> Result<Catalog, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("Cannot read BAR file {}: {error}", path.display()))?;
    if !metadata.is_file() || is_link(&metadata) || extension(path) != "bar" {
        return Err("Choose a regular .bar file".into());
    }
    Ok(Catalog {
        items: vec![CatalogItem::from_bar(path, path.display().to_string())],
        warnings: Vec::new(),
        temporary: None,
    })
}

pub fn scan(folder: &Path) -> Result<Catalog, String> {
    let metadata = fs::symlink_metadata(folder).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            format!(
                "Package folder does not exist: {}. Create it or choose another folder.",
                folder.display()
            )
        } else {
            format!("Cannot read package folder {}: {error}", folder.display())
        }
    })?;
    if !metadata.is_dir() || is_link(&metadata) {
        return Err("Choose a regular package folder".into());
    }
    let mut scan = FolderScan {
        root: folder,
        catalog: Catalog {
            items: Vec::new(),
            warnings: Vec::new(),
            temporary: None,
        },
        staged_bytes: 0,
    };
    scan.visit(folder, 0)?;
    scan.catalog
        .items
        .sort_by(|left, right| left.source.cmp(&right.source));
    if scan.catalog.items.is_empty() {
        scan.catalog
            .warnings
            .push("No BAR packages or ZIP bundles were found in this folder.".into());
    }
    Ok(scan.catalog)
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        // Windows junctions and other reparse points also redirect traversal.
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x0400;
        metadata.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

struct FolderScan<'a> {
    root: &'a Path,
    catalog: Catalog,
    staged_bytes: u64,
}

impl FolderScan<'_> {
    fn source(&self, path: &Path) -> String {
        match path.strip_prefix(self.root) {
            Ok(relative) if !relative.as_os_str().is_empty() => relative.display().to_string(),
            _ => path.display().to_string(),
        }
    }

    fn visit(&mut self, folder: &Path, depth: usize) -> Result<(), String> {
        if is_autoroot_folder(folder) {
            let source = self.source(folder);
            self.catalog
                .items
                .push(CatalogItem::unavailable(source, AUTOROOT.into()));
            return Ok(());
        }
        if depth > MAX_DEPTH {
            return Err(format!(
                "Collection nesting limit reached in {}",
                self.source(folder)
            ));
        }
        let entries = fs::read_dir(folder)
            .map_err(|error| format!("Cannot read {}: {error}", self.source(folder)))?;
        let mut paths = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => paths.push(entry.path()),
                Err(error) => self
                    .catalog
                    .warnings
                    .push(format!("Cannot list {}: {error}", self.source(folder))),
            }
        }
        paths.sort_unstable();
        for path in paths {
            let source = self.source(&path);
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    self.catalog
                        .warnings
                        .push(format!("Cannot inspect {source}: {error}"));
                    continue;
                }
            };
            if is_link(&metadata) {
                self.catalog
                    .warnings
                    .push(format!("Skipped link: {source}"));
            } else if metadata.is_dir() {
                if let Err(error) = self.visit(&path, depth + 1) {
                    self.catalog.warnings.push(error);
                }
            } else if metadata.is_file() {
                match extension(&path).as_str() {
                    "bar" => self
                        .catalog
                        .items
                        .push(CatalogItem::from_bar(&path, source)),
                    "zip" => match self.read_bundle(&path, &source) {
                        Ok(items) => self.catalog.items.extend(items),
                        Err(error) => self
                            .catalog
                            .items
                            .push(CatalogItem::unavailable(source, error)),
                    },
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn read_bundle(&mut self, path: &Path, source: &str) -> Result<Vec<CatalogItem>, String> {
        let file = File::open(path).map_err(|error| format!("Cannot open ZIP bundle: {error}"))?;
        let mut archive = ZipArchive::new(BufReader::new(&file))
            .map_err(|error| format!("Cannot read ZIP bundle: {error}"))?;
        check_central_directory(&file, archive.central_directory_start(), archive.len())?;
        let mut paths = BTreeSet::new();
        let mut manifests = Vec::new();
        let mut bars = Vec::new();
        for index in 0..archive.len() {
            let entry = archive
                .by_index_raw(index)
                .map_err(|error| format!("Invalid ZIP entry: {error}"))?;
            if entry.encrypted() || entry.is_symlink() || is_special_zip_entry(entry.unix_mode()) {
                return Err("ZIP bundles with encrypted files or links are unsupported".into());
            }
            let name = zip_name(entry.name(), entry.is_dir())?;
            if !paths.insert(name.to_ascii_lowercase()) {
                return Err("ZIP bundle contains duplicate paths".into());
            }
            if !entry.is_file() {
                continue;
            }
            let basename = name.rsplit('/').next().unwrap_or(&name);
            if basename.eq_ignore_ascii_case("MANIFEST")
                || basename.eq_ignore_ascii_case("MANIFEST.in")
            {
                manifests.push((index, name.to_ascii_lowercase()));
            } else if extension(Path::new(basename)) == "bar" {
                bars.push((name, index, entry.size()));
            }
        }
        for (index, name) in manifests {
            let prefix = name.rsplit_once('/').map_or("", |(parent, _)| parent);
            let has_recipe = AUTOROOT_MARKERS.iter().any(|marker| {
                let path = if prefix.is_empty() {
                    marker.to_string()
                } else {
                    format!("{prefix}/{marker}")
                };
                paths.contains(&path)
            });
            let entry = archive
                .by_index(index)
                .map_err(|error| format!("Cannot read ZIP manifest: {error}"))?;
            if has_recipe || has_autoroot_manifest(entry)? {
                return Err(AUTOROOT.into());
            }
        }
        if bars.is_empty() {
            return Err("ZIP bundle contains no application BARs".into());
        }
        if bars.iter().any(|(_, _, size)| *size > MAX_BAR_BYTES) {
            return Err("ZIP bundle contains a BAR over 256 MiB".into());
        }
        let bundle_bytes = bars.iter().map(|(_, _, size)| size).sum::<u64>();
        if bundle_bytes > MAX_STAGED_BYTES - self.staged_bytes {
            return Err("ZIP bundles exceed the catalog's 1 GiB BAR staging limit".into());
        }
        self.staged_bytes += bundle_bytes;
        if self.catalog.temporary.is_none() {
            self.catalog.temporary =
                Some(tempfile::tempdir().map_err(|_| "Cannot stage ZIP bundle")?);
        }
        let temporary = self.catalog.temporary.as_ref().unwrap();
        bars.sort_unstable();
        let mut candidates = Vec::new();
        for (name, index, size) in bars {
            let entry = archive
                .by_index(index)
                .map_err(|error| format!("Cannot open ZIP bundle member: {error}"))?;
            let file = stage_member(temporary.path(), entry, size)?;
            let item = CatalogItem::from_bar(file.path(), format!("{source} :: {name}"));
            candidates.push((item, file));
        }

        let mut items = Vec::new();
        for (item, file) in candidates {
            if item.package.is_some() {
                // The package keeps this path until the owning catalog drops its TempDir.
                file.keep()
                    .map_err(|error| format!("Cannot retain staged BAR: {error}"))?;
            }
            items.push(item);
        }
        Ok(items)
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn is_autoroot_folder(folder: &Path) -> bool {
    ["MANIFEST", "MANIFEST.in"].iter().any(|name| {
        let path = folder.join(name);
        let is_manifest =
            fs::symlink_metadata(&path).is_ok_and(|info| info.is_file() && !is_link(&info));
        is_manifest
            && (AUTOROOT_MARKERS
                .iter()
                .any(|marker| folder.join(marker).is_file())
                || File::open(path)
                    .is_ok_and(|file| has_autoroot_manifest(file).unwrap_or_default()))
    })
}

fn has_autoroot_manifest(reader: impl Read) -> Result<bool, String> {
    let mut bytes = Vec::new();
    reader
        .take(MANIFEST_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Cannot read package manifest: {error}"))?;
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err("Oversized package manifest".into());
    }
    Ok(String::from_utf8_lossy(&bytes).lines().any(|line| {
        line.trim_start_matches('\u{feff}')
            .split_once(':')
            .is_some_and(|(key, value)| {
                key.trim().eq_ignore_ascii_case("Package-Id") && !value.trim().is_empty()
            })
    }))
}

fn check_central_directory(file: &File, offset: u64, length: usize) -> Result<(), String> {
    // ZipArchive indexes repeated raw names once. Count original records to
    // catch exact duplicates before inspecting or staging any entry.
    let mut reader = BufReader::new(file);
    reader
        .seek(SeekFrom::Start(offset))
        .map_err(|_| "Cannot read ZIP central directory")?;
    if length > MAX_ZIP_ENTRIES {
        return Err("ZIP bundle has too many members".into());
    }
    for _ in 0..length {
        let mut header = [0; 46];
        reader
            .read_exact(&mut header)
            .map_err(|_| "Cannot read ZIP central directory")?;
        if !header.starts_with(b"PK\x01\x02") {
            return Err("Invalid ZIP central directory".into());
        }
        let field_length =
            |index: usize| i64::from(u16::from_le_bytes([header[index], header[index + 1]]));
        reader
            .seek_relative(field_length(28) + field_length(30) + field_length(32))
            .map_err(|_| "Cannot read ZIP central directory")?;
    }
    let mut signature = [0; 4];
    reader
        .read_exact(&mut signature)
        .map_err(|_| "Cannot read ZIP central directory")?;
    if signature == *b"PK\x01\x02" {
        return Err("ZIP bundle contains duplicate entry names".into());
    }
    Ok(())
}

fn zip_name(name: &str, directory: bool) -> Result<String, String> {
    let name = name.replace('\\', "/");
    let path = if directory {
        name.trim_end_matches('/')
    } else {
        &name
    };
    if path
        .split('/')
        .any(|part| matches!(part, "" | "." | "..") || part.contains([':', '\0']))
    {
        return Err("ZIP bundle contains an invalid entry path".into());
    }
    Ok(path.into())
}

fn is_special_zip_entry(mode: Option<u32>) -> bool {
    mode.is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o040000 | 0o100000))
}

fn stage_member(directory: &Path, reader: impl Read, size: u64) -> Result<NamedTempFile, String> {
    let mut file = tempfile::Builder::new()
        .prefix("bb10-package-")
        .suffix(".bar")
        .tempfile_in(directory)
        .map_err(|_| "Cannot stage ZIP bundle member")?;
    let actual = io::copy(&mut reader.take(size + 1), &mut file)
        .map_err(|error| format!("Cannot read ZIP bundle member: {error}"))?;
    file.flush().map_err(|_| "Cannot stage ZIP bundle member")?;
    if actual != size {
        return Err("ZIP bundle member size differs from its manifest".into());
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;

    fn archive(destination: impl Write + Seek, entries: &[(&str, &[u8])]) {
        let mut writer = zip::ZipWriter::new(destination);
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for &(name, content) in entries {
            writer.start_file(name, options).unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap();
    }

    fn sample_bar() -> Vec<u8> {
        let mut output = Cursor::new(Vec::new());
        archive(
            &mut output,
            &[(
                "META-INF/MANIFEST.MF",
                b"Package-Type: application\r\nPackage-Id: test.app\r\nPackage-Version: 1.2\r\nPackage-Name: Test\r\n",
            )],
        );
        output.into_inner()
    }

    #[test]
    fn discovers_apps_in_collections_and_zips_and_owns_staged_bytes() {
        let root = tempfile::tempdir().unwrap();
        let games = root.path().join("Games");
        fs::create_dir(&games).unwrap();
        let bytes = sample_bar();
        fs::write(games.join("a.BAR"), &bytes).unwrap();
        archive(
            File::create(root.path().join("apps.ZIP")).unwrap(),
            &[
                ("more/z.bar", &bytes),
                ("more/a.BAR", &bytes),
                ("notes.txt", b"Notes"),
            ],
        );

        let catalog = scan(root.path()).unwrap();
        assert!(catalog.warnings.is_empty(), "{:?}", catalog.warnings);
        assert_eq!(catalog.items.len(), 3);
        assert_eq!(
            catalog.items[0].source,
            Path::new("Games").join("a.BAR").display().to_string()
        );
        assert_eq!(catalog.items[1].source, "apps.ZIP :: more/a.BAR");
        assert_eq!(catalog.items[2].source, "apps.ZIP :: more/z.bar");
        let paths: Vec<_> = catalog
            .items
            .iter()
            .skip(1)
            .map(|item| {
                assert_eq!(item.name, "Test");
                assert_eq!(item.version, "1.2");
                assert_eq!(item.status, "Ready");
                let package = item.package.as_ref().unwrap();
                assert_eq!(package.sha256, openssl::sha::sha256(&bytes));
                assert_eq!(fs::read(&package.path).unwrap(), bytes);
                assert!(!package.path.starts_with(root.path()));
                package.path.clone()
            })
            .collect();
        assert_ne!(paths[0], paths[1]);
        drop(catalog);
        assert!(paths.iter().all(|path| !path.exists()));
    }

    #[test]
    fn inspects_only_the_selected_bar_file() {
        let root = tempfile::tempdir().unwrap();
        let selected = root.path().join("selected.bar");
        fs::write(&selected, sample_bar()).unwrap();
        fs::write(root.path().join("other.bar"), sample_bar()).unwrap();
        let catalog = single_bar(&selected).unwrap();
        assert_eq!(catalog.items.len(), 1);
        assert_eq!(catalog.items[0].package.as_ref().unwrap().path, selected);
        assert!(single_bar(&root.path().join("other.zip")).is_err());
    }

    #[test]
    fn hides_nested_bar_inside_autoroot_add_ons() {
        let root = tempfile::tempdir().unwrap();
        let manifest = b"Package-Id: weather\n";
        let bytes = sample_bar();
        let unpacked = root.path().join("unpacked");
        fs::create_dir(&unpacked).unwrap();
        fs::write(unpacked.join("MANIFEST"), manifest).unwrap();
        fs::write(unpacked.join("pkg.bar"), &bytes).unwrap();
        archive(
            File::create(root.path().join("wrapped.zip")).unwrap(),
            &[("weather/MANIFEST", manifest), ("weather/pkg.bar", &bytes)],
        );
        archive(
            File::create(root.path().join("data-only.zip")).unwrap(),
            &[("MANIFEST", manifest), ("data/patch", b"opaque recipe")],
        );

        let catalog = scan(root.path()).unwrap();
        assert_eq!(catalog.items.len(), 3);
        for item in catalog.items {
            assert!(item.package.is_none());
            assert_eq!(item.status, AUTOROOT);
        }
        assert!(scan(&unpacked).unwrap().items[0].package.is_none());
    }

    #[test]
    fn rejects_unsafe_and_malformed_zips_without_exposing_other_members() {
        let root = tempfile::tempdir().unwrap();
        let bytes = sample_bar();
        archive(
            File::create(root.path().join("traversal.zip")).unwrap(),
            &[("ok.bar", &bytes), ("../escape.bar", &bytes)],
        );
        fs::write(root.path().join("broken.zip"), b"bad ZIP").unwrap();
        let mut writer = zip::ZipWriter::new(File::create(root.path().join("link.zip")).unwrap());
        writer
            .add_symlink("link.bar", "elsewhere.bar", SimpleFileOptions::default())
            .unwrap();
        writer.finish().unwrap();

        let catalog = scan(root.path()).unwrap();
        assert_eq!(catalog.items.len(), 3);
        assert!(catalog.items.iter().all(|item| item.package.is_none()));
        assert!(
            catalog
                .items
                .iter()
                .any(|item| item.status.contains("invalid entry path"))
        );
        assert!(
            catalog
                .items
                .iter()
                .any(|item| item.status.contains("Cannot read ZIP"))
        );
        assert!(
            catalog
                .items
                .iter()
                .any(|item| item.status.contains("links"))
        );
        assert!(catalog.temporary.is_none());
    }

    #[test]
    fn explains_empty_and_missing_folders() {
        let root = tempfile::tempdir().unwrap();
        let catalog = scan(root.path()).unwrap();
        assert!(catalog.items.is_empty());
        assert!(
            catalog
                .warnings
                .iter()
                .any(|warning| warning.contains("No BAR"))
        );
        assert!(
            scan(&root.path().join("missing"))
                .unwrap_err()
                .contains("does not exist")
        );
        assert_eq!(default_folder().file_name().unwrap(), "packages");
    }

    #[cfg(unix)]
    #[test]
    fn skips_linked_collections() {
        let root = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        fs::write(external.path().join("test.bar"), sample_bar()).unwrap();
        std::os::unix::fs::symlink(external.path(), root.path().join("link")).unwrap();
        let catalog = scan(root.path()).unwrap();
        assert!(catalog.items.is_empty());
        assert!(
            catalog
                .warnings
                .iter()
                .any(|warning| warning.contains("Skipped link"))
        );
    }
}
