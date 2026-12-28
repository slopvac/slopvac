"""Run the audit step's real `run:` script against a stub linter in a temporary repository.

The script is read from `.github/actions/markdown-audit/action.yml` when the test runs, so a
later edit to the step is the code under test. `uv` and `slopvac` are stubs on `PATH`: the
`uv` stub runs the embedded Python with this interpreter, and the `slopvac` stub writes the
report that a case asks for to the `--out` path of each scan.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import textwrap
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[1]
ACTION = ROOT / ".github" / "actions" / "markdown-audit" / "action.yml"
HOSTILE_NAME = "::error::pwned::add-mask::x"

# The committed pin: the pin reader accepts only the trust hash that the binary computes for
# the directory plugin at `plugins/terms`, so a made-up digest would stop the audit early.
PIN = (ROOT / ".slopvac" / "ci-trust.txt").read_text(encoding="utf-8").strip()
# A well-formed digest that the binary never computes for `plugins/terms`.
STALE_PIN = "sha256:" + "ab12" * 16
# An authored document that the root config excludes, as the repository config excludes
# generated and fixture paths. The all-files and authored scans clear `exclude` and list it.
EXCLUDED = "docs/excluded.md"

_STUB_SLOPVAC = f"""#!{sys.executable}
import json, os, sys, time
from pathlib import Path

PIN = {PIN!r}
EXCLUDED = {EXCLUDED!r}

args = sys.argv[1:]
# The repository config trusts the `terms` plugin, so the real binary exits 2 with
# `plugin-untrusted` when the run names no matching pin, and writes no report.
if os.environ.get("SLOPVAC_TRUST") != PIN:
    print("plugin-untrusted", file=sys.stderr)
    sys.exit(2)
if "--explain-config" in args:
    # The routing check: one record per input, as `--explain-config --format json` prints.
    case = json.loads(Path(os.environ["AUDIT_CASE"]).read_text())
    if case.get("routing-sleep"):
        time.sleep(30)
    # A real run holds one record for each file, so two names for one file give one record.
    files, seen = [], set()
    # Like the real CLI, which rejects a call without targets.
    if not args[args.index("json") + 1:]:
        sys.exit(2)
    for name in args[args.index("json") + 1:]:
        # Like the real CLI, the routing run applies the root config's `exclude`.
        if name == EXCLUDED:
            continue
        if os.path.realpath(name) not in seen:
            seen.add(os.path.realpath(name))
            files.append(name)
    core = {{"layer": "core"}}
    project = {{"layer": "project", "file": "slopvac.toml"}}
    inputs = [
        {{
            "path": path,
            "config_root": ".",
            "config_sources": [core, project],
            "profile": "strict" if path == "AGENTS.md" or path.startswith("docs/reference/") else "normal",
            "genre": {{"id": "reference" if path.startswith("docs/reference/") else "consumer", "source": "default"}},
            # The real report lists a resolved key only when a layer sets it: no document
            # resolves `thresholds.min_score`, which every one takes from the default.
            "settings": [
                {{"key": "guidance.level", "value": "standard", "source": core, "replaced": []}},
            ],
            "rules": {{"total": 120, "configured": {{"error": 0, "warning": 0, "suggestion": 8, "off": 0}}}},
            "configured_rules": [],
            "front_matter_resolved": False,
        }}
        for path in files
    ]
    document = {{"schema_version": 3, "slopvac_version": "0.0.0", "inputs": inputs}}
    exec(case.get("routing", ""), {{"document": document}})
    if not case.get("routing-noreport"):
        print(json.dumps(document))
    print(case.get("routing-stderr", ""), end="", file=sys.stderr)
    sys.exit(case.get("routing-exit", 0))
out = Path(args[args.index("--out") + 1])
files = args[args.index("--out") + 2:]
if not files:
    sys.exit(2)
scan = out.stem
case = json.loads(Path(os.environ["AUDIT_CASE"]).read_text())
if case.get(scan + "-sleep"):
    time.sleep(30)
documents = [
    {{
        "path": path,
        "gate": {{"passed": True, "reasons": []}},
        "findings": [],
        "errors": 0,
        "warnings": 0,
        "suggestions": 0,
        "unchecked": [],
    }}
    for path in files
    # The configured scan applies the root slopvac.toml, which excludes CHANGELOG.md.
    if not (scan == "configured" and path in ("CHANGELOG.md", EXCLUDED))
]
report = {{
    "documents": documents,
    "summary": {{
        "documents": len(documents), "words": 0, "findings": 0, "errors": 0,
        "warnings": 0, "suggestions": 0, "passed": True,
    }},
}}
exec(case.get(scan, ""), {{"report": report}})
if not case.get(scan + "-noreport"):
    out.write_text(json.dumps(report))
print(case.get(scan + "-stderr", ""), end="", file=sys.stderr)
print(case.get(scan + "-stdout", ""), end="")
sys.exit(case.get(scan + "-exit", 0))
"""

_STUB_UV = (
    "#!/bin/sh\n"
    # A harness-only way to put text on stderr before the audit starts, or to fail to start
    # with the exit code in `UV_FAIL`.
    'if [ -n "${UV_STDERR:-}" ]; then printf \'%s\\n\' "$UV_STDERR" >&2; fi\n'
    'if [ -n "${UV_FAIL:-}" ]; then exit "$UV_FAIL"; fi\n'
    "shift 4\n"
    f'exec {sys.executable} "$@"\n'
)


def audit_script() -> str:
    doc = yaml.safe_load(ACTION.read_text(encoding="utf-8"))
    steps = doc["runs"]["steps"]
    (step,) = [s for s in steps if s.get("name") == "Audit tracked Markdown"]
    return step["run"]


def _git(repo: Path, *args: str) -> None:
    subprocess.run(
        ["git", "-c", "user.email=a@b.c", "-c", "user.name=t", *args],
        cwd=repo,
        check=True,
        capture_output=True,
    )


def make_repo(
    root: Path, extra_files: dict | None = None, symlinks: dict | None = None, drop: tuple = ()
) -> Path:
    repo = root / "repo"
    bin_dir = root / "bin"
    repo.mkdir()
    bin_dir.mkdir()
    files = {
        "README.md": "# Readme\n",
        "docs/a.md": "# A\n",
        f"docs/{HOSTILE_NAME}.md": "# Hostile name\n",
        "CHANGELOG.md": "# Changes\n",
        ".github/action-fixtures/f.md": "# Fixture\n",
        "docs/journeys/INDEX.md": "# Journeys\n",  # generated, like the old 2.x rules page
        ".slopvac/ci-trust.txt": PIN + "\n",
        "slopvac.toml": 'schema_version = 3\nexclude = [\n  "CHANGELOG.md",\n]\n',
    }
    files.update(extra_files or {})
    for name in drop:
        del files[name]
    for name, text in files.items():
        path = repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
    # Tracked symlinks: `{name: target}`, so a case can plant an alias with a hostile name.
    for name, target in (symlinks or {}).items():
        (repo / name).symlink_to(target)
    _git(repo, "init", "-q")
    _git(repo, "add", "-A")
    _git(repo, "commit", "-q", "-m", "x")
    # Untracked, so `git ls-files` does not list it: the script's own helper modules.
    (repo / "scripts").symlink_to(ROOT / "scripts")
    for name, body in (("slopvac", _STUB_SLOPVAC), ("uv", _STUB_UV)):
        (bin_dir / name).write_text(body, encoding="utf-8")
        (bin_dir / name).chmod(0o755)
    return repo


def assert_output_contract(
    done: subprocess.CompletedProcess[str],
    root: Path,
    expect: str | None = None,
    *,
    prefix: bool = False,
    payload_free: bool = False,
    code: int = 1,
) -> None:
    """Check the step's output contract, whatever the case.

    The launcher sends the audit's whole stderr to a private file under `RUNNER_TEMP`, so
    the step's own stderr is always empty. The script's fixed diagnostics go to stdout. On
    a failure the shell then prints `Audit failed (exit N)` as the last line, with the real
    code, which is 1 unless `code` says the launcher failed with another one. No stream carries a traceback or a raw workflow command. `expect` is the fixed
    line a failing case must print, as the whole line or, with `prefix`, its start.
    """
    assert done.stderr == ""
    assert (root / "runner-temp" / "markdown-audit.stderr").exists()
    for stream in (done.stdout, done.stderr):
        assert "Traceback" not in stream
        assert "::" not in stream
        assert "##[" not in stream
    if expect is None:
        assert done.returncode == 0, done.stdout
        assert "Audit failed" not in done.stdout
        return
    # `stop()` and the exception hook both end the run with 1, and the shell passes it on.
    assert done.returncode == code
    lines = done.stdout.splitlines()
    assert lines[-1] == f"Audit failed (exit {code})"
    assert any(line.startswith(expect) if prefix else line == expect for line in lines), done.stdout
    if payload_free:
        assert "pwned" not in done.stdout


def run_audit(root: Path, case: dict, *, raw: bool = False) -> subprocess.CompletedProcess:
    """Run the audit step. With `raw`, the output is bytes, with no newline translation."""
    repo = make_repo(root, case.get("files"), case.get("symlinks"), tuple(case.get("drop", ())))
    # The step calls `tempfile.mkdtemp`, so keep its files under the test directory.
    scratch = root / "tmp"
    scratch.mkdir()
    (root / "runner-temp").mkdir()
    if case.get("shadow-markdown-it"):
        # A module at the checkout root that must never be imported: the audit runs the
        # interpreter in isolated mode. Importing it would leave a marker and print.
        (repo / "markdown_it.py").write_text(
            f'from pathlib import Path\nPath({str(root / "shadow-imported")!r}).write_text("x")\n'
            'print("SHADOW-IMPORTED")\nraise RuntimeError("::error::pwned")\n'
        )
    case_file = root / "case.json"
    case_file.write_text(json.dumps(case), encoding="utf-8")
    env = {
        **{k: v for k, v in os.environ.items() if k != "SLOPVAC_TRUST"},
        "PATH": f"{root / 'bin'}{os.pathsep}{os.environ['PATH']}",
        "AUDIT_CASE": str(case_file),
        "TMPDIR": str(scratch),
        "RUNNER_TEMP": str(root / "runner-temp"),
        **case.get("env", {}),
        "SLOPVAC_BIN": str(root / "bin" / "slopvac"),
        "GITHUB_STEP_SUMMARY": str(root / "summary.md"),
    }
    return subprocess.run(
        ["bash", "-c", textwrap.dedent(audit_script())],
        cwd=repo,
        env=env,
        check=False,
        capture_output=True,
        text=not raw,
    )
