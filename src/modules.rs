use std::{
    fs::File,
    io::{self, Read, Write},
    net::IpAddr,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use serde_json::Value;

use crate::bar::{PackageIcon, decode_icon};

pub const REGISTRY_URL: &str = "https://t-rex-xp.github.io/bc-manager/registry.json";
pub const MODULE_ICON_SIZE: i32 = 48;
const ICON_BASE: &str = "https://t-rex-xp.github.io/bc-manager/";
const DEFAULT_ICON: &str = "icons/default.svg";
const MAX_REGISTRY: u64 = 1024 * 1024;
const MAX_ICON: u64 = 128 * 1024;

#[derive(Clone, Debug)]
pub struct Module {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub version: String,
    pub package_id: String,
    pub state: String,
    pub firmware: Vec<String>,
    pub devices: Vec<String>,
    pub requirements: Vec<String>,
    pub risk: String,
    pub artifact: Option<Artifact>,
    pub icon_path: String,
    pub icon: Option<ModuleIcon>,
}

#[derive(Clone, Debug)]
pub enum ModuleIcon {
    Png(PackageIcon),
    Svg(String),
}

#[derive(Clone, Debug)]
pub struct Artifact {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct RootConnection {
    pub address: IpAddr,
    pub identity: PathBuf,
}

pub fn fetch_registry() -> Result<Vec<Module>, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(15))
        .redirects(0)
        .build();
    let response = agent
        .get(REGISTRY_URL)
        .call()
        .map_err(|error| format!("Could not fetch module registry: {error}"))?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_REGISTRY + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Could not read module registry: {error}"))?;
    if bytes.len() as u64 > MAX_REGISTRY {
        return Err("Module registry is too large".into());
    }
    let mut modules = parse_registry(&bytes)?;
    for module in &mut modules {
        module.icon =
            fetch_icon(&agent, &module.icon_path).or_else(|| fetch_icon(&agent, DEFAULT_ICON));
    }
    Ok(modules)
}

fn fetch_icon(agent: &ureq::Agent, path: &str) -> Option<ModuleIcon> {
    let response = agent
        .get(&format!("{ICON_BASE}{path}"))
        .timeout(Duration::from_secs(8))
        .call()
        .ok()?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_ICON + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_ICON {
        return None;
    }
    parse_icon(path, bytes)
}

fn parse_icon(path: &str, bytes: Vec<u8>) -> Option<ModuleIcon> {
    if path.ends_with(".png") {
        return decode_icon(&bytes, MODULE_ICON_SIZE as usize).map(ModuleIcon::Png);
    }
    let svg = String::from_utf8(bytes).ok()?;
    svg.contains("<svg").then_some(ModuleIcon::Svg(svg))
}

pub fn parse_registry(bytes: &[u8]) -> Result<Vec<Module>, String> {
    let data: Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("Invalid module registry JSON: {error}"))?;
    if data["schemaVersion"].as_u64() != Some(1) {
        return Err("Unsupported module registry schema".into());
    }
    let entries = data["addons"]
        .as_array()
        .ok_or("Module registry has no addons list")?;
    if entries.len() > 1000 {
        return Err("Module registry has too many entries".into());
    }
    let mut modules = Vec::with_capacity(entries.len());
    for entry in entries {
        let field = |key: &str| entry[key].as_str().unwrap_or_default().trim().to_owned();
        let state = field("state");
        let artifact = if state == "installable" {
            let value = &entry["artifact"];
            let url = value["url"].as_str().unwrap_or_default().to_owned();
            let sha256 = value["sha256"].as_str().unwrap_or_default().to_owned();
            let size = value["size"].as_u64().unwrap_or(0);
            if !url.starts_with("https://")
                || value["version"].as_str() != entry["version"].as_str()
                || sha256.len() != 64
                || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
                || size == 0
                || size > 256 * 1024 * 1024
            {
                return Err(format!("Invalid artifact for {}", field("id")));
            }
            Some(Artifact { url, sha256, size })
        } else {
            None
        };
        let id = field("id");
        let package_id = field("packageId");
        if id.is_empty()
            || field("name").is_empty()
            || (state == "installable" && !safe_package_id(&package_id))
        {
            return Err("Module registry entry lacks an ID or name".into());
        }
        let icon_path = icon_path(entry, &id);
        modules.push(Module {
            id,
            name: field("name"),
            summary: field("summary"),
            version: field("version"),
            package_id,
            state,
            firmware: list(entry, "firmware"),
            devices: list(entry, "devices"),
            requirements: list(entry, "requires"),
            risk: field("risk"),
            artifact,
            icon_path,
            icon: None,
        });
    }
    Ok(modules)
}

fn icon_path(entry: &Value, id: &str) -> String {
    let candidate = entry["icon"]["path"].as_str().unwrap_or_default();
    if candidate.starts_with("icons/")
        && (candidate.ends_with(".png") || candidate.ends_with(".svg"))
        && candidate
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.'))
        && !candidate.contains("..")
    {
        candidate.to_owned()
    } else if id
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        format!("icons/{id}.svg")
    } else {
        DEFAULT_ICON.into()
    }
}

fn list(entry: &Value, key: &str) -> Vec<String> {
    entry[key].as_array().map_or_else(Vec::new, |items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    })
}

fn safe_package_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

pub fn install(
    module: &Module,
    connection: &RootConnection,
    progress: impl Fn(&str),
) -> Result<(), String> {
    let artifact = module
        .artifact
        .as_ref()
        .ok_or("Module has no installable artifact")?;
    if module.state != "installable" {
        return Err("Module is not marked installable".into());
    }
    if !connection.identity.is_file() {
        return Err("Choose an existing SSH private key".into());
    }
    progress("Downloading reviewed module…");
    let mut archive = tempfile::Builder::new()
        .suffix(".zip")
        .tempfile()
        .map_err(|error| format!("Could not stage module: {error}"))?;
    let response = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .redirects(0)
        .build()
        .get(&artifact.url)
        .call()
        .map_err(|error| format!("Could not download module: {error}"))?;
    let received = io::copy(
        &mut response.into_reader().take(artifact.size + 1),
        &mut archive,
    )
    .map_err(|error| format!("Could not save module: {error}"))?;
    if received != artifact.size {
        return Err("Downloaded module size does not match the registry".into());
    }
    archive
        .flush()
        .map_err(|error| format!("Could not save module: {error}"))?;
    let bytes = std::fs::read(archive.path())
        .map_err(|error| format!("Could not verify module: {error}"))?;
    let digest = openssl::sha::sha256(&bytes);
    let actual = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if actual != artifact.sha256.to_ascii_lowercase() {
        return Err("Downloaded module SHA-256 does not match the registry".into());
    }
    inspect_autoroot(archive.path(), &module.package_id)?;
    progress("Checking root SSH and AutoRoot installer…");
    let target = format!("root@{}", connection.address);
    let options = ssh_options(&connection.identity);
    let mut check = Command::new("ssh");
    check
        .args(["-n", "-T"])
        .args(&options)
        .arg(&target)
        .arg("test \"$(id -u)\" = 0 && test -x /var/rootdata/installer");
    run(check, "Root SSH or AutoRoot installer is unavailable")?;
    let remote = format!("/var/tmp/bc-module-{}.zip", &actual[..16]);
    progress("Uploading verified module…");
    let mut copy = Command::new("scp");
    copy.arg("-O")
        .args(&options)
        .arg(archive.path())
        .arg(format!("root@[{}]:{}", connection.address, remote));
    run(copy, "Could not upload module")?;
    progress("Applying module on handset…");
    let mut apply = Command::new("ssh");
    apply
        .args(["-n", "-T"])
        .args(&options)
        .arg(&target)
        .arg(format!(
            "/var/rootdata/installer {remote}; result=$?; rm -f {remote}; exit $result"
        ));
    run(apply, "AutoRoot installer failed")?;
    Ok(())
}

fn ssh_options(identity: &Path) -> Vec<String> {
    let mut options = vec!["-i".into(), identity.to_string_lossy().into_owned()];
    for option in [
        "BatchMode=yes",
        "IdentitiesOnly=yes",
        "ConnectTimeout=10",
        "StrictHostKeyChecking=yes",
        "HostKeyAlgorithms=+ssh-rsa",
        "PubkeyAcceptedAlgorithms=+ssh-rsa",
        "MACs=+hmac-sha1",
        "Ciphers=aes128-ctr",
        "LogLevel=ERROR",
    ] {
        options.extend(["-o".into(), option.into()]);
    }
    options
}

fn run(mut command: Command, message: &str) -> Result<(), String> {
    let output = command
        .output()
        .map_err(|error| format!("{message}: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let detail = String::from_utf8_lossy(&output.stderr);
        Err(format!("{message}: {}", detail.trim()))
    }
}

fn inspect_autoroot(path: &Path, expected_id: &str) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(File::open(path).map_err(|error| error.to_string())?)
        .map_err(|error| format!("Module is not a ZIP: {error}"))?;
    if archive.len() > 4096 {
        return Err("Module ZIP has too many entries".into());
    }
    let mut manifest = String::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| error.to_string())?;
        if entry.encrypted()
            || entry.is_symlink()
            || entry.name().starts_with('/')
            || entry.name().contains('\\')
            || entry.name().contains(':')
            || entry
                .name()
                .split('/')
                .any(|part| part == ".." || part == ".")
        {
            return Err("Module ZIP has unsafe entries".into());
        }
        if matches!(entry.name(), "MANIFEST" | "MANIFEST.MF") {
            if !manifest.is_empty() || entry.size() > 1024 * 1024 {
                return Err("Module has duplicate or oversized manifest".into());
            }
            entry
                .read_to_string(&mut manifest)
                .map_err(|error| error.to_string())?;
        }
    }
    let ids = manifest
        .lines()
        .filter_map(|line| line.strip_prefix("Package-Id:").map(str::trim))
        .collect::<Vec<_>>();
    if ids != [expected_id] {
        return Err("Module package ID does not match the registry".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_png_icon_is_used_and_decoded() {
        let entries = parse_registry(
            br#"{"schemaVersion":1,"addons":[{"id":"appworld","name":"BlackBerry World","icon":{"path":"icons/world.png"}}]}"#,
        )
        .unwrap();
        let path = &entries[0].icon_path;
        assert_eq!(path, "icons/world.png");
        let png = include_bytes!("../assets/actions/refresh.png");
        assert!(matches!(
            parse_icon(path, png.to_vec()),
            Some(ModuleIcon::Png(_))
        ));
        assert!(parse_icon(path, b"not a PNG".to_vec()).is_none());
    }

    #[test]
    fn registry_png_downsampling_preserves_thin_detail_and_transparency() {
        let mut png = Vec::new();
        {
            let mut encoding = png::Encoder::new(&mut png, 128, 128);
            encoding.set_color(png::ColorType::Rgba);
            let mut writer = encoding.write_header().unwrap();
            let pixels = [255, 0, 0, 255, 0, 0, 255, 0].repeat(128 * 64);
            writer.write_image_data(&pixels).unwrap();
        }

        let Some(ModuleIcon::Png(icon)) = parse_icon("icons/test.png", png) else {
            panic!("expected a decoded PNG icon");
        };
        assert_eq!(
            (icon.width, icon.height),
            (MODULE_ICON_SIZE, MODULE_ICON_SIZE)
        );
        let center = ((icon.height / 2 * icon.width) + icon.width / 2) as usize * 4;
        let pixel = &icon.rgba[center..center + 4];
        assert_eq!(&pixel[..3], &[255, 0, 0]);
        assert!((120..=135).contains(&pixel[3]));
    }

    #[test]
    fn registry_icon_paths_stay_under_icons() {
        let entry = serde_json::json!({"icon": {"path": "icons/../world.png"}});
        assert_eq!(icon_path(&entry, "appworld"), "icons/appworld.svg");
        let entry = serde_json::json!({"icon": {"path": "icons/world.svg"}});
        let path = icon_path(&entry, "appworld");
        assert_eq!(path, "icons/world.svg");
        assert!(matches!(
            parse_icon(
                &path,
                br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#.to_vec()
            ),
            Some(ModuleIcon::Svg(_))
        ));
    }

    #[test]
    fn source_only_entry_cannot_be_installed() {
        let entries = parse_registry(br#"{"schemaVersion":1,"addons":[{"id":"camera-log","name":"Camera log","state":"source-only","artifact":null}]}"#).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].artifact.is_none());
        assert_eq!(entries[0].icon_path, "icons/camera-log.svg");
    }

    #[test]
    fn installable_entry_needs_verified_artifact() {
        assert!(parse_registry(br#"{"schemaVersion":1,"addons":[{"id":"x","name":"X","state":"installable","artifact":null}]}"#).is_err());
    }
}
