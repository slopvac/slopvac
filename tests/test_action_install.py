"""The Action's install step: the default pins the latest stable wheel by hash.

The YAML steps run for real (`Install slopvac`, then `Check the slopvac version`)
with the pinned uv and a local wheel found through `UV_FIND_LINKS`, so uv itself
enforces the hashes. PyPI's answer is injected at the network boundary by a
`sitecustomize` module: the script reads one fixed HTTPS URL and nothing in the
environment redirects it. The resolver and the argument checks that need no uv
run in-process.
"""

from __future__ import annotations

import base64
import hashlib
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

import pytest
import yaml

from tests.workflow_expr import render

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "action_v3.py"
ACTION = ROOT / "action.yml"

spec = importlib.util.spec_from_file_location("action_v3_under_test", SCRIPT)
assert spec and spec.loader
action = importlib.util.module_from_spec(spec)
sys.path.insert(0, str(SCRIPT.parent))
spec.loader.exec_module(action)

SHIM = """\
import io, json, os, urllib.error, urllib.request

_real = urllib.request.urlopen


def _urlopen(url, *args, **kwargs):
    target = getattr(url, "full_url", url)
    if target != "https://pypi.org/pypi/slopvac/json":
        raise AssertionError(f"unexpected request: {target}")
    path = os.environ.get("FAKE_PYPI_JSON")
    if not path or not os.path.exists(path):
        raise urllib.error.URLError("unreachable")
    return io.BytesIO(open(path, "rb").read())


urllib.request.urlopen = _urlopen
"""


def build_wheel(directory: Path, version: str, marker: str = "") -> Path:
    """A pure-Python wheel whose `slopvac` console script prints its version."""
    dist = f"slopvac-{version}.dist-info"
    files = {
        "slopvac_stub.py": f"def main():\n    print('slopvac {version}')  # {marker}\n",
        f"{dist}/METADATA": f"Metadata-Version: 2.1\nName: slopvac\nVersion: {version}\n",
        f"{dist}/WHEEL": "Wheel-Version: 1.0\nGenerator: test\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
        f"{dist}/entry_points.txt": "[console_scripts]\nslopvac = slopvac_stub:main\n",
    }
    record = "".join(
        f"{name},sha256={base64.urlsafe_b64encode(hashlib.sha256(body.encode()).digest()).rstrip(b'=').decode()},{len(body)}\n"
        for name, body in files.items()
    )
    files[f"{dist}/RECORD"] = record + f"{dist}/RECORD,,\n"
    wheel = directory / f"slopvac-{version}-py3-none-any.whl"
    with zipfile.ZipFile(wheel, "w") as archive:
        for name, body in files.items():
            archive.writestr(name, body)
    return wheel


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


SDIST_SHA = hashlib.sha256(b"an sdist").hexdigest()


def pypi(version: str, *, wheels: tuple[str, ...], sdists: tuple[str, ...] = ()) -> dict:
    files = [
        {
            "packagetype": "bdist_wheel",
            "filename": f"slopvac-{version}-py3-none-any.whl",
            "digests": {"sha256": h},
            "yanked": False,
        }
        for h in wheels
    ] + [
        {
            "packagetype": "sdist",
            "filename": f"slopvac-{version}.tar.gz",
            "digests": {"sha256": h},
            "yanked": False,
        }
        for h in sdists
    ]
    return {"info": {"version": version}, "urls": files}


def steps() -> dict[str, dict]:
    loaded = yaml.safe_load(ACTION.read_text(encoding="utf-8"))["runs"]["steps"]
    return {s["name"]: s for s in loaded if "name" in s}


@pytest.fixture
def runner(tmp_path: Path):
    """Run the Action's own install and check steps against a local wheel index."""
    if shutil.which("uv") is None:
        pytest.fail(
            "uv is required for the Action install tests; install the pinned tool "
            "with `mise install` (uv 0.14.0, from mise.toml) and rerun"
        )
    links = tmp_path / "links"
    links.mkdir()
    shim = tmp_path / "shim"
    shim.mkdir()
    (shim / "sitecustomize.py").write_text(SHIM)
    temp = tmp_path / "runner-temp"
    temp.mkdir()

    def run(name: str, version: str = "", response: dict | None = None):
        step = steps()[name]
        context = {
            "inputs.version": version,
            "inputs.binary": "",
            "runner.temp": str(temp),
            "github.action_path": str(ROOT),
        }
        env = {
            k: v
            for k, v in os.environ.items()
            if not k.startswith(("PYPI_", "UV_", "FAKE_", "VERSION"))
        }
        env.update(
            {k: render(str(v), context) for k, v in step.get("env", {}).items()}
            | {
                "RUNNER_TEMP": str(temp),
                "PYTHONPATH": str(shim),
                "UV_FIND_LINKS": str(links),
                "UV_NO_INDEX": "1",
                "UV_OFFLINE": "1",
                "UV_CACHE_DIR": str(tmp_path / "uv-cache"),
                "UV_PYTHON_DOWNLOADS": "never",
                # An inherited override must change nothing.
                "PYPI_JSON_URL": (tmp_path / "evil.json").as_uri(),
            }
        )
        if response is not None:
            (tmp_path / "pypi.json").write_text(json.dumps(response))
            env["FAKE_PYPI_JSON"] = str(tmp_path / "pypi.json")
        return subprocess.run(
            ["bash", "-c", render(step["run"], context)],
            cwd=tmp_path,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )

    return run, links, temp


def test_empty_version_installs_the_latest_stable_wheel_pinned_with_its_hash(runner):
    run, links, temp = runner
    wheel = build_wheel(links, "3.0.0")
    done = run("Install slopvac", response=pypi("3.0.0", wheels=(sha(wheel),), sdists=(SDIST_SHA,)))
    assert done.returncode == 0, done.stdout + done.stderr
    requirements = (temp / "slopvac-requirements.txt").read_text()
    assert requirements.startswith("slopvac==3.0.0 ")
    assert f"--hash=sha256:{sha(wheel)}" in requirements
    assert SDIST_SHA not in requirements
    checked = run("Check the slopvac version")
    assert checked.returncode == 0, checked.stdout + checked.stderr
    out = subprocess.run([str(temp / "slopvac-bin" / "slopvac")], capture_output=True, text=True, check=False
    )
    assert out.stdout.strip() == "slopvac 3.0.0"


def test_a_wheel_that_does_not_match_its_hash_is_refused_by_uv(runner):
    run, links, temp = runner
    build_wheel(links, "3.0.0")
    done = run("Install slopvac", response=pypi("3.0.0", wheels=(hashlib.sha256(b"other").hexdigest(),)))
    assert done.returncode == 2, done.stdout + done.stderr
    assert "refusing an unpinned install" in done.stdout
    assert not (temp / "slopvac-bin" / "slopvac").exists()


def test_an_sdist_hash_never_makes_a_wheel_less_install_succeed(runner):
    run, links, temp = runner
    done = run("Install slopvac", response=pypi("3.0.0", wheels=(), sdists=(SDIST_SHA,)))
    assert done.returncode == 2, done.stdout + done.stderr
    assert not (temp / "slopvac-requirements.txt").exists()
    assert not (temp / "slopvac-bin" / "slopvac").exists()


def test_a_2x_default_is_refused_before_anything_installs(runner):
    run, links, temp = runner
    wheel = build_wheel(links, "2.18.1")
    done = run("Install slopvac", response=pypi("2.18.1", wheels=(sha(wheel),)))
    assert done.returncode == 1, done.stdout + done.stderr
    assert (
        "::error title=slopvac::slopvac 2.18.1 is older than 3.0; set `version: 3.0.0` (or later) "
        "on this Action"
    ) in done.stdout
    assert not (temp / "slopvac-venv").exists()
    assert not (temp / "slopvac-bin" / "slopvac").exists()


def test_a_2x_sdist_only_default_is_refused_with_the_upgrade_guidance(runner):
    run, _links, temp = runner
    done = run("Install slopvac", response=pypi("2.18.1", wheels=(), sdists=(SDIST_SHA,)))
    assert done.returncode == 1, done.stdout + done.stderr
    assert "slopvac 2.18.1 is older than 3.0; set `version: 3.0.0`" in done.stdout
    assert "no usable wheel" not in done.stdout + done.stderr
    assert not (temp / "slopvac-venv").exists()


def test_the_production_fetch_reads_pypi_over_https_whatever_the_environment_says(monkeypatch):
    seen: list[str] = []

    def urlopen(url, timeout):
        seen.append(url)
        raise OSError("stop")

    monkeypatch.setenv("PYPI_JSON_URL", "file:///etc/evil.json")
    monkeypatch.setattr(action.urllib.request, "urlopen", urlopen)
    with pytest.raises(OSError):
        action.fetch_pypi_json()
    assert seen == ["https://pypi.org/pypi/slopvac/json"]


def test_install_never_consults_the_environment_for_the_pypi_url(monkeypatch):
    monkeypatch.setenv("PYPI_JSON_URL", "file:///etc/evil.json")
    monkeypatch.setattr(subprocess, "run", lambda *a, **k: pytest.fail("ran uv"))

    def unreachable():
        raise OSError("down")

    with pytest.raises(action.ActionError):
        action.install({"VERSION": "", "PYPI_JSON_URL": "file:///etc/evil.json"}, fetch=unreachable)


@pytest.mark.parametrize(
    "response",
    [
        OSError("down"),
        ValueError("not json"),
        pypi("3.0.0rc1", wheels=(SDIST_SHA,)),
        pypi("3.0.0", wheels=()),
        pypi("3.0.0", wheels=("abc",)),
        pypi("3.0.0", wheels=(), sdists=(SDIST_SHA,)),
        {"info": {}, "urls": []},
    ],
    ids=["unreachable", "bad-json", "prerelease", "no-hashes", "bad-hash", "sdist-only", "no-version"],
)
def test_a_failed_resolve_never_falls_back_to_an_unpinned_install(monkeypatch, response):
    monkeypatch.setattr(subprocess, "run", lambda *a, **k: pytest.fail("ran uv"))

    def fetch():
        if isinstance(response, Exception):
            raise response
        return response

    with pytest.raises(action.ActionError):
        action.install({"VERSION": ""}, fetch=fetch)


def test_the_install_command_takes_wheels_only(monkeypatch, tmp_path):
    commands: list[list[str]] = []

    def run(command, check):
        commands.append(command)
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(subprocess, "run", run)
    env = {"VERSION": "", "RUNNER_TEMP": str(tmp_path), "UV_TOOL_BIN_DIR": str(tmp_path / "bin")}
    assert action.install(env, fetch=lambda: pypi("3.0.0", wheels=(SDIST_SHA,))) == 0
    (pip,) = [c for c in commands if c[:3] == ["uv", "pip", "install"]]
    assert "--require-hashes" in pip and "--no-deps" in pip
    assert pip[pip.index("--only-binary") + 1] == ":all:"


def test_an_explicit_version_passes_through_unchanged(monkeypatch):
    commands: list[list[str]] = []

    def run(command, check):
        commands.append(command)
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(subprocess, "run", run)
    assert action.install({"VERSION": "3.0.0rc9"}, fetch=lambda: pytest.fail("resolved")) == 0
    assert commands == [["uv", "tool", "install", "--quiet", "slopvac==3.0.0rc9"]]


@pytest.mark.compat("action:input:version")
def test_the_version_input_installs_exactly_that_release(runner, tmp_path, monkeypatch):
    # `uv tool install` keeps the tool environment under XDG_DATA_HOME: keep it in the test.
    monkeypatch.setenv("XDG_DATA_HOME", str(tmp_path / "data"))
    run, links, temp = runner
    build_wheel(links, "3.0.1")
    build_wheel(links, "3.0.2")
    done = run("Install slopvac", version="3.0.1")
    assert done.returncode == 0, done.stdout + done.stderr
    checked = run("Check the slopvac version", version="3.0.1")
    assert checked.returncode == 0, checked.stdout + checked.stderr
    out = subprocess.run(
        [str(temp / "slopvac-bin" / "slopvac")], capture_output=True, text=True, check=False
    )
    assert out.stdout.strip() == "slopvac 3.0.1"
