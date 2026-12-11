"""CI tool downloads are pinned and retried.

setup-uv installs "latest" unless `version` is set, the cargo-binstall action downloads
without a digest, and plain `curl --retry` skips errors such as HTTP 618 and curl 22, so
every download needs `--retry-all-errors`.
"""

from __future__ import annotations

import re
import tomllib

import pytest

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
    assert sum(1 for _ in steps_using("astral-sh/setup-uv")) >= 17
    assert sum(1 for _ in steps_using("cargo-bins/cargo-binstall")) == 0


@pytest.mark.parametrize(("where", "step"), list(steps_using("astral-sh/setup-uv")))
def test_setup_uv_installs_the_mise_pinned_uv(where, step):
    assert step.get("with", {}).get("version") == UV_PIN, where


def test_cargo_binstall_comes_from_the_digest_checked_script():
    # The action downloads with plain `curl --retry 10 -f` and no digest.
    assert (ROOT / "scripts" / "install_cargo_binstall.sh").is_file()


def curl_commands(text: str) -> list[str]:
    """Every `curl ...` command in `text`, from the word to the end of its logical line.

    Backslash continuations are joined and comments dropped, so a flag that only a
    comment mentions does not count. `- run: curl`, `$(curl ...)` and `| curl` all match.
    """
    commands = []
    for line in re.sub(r"\\\n\s*", " ", text).splitlines():
        code = re.sub(r"(^|\s)#.*$", "", line)
        commands += [m.group(0) for m in re.finditer(r"(?<![\w./-])curl\s.*", code)]
    return commands


def curl_downloads():
    files = [*WORKFLOW_FILES, *sorted((ROOT / "scripts").glob("*.sh"))]
    for path in files:
        for command in curl_commands(path.read_text()):
            yield path.relative_to(ROOT).as_posix(), command.strip()


def test_the_curl_scan_finds_downloads():
    assert sum(1 for _ in curl_downloads()) >= 9


@pytest.mark.parametrize(("path", "command"), list(curl_downloads()))
def test_curl_downloads_retry_every_error(path, command):
    assert "--retry-all-errors" in command, f"{path}: {command}"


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
