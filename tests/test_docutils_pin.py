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

import yaml

from tests.test_ci_routing import ROOT, load

RST = ROOT / "crates/slopvac-engine/tests/fixtures/rst"
PIN_FILE = "crates/slopvac-engine/tests/fixtures/rst/requirements-docutils.pip"
# Each job that runs docutils must install the hashed pin file.
JOBS_WITH_DOCUTILS = {
    # The pytest lanes take docutils from the locked dev extra, which the tests below pin
    # to the same version.
    "test.yml": ["rust"],
}
# The one install of the pin file for the jobs that run the accuracy ratchet: it also names
# the interpreter in SLOPVAC_RST_CONVERTER, which the ratchet needs to read the corpus's
# RST entries (crates/slopvac-engine/tests/it/accuracy.rs).
PINNED_DOCUTILS = ".github/actions/pinned-docutils"
# Each job that runs the ratchet, and the step that runs it.
RATCHET_STEPS = {
    ("accuracy.yml", "accuracy"): "Accuracy gate",
    ("publish-pypi.yml", "evals"): "Offline accuracy gate",
    # The `nightly` nextest profile holds the ratchet.
    ("heavy.yml", "rust"): "Test (nightly tier)",
    ("rust-coverage.yml", "coverage"): "Run the nightly tier with coverage",
    # The release gate's `accuracy` item.
    ("release-gate.yml", "release-gate"): "Run the release gate (command items)",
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


def ratchet_step_without_the_converter(steps: list[dict], ratchet: str) -> bool:
    """True unless a step before `ratchet` runs the pinned-docutils action whenever it runs.

    The install step must carry no condition or the condition of the ratchet step.
    """
    names = [s.get("name") for s in steps]
    at = names.index(ratchet)
    wanted = (None, steps[at].get("if"))
    return not any(
        s.get("uses") == f"./{PINNED_DOCUTILS}" and s.get("if") in wanted for s in steps[:at]
    )


def runs_the_ratchet(run: str) -> bool:
    """True when a run script selects the accuracy ratchet: by its module filter, through
    the `nightly` nextest profile, or as the release gate's `accuracy` item."""
    return (
        "accuracy::" in run
        or re.search(r"--profile[ =]nightly\b", run) is not None
        or "release_gate.py" in run
    )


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


def _pinned_docutils_run() -> str:
    action = yaml.safe_load((ROOT / PINNED_DOCUTILS / "action.yml").read_text())
    assert action["runs"]["using"] == "composite"
    return "\n".join(str(s.get("run", "")) for s in action["runs"]["steps"])


def test_the_pinned_docutils_action_installs_the_pin_file_and_names_the_converter():
    run = _pinned_docutils_run()
    assert has_hashed_install(run)
    assert re.search(r'echo "SLOPVAC_RST_CONVERTER=[^"]+/bin/python" >> "\$GITHUB_ENV"', run)


def test_each_ratchet_job_installs_the_converter_before_the_ratchet():
    for (name, job), ratchet in RATCHET_STEPS.items():
        steps = load(name)["jobs"][job]["steps"]
        (step,) = [s for s in steps if s.get("name") == ratchet]
        assert runs_the_ratchet(str(step.get("run", ""))), (name, ratchet)
        assert not ratchet_step_without_the_converter(steps, ratchet), (name, job)


def test_every_job_that_runs_the_ratchet_is_listed():
    found = set()
    for path in sorted((ROOT / ".github/workflows").glob("*.yml")):
        for job, body in (load(path.name).get("jobs") or {}).items():
            for step in body.get("steps", []):
                if runs_the_ratchet(str(step.get("run", ""))):
                    found.add((path.name, job, step.get("name")))
    # heavy.yml's OS surface runs only the units of scripts/ci/os_surface.py, which hold no
    # ratchet.
    found.discard(("heavy.yml", "rust", "Test the OS surface (nightly tier)"))
    assert found == {(name, job, step) for (name, job), step in RATCHET_STEPS.items()}


def test_a_ratchet_without_the_converter_before_it_or_under_its_condition_is_reported():
    install = {"uses": f"./{PINNED_DOCUTILS}"}
    ratchet = {"name": "Ratchet", "if": "matrix.full", "run": "cargo nextest run"}
    assert not ratchet_step_without_the_converter([install, ratchet], "Ratchet")
    same_if = {**install, "if": "matrix.full"}
    assert not ratchet_step_without_the_converter([same_if, ratchet], "Ratchet")
    assert ratchet_step_without_the_converter([ratchet, install], "Ratchet")
    narrower = {**install, "if": "matrix.name == 'linux-x64'"}
    assert ratchet_step_without_the_converter([narrower, ratchet], "Ratchet")
    assert ratchet_step_without_the_converter([ratchet], "Ratchet")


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
    files = [ROOT / ".github/workflows" / name for name in ("test.yml", "release-gate.yml")]
    files.append(ROOT / PINNED_DOCUTILS / "action.yml")
    for path in files:
        text = path.read_text().replace(PIN_FILE, "")
        assert not re.search(r"docutils\s*[=<>~]=?", text), path.name


def test_the_zizmor_line_waivers_name_the_pinned_docutils_lines():
    """zizmor waives the action's calls and its environment-file writes by line; an edit that
    moves a line must move its waiver."""
    config = yaml.safe_load((ROOT / ".github/zizmor.yml").read_text())["rules"]
    waived = config["self-repository"]["ignore"] + config["github-env"]["ignore"]
    files = {
        "action.yml": ROOT / PINNED_DOCUTILS / "action.yml",
        **{name: ROOT / ".github/workflows" / name for name, _ in RATCHET_STEPS},
    }
    lines = {}
    for entry in waived:
        name, _, line = entry.partition(":")
        if line and name in files:
            lines[name] = files[name].read_text().splitlines()[int(line) - 1]
    # zizmor reports the environment-file writes at the `run:` key of the install step.
    assert lines.pop("action.yml").strip() == "run: |"
    assert set(lines) == {"accuracy.yml", "heavy.yml", "rust-coverage.yml"}
    for name, text in lines.items():
        assert text.strip() == f"uses: ./{PINNED_DOCUTILS}", name
