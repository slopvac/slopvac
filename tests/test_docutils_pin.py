"""One docutils version, with hashes, in every place that runs it.

The Rust and release jobs once used 0.21.2 from a hashed file while the pytest job
installed 0.23 unhashed, and the locked dev environment resolved 0.23, so the RST
goldens and fixtures could pass in one job and fail in another.
"""

from __future__ import annotations

import copy
import re
import shlex
import tomllib

from tests.test_ci_routing import ROOT, load

RST = ROOT / "crates/slopvac-engine/tests/fixtures/rst"
PIN_FILE = "crates/slopvac-engine/tests/fixtures/rst/requirements-docutils.pip"
# Each job that runs docutils must install the hashed pin file.
JOBS_WITH_DOCUTILS = {
    # The pytest lanes take docutils from the locked dev extra, which the tests below pin
    # to the same version.
    "test.yml": ["rust"],
    "release-gate.yml": ["release-gate"],
}


def pin_file_version(text: str) -> str | None:
    match = re.search(r"^docutils==(\S+)", text, re.M)
    return match.group(1) if match else None


def pyproject_version(data: dict) -> str | None:
    for requirement in data["project"]["optional-dependencies"]["dev"]:
        match = re.fullmatch(r"docutils==(\S+)", requirement.strip())
        if match:
            return match.group(1)
    return None


def lock_version(data: dict) -> str | None:
    for package in data["package"]:
        if package["name"] == "docutils":
            return package["version"]
    return None


def disagreements(pin_text: str, pyproject: dict, lock: dict) -> set[str]:
    """The sources whose docutils version differs from the pin file's."""
    wanted = pin_file_version(pin_text)
    found = {"pyproject": pyproject_version(pyproject), "uv.lock": lock_version(lock)}
    return {name for name, version in found.items() if version != wanted or not wanted}


def pip_install_commands(run: str) -> list[list[str]]:
    """Each `pip install` command of a run script, split into arguments.

    A `\\` continuation joins lines; a newline, `;`, `&&`, `||` or `|` ends a command.
    """
    joined = re.sub(r"\\\n", " ", run)
    commands = []
    for part in re.split(r"\n|;|&&|\|\|?", joined):
        try:
            words = shlex.split(part)
        except ValueError:
            continue
        for i in range(len(words) - 1):
            if words[i].endswith("pip") and words[i + 1] == "install":
                commands.append(words[i + 2 :])
                break
    return commands


def has_hashed_install(run: str) -> bool:
    """True when one install command takes `--require-hashes` and `-r <pin file>` exactly."""
    for args in pip_install_commands(run):
        wants_file = any(
            flag in ("-r", "--requirement") and value == PIN_FILE
            for flag, value in zip(args, args[1:])
        )
        if wants_file and "--require-hashes" in args:
            return True
    return False


def jobs_without_hashed_install(workflow: dict, jobs: list[str]) -> list[str]:
    missing = []
    for job in jobs:
        runs = [str(s.get("run", "")) for s in workflow["jobs"][job].get("steps", [])]
        if not any(has_hashed_install(run) for run in runs):
            missing.append(job)
    return missing


PIN_TEXT = (RST / "requirements-docutils.pip").read_text()
PYPROJECT = tomllib.loads((ROOT / "pyproject.toml").read_text())
LOCK = tomllib.loads((ROOT / "uv.lock").read_text())


def test_the_pin_file_names_one_version_with_hashes():
    assert pin_file_version(PIN_TEXT) is not None
    assert len(re.findall(r"^docutils==", PIN_TEXT, re.M)) == 1
    assert re.search(r"--hash=sha256:[0-9a-f]{64}", PIN_TEXT)


def test_the_generator_requires_the_pinned_version():
    version = pin_file_version(PIN_TEXT)
    source = (RST / "generate.py").read_text()
    assert f'DOCUTILS_VERSION = "{version}"' in source


def test_the_pin_file_the_pyproject_pin_and_the_lock_agree():
    assert disagreements(PIN_TEXT, PYPROJECT, LOCK) == set()


def test_a_drifting_pyproject_or_lock_is_reported():
    pin = "docutils==0.21.2 \\\n    --hash=sha256:aa\n"
    pyproject = {"project": {"optional-dependencies": {"dev": ["docutils==0.21.2"]}}}
    lock = {"package": [{"name": "docutils", "version": "0.21.2"}]}
    assert disagreements(pin, pyproject, lock) == set()
    assert disagreements(pin.replace("0.21.2", "0.23"), pyproject, lock) == {
        "pyproject",
        "uv.lock",
    }
    lock_023 = {"package": [{"name": "docutils", "version": "0.23"}]}
    assert disagreements(pin, pyproject, lock_023) == {"uv.lock"}
    loose = {"project": {"optional-dependencies": {"dev": ["docutils>=0.21"]}}}
    assert disagreements(pin, loose, lock) == {"pyproject"}


def test_each_job_that_runs_docutils_installs_the_hashed_pin_file():
    for name, jobs in JOBS_WITH_DOCUTILS.items():
        assert jobs_without_hashed_install(load(name), jobs) == [], name


def test_a_job_without_the_install_step_is_reported():
    workflow = copy.deepcopy(load("test.yml"))
    steps = workflow["jobs"]["rust"]["steps"]
    workflow["jobs"]["rust"]["steps"] = [
        s for s in steps if PIN_FILE not in str(s.get("run", ""))
    ]
    assert jobs_without_hashed_install(workflow, ["rust"]) == ["rust"]
    unhashed = copy.deepcopy(load("test.yml"))
    for step in unhashed["jobs"]["rust"]["steps"]:
        step["run"] = str(step.get("run", "")).replace("--require-hashes", "")
    assert jobs_without_hashed_install(unhashed, ["rust"]) == ["rust"]


def _workflow_running(run: str) -> dict:
    return {"jobs": {"rust": {"steps": [{"run": run}]}}}


def test_the_two_flags_must_share_one_install_command():
    first = f"pip install -r {PIN_FILE}"
    second = "pip install --require-hashes other"
    both = f"pip install --require-hashes \\\n  -r {PIN_FILE}"
    split_runs = {
        "newline": f"{first}\n{second}",
        "semicolon": f"{first}; {second}",
        "and-and": f"{first} && {second}",
    }
    for label, run in split_runs.items():
        assert jobs_without_hashed_install(_workflow_running(run), ["rust"]) == ["rust"], label
    assert jobs_without_hashed_install(_workflow_running(both), ["rust"]) == []
    # A flag value is an exact argument, not a substring of another path.
    lookalike = f"pip install --require-hashes -r {PIN_FILE}.bak"
    assert jobs_without_hashed_install(_workflow_running(lookalike), ["rust"]) == ["rust"]


def test_no_workflow_pins_docutils_inline():
    for name in ("test.yml", "release-gate.yml"):
        text = (ROOT / ".github/workflows" / name).read_text().replace(PIN_FILE, "")
        assert not re.search(r"docutils\s*[=<>~]=?", text), name
