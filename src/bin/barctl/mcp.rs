use super::{Selection, discover, handset_json, scan, write_json};
use bb10_bar_installer::{catalog, device};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read},
    path::Path,
};

const MAX_MESSAGE: u64 = 256 * 1024;
const PROTOCOL_VERSION: &str = "2025-11-25";

pub fn serve(folder: &Path) -> Result<(), String> {
    let folder = folder.canonicalize().map_err(|error| error.to_string())?;
    if !folder.is_dir() {
        return Err("MCP packages path must be a directory".into());
    }
    let mut input = io::stdin().lock();
    let mut line = Vec::new();
    let mut initialized = false;
    let mut ready = false;
    loop {
        line.clear();
        let count = input
            .by_ref()
            .take(MAX_MESSAGE + 1)
            .read_until(b'\n', &mut line)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            return Ok(());
        }
        if count as u64 > MAX_MESSAGE {
            write_json(&rpc_error(
                Value::Null,
                -32600,
                "Message exceeds the server limit",
            ))?;
            return Err("MCP input exceeded the server limit".into());
        }
        if let Some(reply) = handle(&line, &folder, &mut initialized, &mut ready) {
            write_json(&reply)?;
        }
    }
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn handle(line: &[u8], folder: &Path, initialized: &mut bool, ready: &mut bool) -> Option<Value> {
    let Ok(request) = serde_json::from_slice::<Value>(line) else {
        return Some(rpc_error(Value::Null, -32700, "Invalid JSON"));
    };
    let id = request.get("id").cloned();
    let valid_id = id.as_ref().is_none_or(|value| {
        value.is_string() || value.as_i64().is_some() || value.as_u64().is_some()
    });
    let method = request.get("method").and_then(Value::as_str);
    if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || !valid_id
        || method.is_none()
    {
        return Some(rpc_error(Value::Null, -32600, "Invalid request"));
    }
    let method = method.unwrap();
    let params = &request["params"];
    if method == "notifications/initialized" && id.is_none() && *initialized {
        *ready = true;
    }
    let id = id?;
    let result = match method {
        "initialize" if !*initialized => {
            let Some(requested) = params["protocolVersion"].as_str() else {
                return Some(rpc_error(id, -32602, "Missing protocolVersion"));
            };
            *initialized = true;
            let version = match requested {
                "2024-11-05" | "2025-03-26" | "2025-06-18" | PROTOCOL_VERSION => requested,
                _ => PROTOCOL_VERSION,
            };
            json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},
                "serverInfo":{"name":"blackcurrant-barctl","version":env!("CARGO_PKG_VERSION")},
                "instructions":"Inspect handset and BAR metadata, then hand the plan to a user for terminal confirmation."})
        }
        "ping" => json!({}),
        _ if !*ready => return Some(rpc_error(id, -32002, "Initialize the MCP session first")),
        "tools/list" => json!({"tools":tools()}),
        "tools/call" => {
            let Some(name) = params["name"].as_str() else {
                return Some(rpc_error(id, -32602, "Missing tool name"));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !args.is_object() {
                return Some(rpc_error(id, -32602, "arguments must be an object"));
            }
            match call(name, &args, folder) {
                Ok(value) => {
                    json!({"content":[{"type":"text","text":value.to_string()}],"isError":false})
                }
                Err(message) => json!({"content":[{"type":"text","text":message}],"isError":true}),
            }
        }
        _ => return Some(rpc_error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn tools() -> Vec<Value> {
    let entry = |name, description, properties: Value, required: &[&str]| {
        json!({
            "name":name, "description":description, "annotations":{"readOnlyHint":true},
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}
        })
    };
    vec![
        entry(
            "bar_catalog",
            "List BAR versions and SHA-256 values from the configured packages folder.",
            json!({}),
            &[],
        ),
        entry(
            "discover_handsets",
            "Find plausible BB10 peers on USB and link-local interfaces without login.",
            json!({}),
            &[],
        ),
        entry(
            "probe_handset",
            "Read the BB10 model, OS version and TLS fingerprint for one local IPv4 address without login.",
            json!({"address":{"type":"string"}}),
            &["address"],
        ),
        entry(
            "plan_bar_install",
            "Prepare a digest-bound BAR installation plan offline. This does not submit any packages or apply firmware patches.",
            json!({"address":{"type":"string"},"fingerprint":{"type":"string","pattern":"^[a-fA-F0-9]{64}$"},
                "bars":{"type":"array","minItems":1,"maxItems":64,"uniqueItems":true,
                    "items":{"type":"string","pattern":"^[a-fA-F0-9]{64}$"}},"reinstall_same_version":{"type":"boolean"}}),
            &["address", "fingerprint", "bars"],
        ),
    ]
}

fn call(name: &str, args: &Value, folder: &Path) -> Result<Value, String> {
    let allowed: &[&str] = match name {
        "bar_catalog" | "discover_handsets" => &[],
        "probe_handset" => &["address"],
        "plan_bar_install" => &["address", "fingerprint", "bars", "reinstall_same_version"],
        _ => return Err("Unknown read-only installer tool".into()),
    };
    if args
        .as_object()
        .unwrap()
        .keys()
        .any(|key| !allowed.contains(&key.as_str()))
    {
        return Err("Unexpected tool argument".into());
    }
    let string = |key| {
        args.get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{key} must be a string"))
    };
    match name {
        "bar_catalog" => scan(folder),
        "discover_handsets" => discover(),
        "probe_handset" => Ok(handset_json(&device::probe(string("address")?)?)),
        _ => {
            let bars = args["bars"]
                .as_array()
                .ok_or("bars must be an array")?
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .ok_or("Each BAR hash must be a string")
                })
                .collect::<Result<Vec<_>, _>>()?;
            let reinstall = args
                .get("reinstall_same_version")
                .map(|value| {
                    value
                        .as_bool()
                        .ok_or("reinstall_same_version must be a boolean")
                })
                .transpose()?
                .unwrap_or(false);
            let selection =
                Selection::new(string("address")?, string("fingerprint")?, &bars, reinstall)?;
            Ok(selection.plan(&catalog::scan(folder)?)?.report)
        }
    }
}
