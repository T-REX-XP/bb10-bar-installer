#[path = "barctl/mcp.rs"]
mod mcp;

use bb10_bar_installer::{bar::Package, catalog, device};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env,
    io::{self, IsTerminal, Write},
    net::Ipv4Addr,
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "BlackCurrant BAR command line and MCP server

  blackcurrant-barctl catalog [--packages DIR]
  blackcurrant-barctl discover
  blackcurrant-barctl probe --address IPV4
  blackcurrant-barctl plan [--packages DIR] --address IPV4 --fingerprint SHA256
      --bar SHA256 [--bar SHA256 ...] [--reinstall-same-version]
  blackcurrant-barctl install [plan options] --approve PLAN_SHA256
  blackcurrant-barctl mcp --packages DIR

All command results and install events are JSON lines. Installation requires a
local terminal and handset confirmation. MCP exposes read-only tools.";

fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    if matches!(args.as_slice(), [])
        || matches!(
            args.first().map(String::as_str),
            Some("--help" | "-h" | "help")
        )
    {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn write_json(value: &Value) -> Result<(), String> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, value).map_err(|error| error.to_string())?;
    writeln!(output)
        .and_then(|_| output.flush())
        .map_err(|error| error.to_string())
}

fn run(args: &[String]) -> Result<(), String> {
    let command = args[0].as_str();
    let mut options = Options::default();
    let mut rest = args[1..].iter();
    while let Some(flag) = rest.next().map(String::as_str) {
        let value = |rest: &mut std::slice::Iter<'_, String>| {
            rest.next()
                .cloned()
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| format!("{flag} requires a value"))
        };
        match flag {
            "--packages"
                if matches!(command, "catalog" | "plan" | "install" | "mcp")
                    && options.folder.is_none() =>
            {
                options.folder = Some(value(&mut rest)?.into())
            }
            "--address"
                if matches!(command, "plan" | "install" | "probe") && options.address.is_none() =>
            {
                options.address = Some(value(&mut rest)?)
            }
            "--fingerprint"
                if matches!(command, "plan" | "install") && options.fingerprint.is_none() =>
            {
                options.fingerprint = Some(value(&mut rest)?)
            }
            "--bar" if matches!(command, "plan" | "install") => {
                options.bars.push(value(&mut rest)?)
            }
            "--reinstall-same-version"
                if matches!(command, "plan" | "install") && !options.reinstall =>
            {
                options.reinstall = true
            }
            "--approve" if command == "install" && options.approval.is_none() => {
                options.approval = Some(value(&mut rest)?)
            }
            _ => {
                return Err(format!(
                    "Unexpected or repeated argument {flag}. See --help."
                ));
            }
        }
    }
    if command == "mcp" {
        return mcp::serve(
            options
                .folder
                .as_deref()
                .ok_or("mcp requires --packages DIR")?,
        );
    }
    let folder = options.folder.unwrap_or_else(catalog::default_folder);
    match command {
        "catalog" => write_json(&scan(&folder)?),
        "discover" => write_json(&discover()?),
        "probe" => write_json(&handset_json(&device::probe(
            options
                .address
                .as_deref()
                .ok_or("probe requires --address")?,
        )?)),
        "plan" | "install" => {
            let selection = Selection::new(
                options.address.as_deref().ok_or("--address is required")?,
                options
                    .fingerprint
                    .as_deref()
                    .ok_or("--fingerprint is required")?,
                &options.bars,
                options.reinstall,
            )?;
            let catalog = catalog::scan(&folder)?;
            let plan = selection.plan(&catalog)?;
            if command == "plan" {
                write_json(&plan.report)
            } else {
                install(selection, plan, options.approval.as_deref())
            }
        }
        _ => Err("Unknown command. See --help.".into()),
    }
}

#[derive(Default)]
struct Options {
    folder: Option<PathBuf>,
    address: Option<String>,
    fingerprint: Option<String>,
    bars: Vec<String>,
    reinstall: bool,
    approval: Option<String>,
}

fn sha_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hash_argument(value: &str) -> Result<String, String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Expected a 64-digit SHA-256 value".into());
    }
    Ok(value.to_ascii_lowercase())
}

fn package_json(package: &Package) -> Value {
    json!({
        "id": package.package_id,
        "name": package.name,
        "version": package.version,
        "size": package.size,
        "sha256": sha_hex(&package.sha256),
        "firmware_patch_carrier": package.patch_carrier
    })
}

fn scan(folder: &Path) -> Result<Value, String> {
    let catalog = catalog::scan(folder)?;
    let items = catalog.items.iter().map(|item| json!({
        "name":item.name, "version":item.version, "source":item.source, "status":item.status,
        "package": item.package.as_ref().map(package_json)
    })).collect::<Vec<_>>();
    Ok(json!({"items":items, "warnings":catalog.warnings}))
}

fn handset_json(handset: &device::Handset) -> Value {
    json!({"address":handset.address, "model":handset.model, "os_version":handset.version,
        "fingerprint":handset.fingerprint})
}

fn discover() -> Result<Value, String> {
    let handsets = device::discover()?;
    Ok(json!({"handsets":handsets.iter().map(handset_json).collect::<Vec<_>>()}))
}

struct Selection {
    address: Ipv4Addr,
    fingerprint: String,
    hashes: Vec<String>,
    reinstall: bool,
}

struct Plan {
    report: Value,
    digest: String,
    packages: Vec<Package>,
}

impl Selection {
    fn new(
        address: &str,
        fingerprint: &str,
        bars: &[String],
        reinstall: bool,
    ) -> Result<Self, String> {
        let address: Ipv4Addr = address
            .parse()
            .map_err(|_| "Expected a local IPv4 address")?;
        if !(address.is_private() || address.is_link_local()) {
            return Err("Expected a private or link-local handset address".into());
        }
        let hashes = bars
            .iter()
            .map(|bar| hash_argument(bar))
            .collect::<Result<Vec<_>, _>>()?;
        if hashes.is_empty()
            || hashes.len() > 64
            || hashes.iter().collect::<BTreeSet<_>>().len() != hashes.len()
        {
            return Err("Select between one and 64 distinct BAR fingerprints".into());
        }
        Ok(Self {
            address,
            fingerprint: hash_argument(fingerprint)?,
            hashes,
            reinstall,
        })
    }

    fn plan(&self, catalog: &catalog::Catalog) -> Result<Plan, String> {
        let mut selected = Vec::new();
        let mut ids = BTreeSet::new();
        for expected in &self.hashes {
            let package = catalog
                .items
                .iter()
                .filter_map(|item| item.package.as_ref())
                .find(|package| sha_hex(&package.sha256) == *expected)
                .ok_or_else(|| {
                    format!("Selected BAR {expected} is unavailable. Refresh the catalog.")
                })?;
            if !ids.insert(&package.package_id) {
                return Err("Select only one BAR per package ID".into());
            }
            selected.push(package.clone());
        }
        let payload = json!({
            "schema": 1, "address":self.address, "fingerprint":self.fingerprint,
            "reinstall_same_version":self.reinstall,
            "packages":selected.iter().map(package_json).collect::<Vec<_>>(),
            "scope":"BB10 application BAR installation"
        });
        let bytes = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
        let digest = sha_hex(&openssl::sha::sha256(&bytes));
        Ok(Plan {
            report: json!({"event":"plan","plan_sha256":digest,"plan":payload}),
            digest,
            packages: selected,
        })
    }
}

fn install(selection: Selection, plan: Plan, approval: Option<&str>) -> Result<(), String> {
    if approval.map(hash_argument).transpose()?.as_deref() != Some(plan.digest.as_str()) {
        return Err("--approve must match the current plan_sha256".into());
    }
    if !io::stdin().is_terminal() {
        return Err("Installation requires confirmation in a local terminal".into());
    }
    let handset = device::probe(&selection.address.to_string())?;
    if !handset
        .fingerprint
        .eq_ignore_ascii_case(&selection.fingerprint)
    {
        return Err("Handset certificate fingerprint differs from the plan".into());
    }
    write_json(&plan.report)?;
    eprintln!(
        "Confirm {} at {} and the BAR hashes above. Type INSTALL to continue.",
        handset.model, handset.address
    );
    let mut confirmation = String::new();
    io::stdin()
        .read_line(&mut confirmation)
        .map_err(|error| error.to_string())?;
    if confirmation.trim() != "INSTALL" {
        return Err("Installation canceled".into());
    }
    let mut output_error = None;
    let result = device::install(
        handset,
        || rpassword::prompt_password("Handset password: ").ok(),
        &plan.packages,
        selection.reinstall,
        |index, event| {
            let package = index.map(|index| &plan.packages[index]);
            let package_id = package.map(|item| &item.package_id);
            let value = match event {
                device::InstallEvent::Message(message) => {
                    json!({"event":"status","package_id":package_id,"message":message})
                }
                device::InstallEvent::Uploading(percent) => {
                    json!({"event":"uploading","package_id":package_id,"percent":percent})
                }
                device::InstallEvent::Installing(percent) => {
                    json!({"event":"installing","package_id":package_id,"percent":percent})
                }
            };
            if output_error.is_none() {
                output_error = write_json(&value).err();
            }
        },
    );
    if let Some(error) = output_error {
        return Err(error);
    }
    write_json(&json!({"event":"finished","ok":result.is_ok(),"scope":"BAR installation only"}))?;
    result
}
