"""CI tool downloads are pinned and retried.

setup-uv installs "latest" unless `version` is set, the cargo-binstall action downloads
without a digest, and plain `curl --retry` skips errors such as HTTP 618 and curl 22, so
every download needs `--retry-all-errors`.
"""

from __future__ import annotations

import re
import shlex
import tomllib

import pytest
import yaml

from tests.test_ci_routing import ROOT, WORKFLOWS, load

UV_PIN = tomllib.loads((ROOT / "mise.toml").read_text())["tools"]["uv"]
WORKFLOW_FILES = sorted([*WORKFLOWS.glob("*.yml"), *WORKFLOWS.glob("*.yaml")])


def steps_using(action: str):
    for path in WORKFLOW_FILES:
        for job_id, job in (load(path.name).get("jobs") or {}).items():
            for step in job.get("steps") or []:
                if str(step.get("uses", "")).startswith(action + "@"):
                    yield f"{path.name}:{job_id}:{step.get('name', action)}", step


def test_the_scan_finds_the_steps_it_guards():
    assert sum(1 for _ in steps_using("astral-sh/setup-uv")) >= 15
    assert sum(1 for _ in steps_using("cargo-bins/cargo-binstall")) == 0


@pytest.mark.parametrize(("where", "step"), list(steps_using("astral-sh/setup-uv")))
def test_setup_uv_installs_the_mise_pinned_uv(where, step):
    assert step.get("with", {}).get("version") == UV_PIN, where


def test_the_shipped_action_pins_uv_too():
    action = yaml.safe_load((ROOT / "action.yml").read_text())
    steps = [
        s for s in action["runs"]["steps"] if "astral-sh/setup-uv@" in s.get("uses", "")
    ]
    assert steps
    assert all(s.get("with", {}).get("version") == UV_PIN for s in steps)


def test_cargo_binstall_comes_from_the_digest_checked_script():
    # The action downloads with plain `curl --retry 10 -f` and no digest.
    assert (ROOT / "scripts" / "install_cargo_binstall.sh").is_file()


# Cache off whenever wheels.yml is called with a version, which is the candidate publishing path.
UNCACHED_WHEN_VERSIONED = {False, "false", "${{ inputs.version == '' }}"}


@pytest.mark.parametrize(
    ("where", "step"),
    [
        (where, step)
        for where, step in steps_using("astral-sh/setup-uv")
        if where.startswith(("wheels.yml:", "publish-pypi.yml:"))
    ],
)
def test_setup_uv_cache_is_off_on_the_candidate_publishing_path(where, step):
    assert step["with"].get("enable-cache") in UNCACHED_WHEN_VERSIONED, where


def test_the_publishing_workflows_scan_finds_the_wheel_build():
    names = [w for w, _ in steps_using("astral-sh/setup-uv") if w.startswith("wheels.yml:build:")]
    assert names


def _run_steps():
    for path in WORKFLOW_FILES:
        for job_id, job in (load(path.name).get("jobs") or {}).items():
            for step in job.get("steps") or []:
                if "run" in step:
                    yield f"{path.name}:{job_id}:{step.get('name', '')}", step["run"]


@pytest.mark.parametrize("tool", ["cargo-dist", "cargo-auditable"])
def test_no_workflow_installs_a_release_build_tool_without_a_digest(tool):
    # `cargo binstall` fetches an unpinned or version-only build with no sha256 check.
    bad = [
        where
        for where, run in _run_steps()
        if re.search(rf"cargo\s+binstall\b[^\n]*\b{tool}\b", run)
    ]
    assert bad == []


def test_the_candidate_job_installs_both_tools_from_the_digest_checked_scripts():
    runs = [run for where, run in _run_steps() if where.startswith("publish-pypi.yml:")]
    for script in ("install_cargo_dist.sh", "install_cargo_auditable.sh"):
        assert any(f"scripts/{script}" in run for run in runs), script


def curl_commands(text: str) -> list[list[str]]:
    """The argument tokens of every `curl` invocation in `text`.

    Backslash continuations are joined and comments dropped, so a flag that only a comment
    mentions does not count. Each line is split on `&&`, `||`, `;`, `|`, `$(` and
    backticks, so `curl A && curl B` is two invocations. This is not a shell parser.
    """
    commands = []
    for line in re.sub(r"\\\n\s*", " ", text).splitlines():
        code = re.sub(r"(^|\s)#.*$", "", line)
        for part in re.split(r"&&|\|\||[;|`)]|\$\(", code):
            try:
                tokens = shlex.split(part)
            except ValueError:  # an unbalanced quote left by the split
                tokens = part.split()
            if "curl" in tokens:
                commands.append(tokens[tokens.index("curl") + 1 :])
    return commands


def retries_every_error(args: list[str]) -> bool:
    """True when one curl invocation retries (`--retry N`, N > 0) on every error."""
    count = args[args.index("--retry") + 1] if "--retry" in args[:-1] else ""
    delay = (
        args[args.index("--retry-delay") + 1] if "--retry-delay" in args[:-1] else "0"
    )
    return (
        count.isdigit()
        and int(count) > 0
        and "--retry-all-errors" in args
        and delay == "0"
    )


def curl_downloads():
    files = [*WORKFLOW_FILES, *sorted((ROOT / "scripts").glob("*.sh"))]
    for path in files:
        for args in curl_commands(path.read_text()):
            yield path.relative_to(ROOT).as_posix(), args


def test_the_curl_scan_finds_downloads():
    # A floor that shows the scan sees the downloads at all. #1541 removed the two downloads
    # in reviewdog.yml, which leaves 7 in this repository.
    assert sum(1 for _ in curl_downloads()) >= 7


@pytest.mark.parametrize(("path", "command"), list(curl_downloads()))
def test_curl_downloads_retry_every_error(path, command):
    assert retries_every_error(command), f"{path}: curl {' '.join(command)}"


@pytest.mark.parametrize(
    ("text", "expected"),
    [
        pytest.param("- run: curl -fsSL --retry 3 URL\n", 1, id="list-item-run"),
        pytest.param('x="$(curl -fsSL URL)"\n', 1, id="command-substitution"),
        pytest.param("a | curl -fsSL URL\n", 1, id="pipe"),
        pytest.param("curl -fsSL \\\n  --retry 3 URL\n", 1, id="continuation"),
        pytest.param("# curl -fsSL URL\n", 0, id="comment-line"),
        pytest.param("run: echo hi # curl -fsSL URL\n", 0, id="trailing-comment"),
        pytest.param("run: cargo-dist-installer-curl.sh\n", 0, id="word-part"),
    ],
)
def test_curl_scanner_finds_commands_in_every_form(text, expected):
    assert len(curl_commands(text)) == expected


def test_a_flag_in_a_comment_does_not_count():
    text = "curl -fsSL URL # --retry-all-errors\n"
    assert "--retry-all-errors" not in curl_commands(text)[0]


def test_workflow_scan_covers_both_extensions_and_release_yml():
    assert (WORKFLOWS / "release.yml") in WORKFLOW_FILES
    assert all(p.suffix in {".yml", ".yaml"} for p in WORKFLOW_FILES)


@pytest.mark.parametrize(
    ("text", "ok"),
    [
        pytest.param("curl -fsSL --retry 3 --retry-all-errors U\n", True, id="good"),
        pytest.param(
            "curl --retry 3 --retry-all-errors --retry-delay 0 U\n",
            True,
            id="zero-delay",
        ),
        pytest.param("curl -fsSL --retry-all-errors U\n", False, id="no-retry-count"),
        pytest.param(
            "curl -fsSL --retry 0 --retry-all-errors U\n", False, id="zero-retry"
        ),
        pytest.param("curl -fsSL --retry 3 U\n", False, id="no-all-errors"),
        pytest.param(
            "curl --retry 3 --retry-all-errors --retry-delay 2 U\n", False, id="delay"
        ),
        pytest.param(
            "curl A && curl --retry 3 --retry-all-errors B\n",
            False,
            id="and-first-bare",
        ),
        pytest.param(
            "curl --retry 3 --retry-all-errors A; curl B\n",
            False,
            id="semicolon-second-bare",
        ),
        pytest.param(
            "x=$(curl A) || curl --retry 3 --retry-all-errors B\n",
            False,
            id="subst-then-good",
        ),
    ],
)
def test_every_invocation_must_retry_on_its_own(text, ok):
    assert all(retries_every_error(c) for c in curl_commands(text)) is ok
