"""Fail unless the workspace's clippy.toml refuses a spawn outside the fork fence.

`Command::spawn`, `Command::output` and `Command::status` must each fire
`clippy::disallowed_methods` (see `slopvac_fs::fork_fence`), so no spawn can bypass the fence
unnoticed. The check runs Clippy with the workspace configuration on a fixture crate and reads
the diagnostics from Clippy's JSON output. The fixture calls each method once, in a function of
its own, and a control function calls methods of the same names on another type. Each
diagnostic is charged to the fixture function that holds it, and the check requires exactly one
per method by name, so a rule that goes missing fails the check instead of shrinking it.

The fixture uses only `std`, so Clippy builds it offline in a few seconds. It runs from the
workspace root, so rustup picks the pinned toolchain of rust-toolchain.toml.

Usage: python3 scripts/ci/check_spawn_lint.py [ROOT]
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

FIXTURE = """\
use std::process::Command;

/// Methods named like the refused ones on another type, which the lint leaves alone.
pub struct Local;

impl Local {
    pub fn spawn(&self) {}
    pub fn output(&self) {}
    pub fn status(&self) {}
}

pub fn control() {
    Local.spawn();
    Local.output();
    Local.status();
    let _ = Command::new("true").arg("x").get_program();
}

pub fn bare_spawn() -> std::io::Result<std::process::Child> {
    Command::new("true").spawn()
}

pub fn bare_output() -> std::io::Result<std::process::Output> {
    Command::new("true").output()
}

pub fn bare_status() -> std::io::Result<std::process::ExitStatus> {
    Command::new("true").status()
}
"""

# Its own `[workspace]`, so Cargo does not take it for a member of the slopvac workspace.
MANIFEST = """\
[package]
name = "bare-spawn"
version = "0.0.0"
edition = "2024"

[workspace]
"""

EXPECTED = {
    "bare_output": ["std::process::Command::output"],
    "bare_spawn": ["std::process::Command::spawn"],
    "bare_status": ["std::process::Command::status"],
}


def function_at(line: int) -> str | None:
    """The top-level fixture function at or above the 1-based `line`, or None above the first."""
    name = None
    for number, text in enumerate(FIXTURE.splitlines(), start=1):
        if number > line:
            break
        if text.startswith("pub fn "):
            name = text.removeprefix("pub fn ").split("(")[0]
    return name


def fired(stdout: str) -> dict[str | None, list[str]]:
    """The fixture function of each `disallowed_methods` diagnostic, and the method it names."""
    found: dict[str | None, list[str]] = {}
    for raw in stdout.splitlines():
        if not raw.strip():
            continue
        record = json.loads(raw)
        if record.get("reason") != "compiler-message":
            continue
        message = record["message"]
        if (message.get("code") or {}).get("code") != "clippy::disallowed_methods":
            continue
        text = message["message"]
        parts = text.split("`")
        method = parts[1] if len(parts) > 1 else text
        found.setdefault(function_at(message["spans"][0]["line_start"]), []).append(method)
    return found


def main(argv: list[str]) -> int:
    root = Path(argv[1] if len(argv) > 1 else Path(__file__).resolve().parents[2]).resolve()
    with tempfile.TemporaryDirectory() as tmp:
        crate = Path(tmp)
        (crate / "src").mkdir()
        (crate / "Cargo.toml").write_text(MANIFEST)
        (crate / "src" / "lib.rs").write_text(FIXTURE)
        env = {k: v for k, v in os.environ.items() if k not in {"RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"}}
        env["CARGO_TARGET_DIR"] = str(crate / "target")
        env["CLIPPY_CONF_DIR"] = str(root)
        out = subprocess.run(
            [
                "cargo",
                "clippy",
                "--quiet",
                "--offline",
                "--message-format=json",
                "--manifest-path",
                str(crate / "Cargo.toml"),
            ],
            cwd=root,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
    if out.returncode != 0:
        sys.stderr.write(f"check_spawn_lint: clippy failed (exit {out.returncode}):\n{out.stderr}")
        return 1
    got = fired(out.stdout)
    if got != EXPECTED:
        sys.stderr.write(
            "check_spawn_lint: clippy.toml does not refuse each bare spawn method exactly once.\n"
            f"  expected: {json.dumps(EXPECTED, sort_keys=True)}\n"
            f"  got:      {json.dumps({str(k): v for k, v in got.items()}, sort_keys=True)}\n"
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
