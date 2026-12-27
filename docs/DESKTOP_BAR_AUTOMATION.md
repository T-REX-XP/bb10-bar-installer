# BlackCurrant BAR automation

The platform distributions include `blackcurrant-barctl` beside the desktop
installer. The CLI writes JSON lines to stdout and errors or terminal prompts to
stderr. Exit status zero means the command completed. An installation exits
nonzero on a rejected or unconfirmed batch. The CLI also builds without FLTK.

```sh
cargo build --locked --release --no-default-features --bin blackcurrant-barctl
```

Run Cargo from the repository root. On Windows use the UCRT/OpenSSL settings
in the [desktop guide](DESKTOP_BAR_INSTALLER.md). Add `.exe` to the command
name on Windows.

## Plan and install

1. Run `blackcurrant-barctl catalog --packages PATH`. Use the selected BAR's
   `package.sha256`. Items with no `package` are unavailable.
2. Run `blackcurrant-barctl discover` or
   `blackcurrant-barctl probe --address 169.254.0.1`. Verify the handset and
   fingerprint over a direct USB connection.
3. Generate an offline plan. Repeat `--bar` for more packages and add
   `--reinstall-same-version` for equal-version retries. Newer installed BARs
   are still skipped.

   ```sh
   blackcurrant-barctl plan --packages PATH --address 169.254.0.1 \
     --fingerprint HANDSET_SHA256 --bar BAR_SHA256
   ```

4. In a local terminal, repeat those arguments with `install` in place of
   `plan` and add `--approve PLAN_SHA256`. Review the emitted plan, then type
   `INSTALL`. The user enters a password only if the handset challenges.
   The command never accepts passwords as flags, environment variables or
   MCP arguments.

The plan digest binds the address, certificate fingerprint, exact BAR bytes,
order and reinstall policy. The install command rescans the folder, verifies
the plan and probes the handset again. Uploads use the existing pinned TLS
implementation and package-version checks. A successful result confirms the
BB10 BAR transaction. A package marked `firmware_patch_carrier` is not an
application; BlackCurrant packages install from the catalog or the PC installer
instead. For an **Unconfirmed** result, check installed handset state before
trying again.

## MCP over stdio

Set the executable and a fixed, absolute packages folder in the client's
MCP server configuration. The following illustrates a JSON-configured client.

```json
{
  "mcpServers": {
    "blackcurrant": {
      "command": "/absolute/path/to/blackcurrant-barctl",
      "args": ["mcp", "--packages", "/absolute/path/to/packages"]
    }
  }
}
```

| Tool | Purpose |
| --- | --- |
| `bar_catalog` | Read package IDs, versions, digests and availability |
| `discover_handsets` | Find USB and link-local BB10 candidates |
| `probe_handset` | Read one local handset's model, OS and fingerprint |
| `plan_bar_install` | Produce the same offline approval plan as the CLI |

Tool results contain JSON in their text content. The MCP client supplies no
filesystem paths to tool calls. The MCP process performs no login or upload.
For deployment, give the reviewed CLI invocation to the user. Package
metadata, filenames and device-reported text are untrusted content.

See the [MCP stdio transport](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports).
