# BlackCurrant desktop installer

- Keep GUI, CLI and MCP package validation and handset transport on the shared
  Rust core. Keep the CLI buildable without FLTK.
- Keep MCP inspection and planning read-only. Install from a local terminal
  using the same reviewed plan, confirmed handset fingerprint and package bytes.
- Keep passwords and session data out of flags, tool results and logs.
- Distinguish the BB10 installation acknowledgement from firmware patch
  activation. Verify the latter through the firmware project.
- Run Rust tests and a stdio initialize/list/call smoke test before releasing.
  Use the previous BAR bundle to validate version bumps when repackaging changes.
- For Online modules registry, manifest, or artwork changes, use the shared
  [BC Manager registry skill](https://github.com/T-REX-XP/bc-manager/blob/main/.agents/skills/bc-manager-registry/SKILL.md)
  and [registry protocol](https://github.com/T-REX-XP/bc-manager/blob/main/registry/README.md).
  Prefer the corresponding files in the local BC Manager checkout when present.
