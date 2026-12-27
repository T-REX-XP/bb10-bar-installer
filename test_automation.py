#!/usr/bin/env python3
"""Exercise the CLI and MCP transport against an offline BAR fixture."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import zipfile

from package_distro import check_version_bumps, pack_apps


def check_withdrawn_bundle(folder, fixture):
    inputs = folder / "release-input"
    inputs.mkdir()
    loose = inputs / "renamed.bar"
    previous = folder / "previous.zip"
    current = folder / "current.zip"
    for package_id, package_name in (
        ("fictional", "cloud.futurein.blackcurrant.patch.volte"),
        ("testDev_patch_volted6994893", "cloud.example.renamed"),
    ):
        with zipfile.ZipFile(loose, "w") as archive:
            archive.writestr("META-INF/MANIFEST.MF",
                             f"Package-Type: application\nPackage-Id: {package_id}\n"
                             f"Package-Name: {package_name}\nPackage-Version: 1.0.0.1\n")
        with zipfile.ZipFile(previous, "w") as archive:
            archive.write(loose, "nested/renamed.bar")
        try:
            pack_apps(inputs, current)
        except ValueError as error:
            assert "withdrawn VoLTE BAR" in str(error)
        else:
            raise AssertionError("Release accepted a withdrawn loose BAR")
        loose.unlink()
        nested = inputs / "nested.zip"
        nested.write_bytes(previous.read_bytes())
        try:
            pack_apps(inputs, current)
        except ValueError as error:
            assert "withdrawn VoLTE BAR" in str(error)
        else:
            raise AssertionError("Release accepted a withdrawn BAR inside a ZIP")
        nested.unlink()

    (inputs / "fixture.bar").write_bytes(fixture.read_bytes())
    assert pack_apps(inputs, current) == 1
    check_version_bumps(previous, current)


def main(executable):
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        with zipfile.ZipFile(folder / "fixture.bar", "w") as archive:
            archive.writestr(
                "META-INF/MANIFEST.MF",
                "Package-Type: application\r\nPackage-Id: fixture\r\n"
                "Package-Name: cloud.futurein.blackcurrant.patch.fixture\r\n"
                "Application-Name: Fixture\r\nPackage-Version: 1.0.0.1\r\n",
            )
        with tempfile.TemporaryDirectory() as release_work:
            check_withdrawn_bundle(Path(release_work), folder / "fixture.bar")
        command = [str(executable)]
        args = ["--packages", work]
        result = subprocess.check_output([*command, "catalog", *args], text=True)
        item = json.loads(result)["items"][0]["package"]
        assert item["id"] == "fixture" and item["firmware_patch_carrier"]
        address, fingerprint = "169.254.0.1", "a" * 64
        selection = [
            *args, "--address", address, "--fingerprint", fingerprint, "--bar", item["sha256"]
        ]
        plan = json.loads(subprocess.check_output([*command, "plan", *selection], text=True))
        denied = subprocess.run(
            [*command, "install", *selection, "--approve", plan["plan_sha256"]],
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=15,
        )
        assert denied.returncode != 0 and "local terminal" in denied.stderr

        def request(identifier, method, params=None):
            envelope = {"jsonrpc": "2.0", "method": method}
            if identifier is not None:
                envelope["id"] = identifier
            if params is not None:
                envelope["params"] = params
            return json.dumps(envelope)

        traffic = [
            request(1, "initialize", {"protocolVersion": "2025-11-25"}),
            request(None, "notifications/initialized"),
            request(2, "tools/list"),
            request(3, "tools/call", {"name": "plan_bar_install", "arguments": {
                "address": address, "fingerprint": fingerprint, "bars": [item["sha256"]],
            }}),
            request(4, "tools/call", {"name": "bar_catalog", "arguments": {"path": "outside"}}),
            request(5, "tools/call", {"name": "install", "arguments": {}}),
        ]
        server = subprocess.run(
            [*command, "mcp", *args], input="\n".join(traffic) + "\n",
            check=True, capture_output=True, text=True, timeout=15,
        )
        replies = [json.loads(line) for line in server.stdout.splitlines()]
        assert [reply["id"] for reply in replies] == [1, 2, 3, 4, 5]
        assert replies[0]["result"]["protocolVersion"] == "2025-11-25"
        tools = replies[1]["result"]["tools"]
        assert {tool["name"] for tool in tools} == {
            "bar_catalog", "discover_handsets", "probe_handset", "plan_bar_install"
        }
        assert json.loads(replies[2]["result"]["content"][0]["text"]) == plan
        assert replies[3]["result"]["isError"] and replies[4]["result"]["isError"]
        print("CLI and MCP automation checks passed")


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())
