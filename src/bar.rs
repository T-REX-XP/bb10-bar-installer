//! Read application metadata and identify BAR bytes without extracting an archive.

use openssl::sha::Sha256;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use zip::ZipArchive;

const MANIFEST: &str = "META-INF/MANIFEST.MF";
const MANIFEST_LIMIT: u64 = 4 * 1024 * 1024;
const FIELDS: [&str; 8] = [
    "package-type",
    "package-id",
    "package-name",
    "package-version",
    "application-name",
    "system-type",
    "entry-point-icon",
    "application-icon",
];

#[derive(Clone, Debug)]
pub struct PackageIcon {
    pub rgba: Vec<u8>,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug)]
pub struct Package {
    pub path: PathBuf,
    pub package_id: String,
    pub name: String,
    pub version: String,
    pub size: u64,
    pub sha256: [u8; 32],
    pub patch_carrier: bool,
}

fn manifest_fields(payload: &str) -> Result<BTreeMap<String, String>, String> {
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let mut current = None;
    for line in payload.trim_start_matches('\u{feff}').lines() {
        if let Some(continuation) = line.strip_prefix(' ') {
            if let Some(key) = &current {
                fields.get_mut(key).unwrap().push_str(continuation);
            }
            continue;
        }
        current = None;
        let Some((key, value)) = line.split_once(':') else {
            if FIELDS.contains(&line.trim()) {
                return Err("Invalid BAR manifest header".into());
            }
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        if key == "archive-asset-name" {
            break;
        }
        if matches!(key.as_str(), "entry-point-icon" | "application-icon")
            && fields.contains_key(&key)
        {
            continue;
        }
        if FIELDS.contains(&key.as_str()) || key.starts_with("patch-package-") {
            if fields.insert(key.clone(), value.trim().into()).is_some() {
                return Err("Duplicate BAR manifest header".into());
            }
            current = Some(key);
        }
    }
    Ok(fields)
}

fn count_manifest_entries(source: &mut (impl Read + Seek), start: u64) -> io::Result<usize> {
    // ZipArchive indexes central directory entries by name and collapses duplicates.
    // Check the raw names so the handset and this UI cannot resolve different manifests.
    source.seek(SeekFrom::Start(start))?;
    let mut count = 0;
    loop {
        let mut signature = [0; 4];
        source.read_exact(&mut signature)?;
        if signature != *b"PK\x01\x02" {
            return Ok(count);
        }
        let mut header = [0; 42];
        source.read_exact(&mut header)?;
        let length = |offset| i64::from(u16::from_le_bytes([header[offset], header[offset + 1]]));
        let mut skip = length(24) + length(26) + length(28);
        let mut name = [0; MANIFEST.len()];
        if length(24) == name.len() as i64 {
            source.read_exact(&mut name)?;
            if name.as_slice() == MANIFEST.as_bytes() {
                count += 1;
            }
            skip -= name.len() as i64;
        }
        source.seek(SeekFrom::Current(skip))?;
    }
}

pub fn inspect(path: &Path) -> Result<(Package, Option<PackageIcon>), String> {
    if !path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("bar"))
    {
        return Err("Select a standalone .bar file".into());
    }
    let source = File::open(path).map_err(|error| format!("Cannot open BAR: {error}"))?;
    let original = source.metadata().map_err(|error| error.to_string())?;
    if !original.is_file() {
        return Err("Select a regular BAR file".into());
    }
    let mut source = BufReader::new(source);
    let mut archive = ZipArchive::new(&mut source)
        .map_err(|error| format!("Cannot read BAR archive: {error}"))?;
    let directory = archive.central_directory_start();
    let manifest = archive
        .by_name(MANIFEST)
        .map_err(|_| "Missing or unreadable BAR manifest")?;
    if manifest.size() > MANIFEST_LIMIT {
        return Err("Oversized BAR manifest".into());
    }
    let mut payload = String::new();
    manifest
        .take(MANIFEST_LIMIT + 1)
        .read_to_string(&mut payload)
        .map_err(|_| "Cannot read BAR manifest as UTF-8")?;
    if payload.len() as u64 > MANIFEST_LIMIT {
        return Err("Oversized BAR manifest".into());
    }
    let fields = manifest_fields(&payload)?;
    let icon = fields
        .get("entry-point-icon")
        .and_then(|value| package_icon(&mut archive, value))
        .or_else(|| {
            fields
                .get("application-icon")
                .and_then(|value| package_icon(&mut archive, value))
        });
    drop(archive);
    if count_manifest_entries(&mut source, directory).map_err(|_| "Cannot read BAR directory")? != 1
    {
        return Err("Missing or duplicate BAR manifest".into());
    }
    if !fields
        .get("package-type")
        .is_some_and(|value| value.eq_ignore_ascii_case("application"))
        || fields.contains_key("system-type")
        || fields.keys().any(|key| key.starts_with("patch-package-"))
    {
        return Err("Only ordinary application BARs are supported".into());
    }
    let field = |key| fields.get(key).filter(|value| !value.is_empty()).cloned();
    let missing = "BAR manifest lacks a package ID, name or version";
    let package_id = field("package-id").ok_or(missing)?;
    let name = field("application-name")
        .or_else(|| field("package-name"))
        .ok_or(missing)?;
    let version = field("package-version").ok_or(missing)?;
    let patch_carrier = field("package-name")
        .is_some_and(|name| name.starts_with("cloud.futurein.blackcurrant.patch."));

    source
        .seek(SeekFrom::Start(0))
        .map_err(|error| error.to_string())?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 32 * 1024];
    let mut size = 0;
    loop {
        let count = source
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        size += count as u64;
    }
    let after = source
        .get_ref()
        .metadata()
        .map_err(|error| error.to_string())?;
    if size != original.len()
        || size != after.len()
        || original.modified().ok() != after.modified().ok()
    {
        return Err("BAR changed while it was being read".into());
    }
    Ok((
        Package {
            path: path.into(),
            package_id,
            name,
            version,
            size,
            sha256: hash.finish(),
            patch_carrier,
        },
        icon,
    ))
}

fn package_icon(archive: &mut ZipArchive<impl Read + Seek>, field: &str) -> Option<PackageIcon> {
    const ICON_BYTES: u64 = 256 * 1024;
    for candidate in field.split(':').take(12) {
        let name = candidate.trim();
        let name = if name.starts_with('{') {
            match name.split_once('}') {
                Some((_, path)) => path,
                None => continue,
            }
        } else {
            name
        };
        if name.contains('\\')
            || name.split('/').any(|part| matches!(part, "" | "." | ".."))
            || !name.to_ascii_lowercase().ends_with(".png")
        {
            continue;
        }
        let Ok(file) = archive.by_name(name) else {
            continue;
        };
        if !file.is_file() || file.is_symlink() || file.size() > ICON_BYTES {
            continue;
        }
        let mut data = Vec::new();
        if file.take(ICON_BYTES + 1).read_to_end(&mut data).is_ok()
            && data.len() as u64 <= ICON_BYTES
            && let Some(icon) = decode_icon(&data, 64)
        {
            return Some(icon);
        }
    }
    None
}

pub(crate) fn decode_icon(bytes: &[u8], max_side: usize) -> Option<PackageIcon> {
    use resize::px::RGBA;

    let mut decoder = png::Decoder::new(io::Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 2 * 1024 * 1024,
    });
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = (reader.info().width as usize, reader.info().height as usize);
    if !(1..=512).contains(&width) || !(1..=512).contains(&height) {
        return None;
    }
    let mut decoded = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut decoded).ok()?;
    if info.width as usize != width || info.height as usize != height {
        return None;
    }
    let pixels = decoded
        .get(..info.buffer_size())?
        .chunks_exact(info.color_type.samples())
        .map(|pixel| {
            Some(match pixel {
                [gray] => RGBA::new(*gray, *gray, *gray, 255),
                [gray, alpha] => RGBA::new(*gray, *gray, *gray, *alpha),
                [r, g, b] => RGBA::new(*r, *g, *b, 255),
                [r, g, b, a] => RGBA::new(*r, *g, *b, *a),
                _ => return None,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let scale = width.max(height).max(max_side);
    let output_width = (width * max_side / scale).max(1);
    let output_height = (height * max_side / scale).max(1);
    let pixels = if (width, height) == (output_width, output_height) {
        pixels
    } else {
        let mut output = vec![RGBA::new(0, 0, 0, 0); output_width * output_height];
        resize::new(
            width,
            height,
            output_width,
            output_height,
            resize::Pixel::RGBA8P,
            resize::Type::Lanczos3,
        )
        .ok()?
        .resize(&pixels, &mut output)
        .ok()?;
        output
    };
    Some(PackageIcon {
        rgba: pixels
            .into_iter()
            .flat_map(|p| [p.r, p.g, p.b, p.a])
            .collect(),
        width: output_width as i32,
        height: output_height as i32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    const MANIFEST_DATA: &str = "Package-Type: application\r\nPackage-Id: test.app\r\nPackage-Version: 1.2\r\nPackage-Name: Test\r\n Application\r\nInvoke-Target-Filter: first\r\nInvoke-Target-Filter: second\r\n";

    fn archive(path: &Path, manifest: &str) {
        let mut writer = zip::ZipWriter::new(File::create(path).unwrap());
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        writer.start_file(MANIFEST, options).unwrap();
        writer.write_all(manifest.as_bytes()).unwrap();
        writer.finish().unwrap();
    }

    #[test]
    fn inspects_deflated_application_manifest_and_hashes_whole_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.BAR");
        archive(&path, MANIFEST_DATA);
        let (package, _) = inspect(&path).unwrap();
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(package.name, "TestApplication");
        assert_eq!(package.version, "1.2");
        assert_eq!(package.size, bytes.len() as u64);
        assert_eq!(package.sha256, openssl::sha::sha256(&bytes));
    }

    #[test]
    fn refuses_unsupported_types_and_ambiguous_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.bar");
        for field in [
            "System-Type: radio",
            "Patch-Package-Type: system",
            "Package-Type: system",
        ] {
            archive(&path, &format!("{MANIFEST_DATA}{field}\r\n"));
            assert!(inspect(&path).is_err(), "{field}");
        }
        archive(&path, &MANIFEST_DATA.replace("application", "system"));
        assert!(inspect(&path).is_err());
        assert!(inspect(&path.with_extension("zip")).is_err());
    }

    #[test]
    fn reads_density_qualified_icon_without_extracting_assets() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("icon.bar");
        let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
        writer
            .start_file(MANIFEST, SimpleFileOptions::default())
            .unwrap();
        write!(
            writer,
            "{MANIFEST_DATA}Entry-Point-Icon: {{90x90}}missing.png:{{96x96}}native/icon.png\r\n"
        )
        .unwrap();
        writer
            .start_file("native/icon.png", SimpleFileOptions::default())
            .unwrap();
        writer
            .write_all(include_bytes!("../assets/blackcurrant.png"))
            .unwrap();
        writer.finish().unwrap();
        let (_, icon) = inspect(&path).unwrap();
        let icon = icon.unwrap();
        assert_eq!(
            (icon.width, icon.height, icon.rgba.len()),
            (64, 64, 64 * 64 * 4)
        );
    }

    #[test]
    fn refuses_duplicate_manifest_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.bar");
        let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
        let alias = "META-INF/MANIFEST.XX";
        for name in [MANIFEST, alias] {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(MANIFEST_DATA.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        while let Some(index) = bytes
            .windows(alias.len())
            .position(|name| name == alias.as_bytes())
        {
            bytes[index..index + alias.len()].copy_from_slice(MANIFEST.as_bytes());
        }
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(
            inspect(&path).unwrap_err(),
            "Missing or duplicate BAR manifest"
        );
    }
}
