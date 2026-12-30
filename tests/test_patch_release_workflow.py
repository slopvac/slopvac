from __future__ import annotations

import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any, cast

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "patch_release_workflow.py"
SPEC = importlib.util.spec_from_file_location("patch_release_workflow", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
patcher = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = patcher
SPEC.loader.exec_module(patcher)

WORKFLOW = ROOT / ".github" / "workflows" / "release.yml"


@pytest.fixture(scope="module")
def workflow() -> dict:
    # PyYAML reads the bare `on` key as boolean True.
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))


def _validation_regex() -> re.Pattern[str]:
    text = WORKFLOW.read_text(encoding="utf-8")
    match = re.search(r'\[\[ ! "\$REF_NAME" =~ (\S+) \]\]', text)
    assert match, "plan job has no tag validation"
    return re.compile(match.group(1))


@pytest.mark.parametrize(
    ("tag", "accepted"),
    [
        ("v3.0.0", True),
        ("v3.0.0-rc.1", False),
        ("v3.0.0$(id)", False),
        ("v3.0.0`id`", False),
        ("v3.0.0\nx", False),
        ("v3.0", False),
        ("v0.0.0", True),
        ("v03.0.0", False),
        ("v3.00.0", False),
        ("v3.0.00", False),
    ],
)
def test_the_plan_job_validates_the_tag(tag, accepted):
    assert bool(_validation_regex().fullmatch(tag)) is accepted


@pytest.mark.parametrize(
    "text",
    [
        "name: Release\n",
        'permissions:\n  "contents": "write"\non:\n  push:\n    tags:\n      - \'**[0-9]+.[0-9]+.[0-9]+*\'\n',
    ],
)
def test_a_changed_template_makes_the_patcher_fail(text):
    with pytest.raises(ValueError, match="expected exactly one"):
        patcher.harden(text)


def test_hardening_refuses_a_tag_expression_it_did_not_rewrite(raw):
    marker = "rm -f artifacts/*-dist-manifest.json"
    assert marker in raw
    injected = raw.replace(marker, "echo ${{ github.ref_name }}\n          " + marker)
    with pytest.raises(ValueError, match="tag interpolated"):
        patcher.harden(injected)


# --- hardening the raw cargo-dist output -------------------------------------

RAW = ROOT / "tests" / "fixtures" / "release.generated.yml"


@pytest.fixture(scope="module")
def raw() -> str:
    return RAW.read_text(encoding="utf-8")


@pytest.fixture(scope="module")
def hardened(raw) -> str:
    return patcher.harden(raw)


def test_hardening_the_pinned_dist_output_reproduces_the_committed_workflow(hardened):
    assert hardened == WORKFLOW.read_text(encoding="utf-8")


# Each string is a spot in dist's template that a rewrite depends on.
ANCHORS = [
    "      - '**[0-9]+.[0-9]+.[0-9]+*'\n",
    "on:\n  pull_request:\n  push:\n",
    "dist ${{ (!github.event.pull_request && format('host --steps=create --tag={0}', github.ref_name)) || 'plan' }} --output-format=json",
    '          gh release upload "${{ needs.plan.outputs.tag }}" artifacts/*\n',
    '          gh release edit "${{ needs.plan.outputs.tag }}" --target',
    '  plan:\n    runs-on: "ubuntu-22.04"\n',
    'permissions:\n  "contents": "write"\n',
    "  custom-release-provenance:\n    uses: $/.github/workflows/release-provenance.yml\n    secrets: inherit\n",
    "  host:\n    needs:\n      - plan\n",
    "      - name: Build artifacts\n        run: |\n",
    "steps.cargo-cyclonedx.output.paths",
    "      - id: host\n",
    "      - name: Install dist\n        run: ${{ matrix.install_dist.run }}\n",
    "      - name: Install cargo-auditable\n        run: ${{ matrix.install_cargo_auditable.run }}\n",
    "      - name: Install cargo-cyclonedx\n        # we specify bash to get pipefail; it guards against the `curl` command\n        # failing. otherwise `sh` won't catch that `curl` return non-0\n        run: \"curl --proto '=https' --tlsv1.2 -LsSf https://github.com/CycloneDX/cyclonedx-rust-cargo/releases/download/cargo-cyclonedx-0.5.5/cargo-cyclonedx-installer.sh | sh\"\n        shell: bash\n",
    "      - name: Install Rust non-interactively if not already installed\n        if: ${{ matrix.container }}\n        run: |\n          if ! command -v cargo > /dev/null 2>&1; then\n            curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y\n            echo \"$HOME/.cargo/bin\" >> $GITHUB_PATH\n          fi\n",
    "          rm -f artifacts/*-dist-manifest.json\n      - name: Create GitHub Release\n",
    "      publishing: ${{ !github.event.pull_request }}\n",
]


@pytest.mark.parametrize("anchor", ANCHORS)
def test_a_missing_anchor_fails_the_patch(raw, anchor):
    assert anchor in raw
    with pytest.raises(ValueError, match="expected"):
        patcher.harden(raw.replace(anchor, ""))


@pytest.mark.parametrize("anchor", ANCHORS)
def test_a_duplicated_anchor_fails_the_patch(raw, anchor):
    with pytest.raises(ValueError, match="expected"):
        patcher.harden(raw.replace(anchor, anchor + anchor))


def test_a_tag_flag_in_an_unexpected_command_shape_fails_the_patch(raw):
    old = "dist build ${{ needs.plan.outputs.tag-flag }}"
    assert old in raw
    with pytest.raises(ValueError, match="tag interpolated"):
        patcher.harden(
            raw.replace(old, "dist build --verbose ${{ needs.plan.outputs.tag-flag }}")
        )


def _run_scripts(text: str):
    for name, job in yaml.safe_load(text)["jobs"].items():
        for step in job.get("steps", []):
            if "run" in step:
                yield name, step["run"]


def test_no_run_script_of_the_hardened_output_interpolates_the_tag(hardened):
    scripts = list(_run_scripts(hardened))
    assert scripts
    for job, script in scripts:
        for expression in re.findall(r"\$\{\{.*?\}\}", script):
            assert "ref_name" not in expression, (job, expression)
            assert "outputs.tag" not in expression, (job, expression)


def test_the_raw_output_does_interpolate_the_tag(raw):
    # Guards the check above: it must be able to fail.
    assert any(
        "needs.plan.outputs.tag" in script or "github.ref_name" in script
        for _, script in _run_scripts(raw)
    )


def test_the_docs_address_step_fails_closed_without_a_binary_or_on_a_bad_one(workflow, tmp_path):
    steps = _steps(workflow, "build-local-artifacts")
    script = next(
        s for s in steps if s.get("name") == "Check the release binary links the published docs"
    )
    (tmp_path / "scripts" / "ci").mkdir(parents=True)
    checker = tmp_path / "scripts" / "ci" / "check_release_docs_base.py"

    def run(binaries: int, exit_code: int) -> subprocess.CompletedProcess[str]:
        checker.write_text(
            f'import sys\nopen("seen", "a").write(sys.argv[1] + "\\n")\nsys.exit({exit_code})\n'
        )
        shutil.rmtree(tmp_path / "target", ignore_errors=True)
        (tmp_path / "target").mkdir()
        for i in range(binaries):
            binary = tmp_path / "target" / f"t{i}" / "dist" / "slopvac"
            binary.parent.mkdir(parents=True)
            binary.write_text("")
        return subprocess.run(
            ["bash", "-e", "-c", script["run"]],
            cwd=tmp_path,
            capture_output=True,
            text=True,
            check=False,
        )

    assert run(0, 0).returncode != 0
    assert run(2, 1).returncode != 0
    (tmp_path / "seen").unlink()
    ok = run(2, 0)
    assert ok.returncode == 0, ok.stderr
    assert len((tmp_path / "seen").read_text().splitlines()) == 2


def _run_seam_step(
    workflow, tmp_path: Path, *, binaries: int, find_fails: bool = False, checker_exit: int = 0
) -> subprocess.CompletedProcess[str]:
    """Run the seam step's script in a scratch tree with a stub checker and, if asked, a
    `find` that lists one binary and then hits an I/O error."""
    steps = _steps(workflow, "build-local-artifacts")
    script = next(s for s in steps if s.get("name") == "Check the release binary for test seams")
    (tmp_path / "scripts" / "ci").mkdir(parents=True)
    (tmp_path / "scripts" / "ci" / "check_release_test_seams.py").write_text(
        f'import sys\nopen("seen", "a").write(sys.argv[1] + "\\n")\nsys.exit({checker_exit})\n'
    )
    (tmp_path / "target").mkdir()
    for i in range(binaries):
        binary = tmp_path / "target" / f"t{i}" / "dist" / "slopvac"
        binary.parent.mkdir(parents=True)
        binary.write_text("")
    env = {**os.environ}
    if find_fails:
        bin_dir = tmp_path / "bin"
        bin_dir.mkdir()
        fake = bin_dir / "find"
        fake.write_text("#!/usr/bin/env bash\nprintf 'target/t0/dist/slopvac\\0'\nexit 1\n")
        fake.chmod(0o755)
        env["PATH"] = f"{bin_dir}:{env['PATH']}"
    return subprocess.run(
        ["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", script["run"]],
        cwd=tmp_path,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


def test_the_seam_step_passes_when_every_binary_passes_the_checker(workflow, tmp_path):
    result = _run_seam_step(workflow, tmp_path, binaries=2)
    assert result.returncode == 0, result.stderr
    assert len((tmp_path / "seen").read_text().splitlines()) == 2


def test_the_seam_step_fails_when_no_binary_was_built(workflow, tmp_path):
    result = _run_seam_step(workflow, tmp_path, binaries=0)
    assert result.returncode != 0
    assert "built no slopvac binary" in result.stderr


def test_the_seam_step_fails_when_discovery_is_incomplete(workflow, tmp_path):
    result = _run_seam_step(workflow, tmp_path, binaries=1, find_fails=True)
    assert result.returncode != 0
    assert not (tmp_path / "seen").exists()  # nothing was checked on a partial list


def test_the_seam_step_fails_when_the_checker_fails(workflow, tmp_path):
    result = _run_seam_step(workflow, tmp_path, binaries=2, checker_exit=1)
    assert result.returncode != 0


@pytest.mark.parametrize(
    ("expression", "key_line_offset"),
    [
        ("matrix.packages_install", -1),  # the expression sits under `run: |`
    ],
)
def test_matrix_commands_keep_a_justified_zizmor_ignore_on_their_run_line(
    expression, key_line_offset
):
    lines = WORKFLOW.read_text(encoding="utf-8").splitlines()
    (at,) = [i for i, line in enumerate(lines) if "${{ " + expression + " }}" in line]
    key_line = lines[at + key_line_offset]
    assert key_line.strip().startswith("run:")
    assert "# zizmor: ignore[template-injection]" in key_line
    assert "dist-workspace.toml" in key_line


# --- minisign signing in a fresh job, verified before the draft is published ----


def _steps(workflow, job: str) -> list[dict]:
    return workflow["jobs"][job]["steps"]


def test_the_signing_secret_is_read_by_one_step_of_the_signing_job_only(workflow):
    text = WORKFLOW.read_text(encoding="utf-8")
    assert text.count("MINISIGN_SECRET_KEY") == 2  # the env name and its secret
    assert text.count("secrets.MINISIGN_SECRET_KEY") == 1
    holders = [
        (job, s["name"])
        for job, body in workflow["jobs"].items()
        for s in body.get("steps", [])
        if "MINISIGN_SECRET_KEY" in str(s)
    ]
    assert holders == [("sign", "Sign the release artifacts")]
    assert "MINISIGN_PASSWORD" not in text


# --- Homebrew tap token minted from the release App -----------------------------


PUBLISH_HOMEBREW = (
    "sjors-agentic/ci-workflows/actions/publish-homebrew@"
    "e88509901a94a20ed66b45d4e8c72f76304d3209"
)
def test_a_second_tap_token_in_the_template_fails_the_patch(raw):
    old = "          token: ${{ secrets.HOMEBREW_TAP_TOKEN }}\n"
    assert old in raw
    with pytest.raises(ValueError, match="expected exactly one Homebrew"):
        patcher.harden(raw.replace(old, old + old))
    with pytest.raises(ValueError, match="expected exactly one Homebrew"):
        patcher.harden(raw.replace(old, ""))


def test_a_tap_checkout_outside_the_homebrew_job_is_not_rewritten(raw):
    # Rename the job: the checkout then sits in no job the patcher recognises.
    renamed = raw.replace(patcher._TAP_JOB, "  publish-formula-elsewhere:\n")
    with pytest.raises(ValueError, match="expected exactly one Homebrew publish job"):
        patcher.harden(renamed)


def test_a_missing_dist_build_job_fails_the_toolchain_patch(raw):
    with pytest.raises(ValueError, match="expected"):
        patcher.harden(raw.replace("  build-global-artifacts:\n", "  other:\n"))


# --- no tool is installed from an unchecked download ---------------------------

# Written apart from the patcher's own pattern on purpose.
SHELL_PIPE = re.compile(
    r"(curl|wget|irm|iwr)\b[^\n]*\|\s*(sudo\s+)?(bash|zsh|sh)\b"
    r"|\|\s*iex\b"
    r"|sh\s+-c\s+[\"']?\$\((curl|wget)"
    r"|<\((curl|wget)",
    re.I,
)

DOWNLOAD_TO_SHELL = [
    "curl --proto '=https' -LsSf https://example.test/install.sh | sh",
    "curl -fsSL https://example.test/install.sh | bash -s -- -y",
    "wget -qO- https://example.test/install.sh | sh",
    "irm https://example.test/install.ps1 | iex",
    'sh -c "$(curl -fsSL https://example.test/install.sh)"',
    "bash <(curl -s https://example.test/install.sh)",
]


@pytest.mark.parametrize("command", DOWNLOAD_TO_SHELL)
def test_the_scan_recognises_each_download_to_shell_shape(command):
    assert SHELL_PIPE.search(command)


@pytest.mark.parametrize("command", DOWNLOAD_TO_SHELL)
def test_hardening_refuses_a_download_piped_into_a_shell(raw, command):
    marker = "rm -f artifacts/*-dist-manifest.json"
    injected = raw.replace(marker, command + "\n          " + marker)
    with pytest.raises(ValueError, match="piped into a shell"):
        patcher.harden(injected)


def test_hardening_refuses_a_matrix_install_command_it_did_not_replace(raw):
    marker = "rm -f artifacts/*-dist-manifest.json"
    injected = raw.replace(
        marker, "${{ matrix.install_other.run }}\n          " + marker
    )
    with pytest.raises(ValueError, match="piped into a shell"):
        patcher.harden(injected)


# --- the host condition must really gain the signing requirement ----------------


def test_a_host_condition_without_space_before_the_closing_braces_fails_the_patch(raw):
    pattern = re.compile(
        r"^(    if: \$\{\{ always\(\) && needs\.plan\.result .*?) \}\}$", re.M
    )
    assert pattern.search(raw)
    drifted = pattern.sub(r"\1}}", raw)
    with pytest.raises(ValueError, match="host condition"):
        patcher.harden(drifted)


# --- the Homebrew job holds the tap token and runs no fetched code -----------------


def _workflow(permissions: str, job_permissions: str, step: str) -> str:
    return (
        f"{permissions}jobs:\n  build:\n    runs-on: ubuntu-latest\n"
        f"{job_permissions}    steps:\n      - run: {step}\n"
    )


READ = 'permissions:\n  "contents": "read"\n\n'


@pytest.mark.parametrize(
    "job_permissions",
    [
        "    permissions: { contents: write }\n",
        "    permissions: ${{ fromJSON(needs.plan.outputs.perms) }}\n",
        "    permissions: &perms\n      contents: write\n",
        "    permissions:\n      contents: ${{ inputs.level }}\n",
        "    permissions:\n      contents: admin\n",
        "    permissions:\n      - contents\n",
    ],
)
def test_the_reader_fails_closed_on_permissions_syntax_it_does_not_understand(
    job_permissions,
):
    text = _workflow(READ, job_permissions, "echo hi")
    with pytest.raises(ValueError, match="unsupported permissions syntax"):
        patcher._assert_permissions_understood(text)


def test_the_reader_fails_closed_on_workflow_permissions_it_does_not_understand():
    text = _workflow("permissions: { contents: write }\n\n", "", "echo hi")
    with pytest.raises(ValueError, match="unsupported permissions syntax"):
        patcher._assert_permissions_understood(text)


# --- permissions forms that must not hide a write grant ---------------------------

_LOCAL_PERMISSIONS = (
    '    permissions:\n      "attestations": "write"\n      "contents": "read"\n'
    '      "id-token": "write"\n    steps:\n'
)
_LOCAL_INSTALL = (
    "      - name: Install cargo-auditable\n"
    "        run: ${{ matrix.install_cargo_auditable.run }}\n"
)
UNPINNED_STEP = "      - name: Injected\n        run: pip install requests\n"


def _local_job_with(raw: str, permissions: str) -> str:
    assert raw.count(_LOCAL_PERMISSIONS) == 1
    assert raw.count(_LOCAL_INSTALL) == 1
    return raw.replace(_LOCAL_PERMISSIONS, permissions).replace(
        _LOCAL_INSTALL, UNPINNED_STEP + _LOCAL_INSTALL
    )


@pytest.mark.parametrize("quote", ['"', "'"], ids=["double", "single"])
def test_hardening_refuses_a_quoted_job_permissions_key(raw, quote):
    quoted = _LOCAL_PERMISSIONS.replace(
        "    permissions:", f"    {quote}permissions{quote}:"
    )
    with pytest.raises(ValueError, match="unsupported permissions syntax"):
        patcher.harden(_local_job_with(raw, quoted))


@pytest.mark.parametrize(
    "separator", ["# a comment at column 0\n", "\n", "      # indented\n"]
)
def test_hardening_refuses_a_comment_or_blank_line_inside_the_permissions_block(
    raw, separator
):
    block = (
        '    permissions:\n      "contents": "read"\n'
        + separator
        + '      "id-token": "write"\n    steps:\n'
    )
    with pytest.raises(ValueError, match="unsupported permissions syntax"):
        patcher.harden(_local_job_with(raw, block))


@pytest.mark.parametrize("quote", ['"', "'"], ids=["double", "single"])
def test_hardening_refuses_a_quoted_workflow_level_permissions_key(raw, quote):
    assert raw.count("\njobs:\n") == 1
    stray = f"{quote}permissions{quote}:\n  contents: write\n\n"
    with pytest.raises(ValueError, match="unsupported permissions syntax"):
        patcher.harden(raw.replace("\njobs:\n", "\n" + stray + "jobs:\n"))


# --- the finished workflow is pinned, job by job ---------------------------------

PIN_FILE = ROOT / "scripts" / "release_workflow_pins.json"
HOST_ANCHOR = '      - name: "Download GitHub Artifacts"\n'
SECRET_ANCHOR = "      # So we have access to the formula\n"
# `announce` reads no secret and holds no write permission.
PLAIN_ANCHOR = "  announce:\n    needs:\n"


@pytest.fixture(scope="module")
def committed() -> str:
    return WORKFLOW.read_text(encoding="utf-8")


def _insert_step(text: str, anchor: str, step: str) -> str:
    assert text.count(anchor) == 1
    return text.replace(anchor, step + anchor)


def _run_step(command: str) -> str:
    body = command.replace("\n", "\n        ")
    return f"      - name: Injected\n        run: {body}\n"


# Every way found so far to run fetched code from a job; the pins catch each one.
INJECTED_STEPS = [
    pytest.param(_run_step("true && cargo install ripgrep"), id="and-chain"),
    pytest.param(_run_step("true; cargo install ripgrep"), id="semicolon-chain"),
    pytest.param(_run_step("true | cargo install ripgrep"), id="pipe-chain"),
    pytest.param(_run_step("echo $(cargo install ripgrep)"), id="substitution"),
    pytest.param(_run_step("echo `cargo install ripgrep`"), id="backticks"),
    pytest.param(_run_step("sh -c 'pip install foo'"), id="sh-c"),
    pytest.param(_run_step('bash -c "pip install foo"'), id="bash-c"),
    pytest.param(_run_step("eval pip install foo"), id="eval"),
    pytest.param(_run_step("cargo +stable install ripgrep"), id="toolchain-selector"),
    pytest.param(_run_step("car\\\ngo install ripgrep"), id="continuation-in-a-word"),
    pytest.param(
        _run_step("cargo install \\\n    ripgrep"), id="continuation-with-indented-arg"
    ),
    pytest.param(
        '      - name: Injected\n        "run": cargo install ripgrep\n',
        id="quoted-run-key",
    ),
    pytest.param(_run_step("cat install.sh |\n  sh"), id="multi-line-pipe-into-sh"),
    pytest.param(_run_step("cat install.sh | /bin/sh"), id="pipe-into-bin-sh"),
    pytest.param(_run_step("npx cowsay hi"), id="npx"),
    pytest.param(_run_step("pnpm dlx cowsay hi"), id="pnpm"),
    pytest.param(_run_step("uvx ruff check"), id="uvx"),
    pytest.param(_run_step("python -m pip install requests"), id="python-m-pip"),
]


def _assert_pins_hold(text):
    """Assert that ``text`` matches the committed pins, naming each drifted region."""
    try:
        patcher.check_pins(text, PIN_FILE)
    except ValueError as err:
        raise AssertionError(f"release.yml drifted from its pins: {err}") from None


def test_the_committed_workflow_passes_with_the_committed_pins(committed):
    _assert_pins_hold(committed)


def test_a_drifted_job_fails_the_pin_check_as_an_assertion_naming_the_job(committed):
    drifted = committed.replace("peer-workflow: publish-pypi.yml", "peer-workflow: x.yml", 1)
    assert drifted != committed
    with pytest.raises(AssertionError) as caught:
        _assert_pins_hold(drifted)
    message = str(caught.value)
    assert "job custom-release-provenance changed" in message
    assert "scripts/dist_generate.sh --update-pins" in message


def test_the_pin_table_is_sorted_and_stable(committed):
    text = PIN_FILE.read_text(encoding="utf-8")
    table = json.loads(text)
    assert text == json.dumps(table, indent=2, sort_keys=True) + "\n"
    assert table == patcher.pin_table(committed)
    assert "same review as a workflow change" in table["_comment"]


@pytest.fixture
def generate(tmp_path, monkeypatch, capsys):
    """Run the real entry point on a raw template; return (exit code, stderr)."""
    target = tmp_path / "release.yml"
    monkeypatch.setattr(patcher, "WORKFLOW", target)
    # The generator also audits the reusable workflows release.yml calls.
    for callee in WORKFLOW.parent.glob("*.yml"):
        if callee.name != "release.yml":
            shutil.copy(callee, tmp_path / callee.name)
    monkeypatch.delenv(patcher.UPDATE_PINS_ENV, raising=False)

    def run(raw_text: str) -> tuple[int, str]:
        target.write_text(raw_text, encoding="utf-8")
        code = patcher.main([])
        return code, capsys.readouterr().err

    cast(Any, run).target = target
    return run


def test_generating_the_pinned_raw_template_succeeds_and_writes_the_committed_file(
    raw, generate
):
    code, err = generate(raw)
    assert (code, err) == (0, "")
    assert generate.target.read_text(encoding="utf-8") == WORKFLOW.read_text(
        encoding="utf-8"
    )


@pytest.mark.parametrize(
    "anchor", [SECRET_ANCHOR, HOST_ANCHOR], ids=["secret-job", "host"]
)
@pytest.mark.parametrize("step", INJECTED_STEPS)
def test_a_step_injected_into_a_credentialed_job_fails_generation(
    raw, generate, anchor, step
):
    code, err = generate(_insert_step(raw, anchor, step))
    assert code == 1
    assert "changed" in err


def test_a_change_in_a_job_without_credentials_fails_the_pins(committed):
    changed = committed.replace(
        PLAIN_ANCHOR, PLAIN_ANCHOR.replace("needs:\n", "needs:\n      - plan\n", 1)
    )
    assert changed != committed
    with pytest.raises(ValueError, match="job announce changed"):
        patcher.check_pins(changed, PIN_FILE)


def test_a_single_added_byte_inside_a_job_fails_the_pins(committed):
    changed = committed.replace(
        'runs-on: "ubuntu-22.04"', 'runs-on: "ubuntu-22.04" ', 1
    )
    assert changed != committed
    with pytest.raises(ValueError, match="changed"):
        patcher.check_pins(changed, PIN_FILE)


@pytest.mark.parametrize("quote", ['"', "'"], ids=["double", "single"])
def test_a_quoted_permissions_key_in_a_job_fails_the_pins(committed, quote):
    local = '    permissions:\n      "attestations": "write"\n'
    assert committed.count(local) == 1
    changed = committed.replace(
        local, local.replace("    permissions:", f"    {quote}permissions{quote}:")
    )
    with pytest.raises(ValueError, match="job build-local-artifacts changed"):
        patcher.check_pins(changed, PIN_FILE)


def test_a_new_job_fails_the_pins(committed):
    changed = (
        committed
        + "\n  extra:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n"
    )
    with pytest.raises(ValueError, match="job extra is new"):
        patcher.check_pins(changed, PIN_FILE)


def test_a_removed_job_fails_the_pins(committed):
    chunks = patcher._split_jobs(committed)
    changed = "".join(c for c in chunks if not c.startswith("  announce:"))
    assert changed != committed
    with pytest.raises(ValueError, match="job announce was removed or renamed"):
        patcher.check_pins(changed, PIN_FILE)


def test_a_renamed_job_fails_the_pins(committed):
    changed = committed.replace("\n  announce:\n", "\n  announcement:\n", 1)
    assert changed != committed
    with pytest.raises(ValueError) as caught:
        patcher.check_pins(changed, PIN_FILE)
    assert "job announcement is new" in str(caught.value)
    assert "job announce was removed or renamed" in str(caught.value)


@pytest.mark.parametrize(
    ("old", "new", "block"),
    [
        ("\npermissions:\n", "\npermissions: # edited\n", "permissions"),
        ("\non:\n", "\non: # edited\n", "on"),
        ("\nname: Release\n", "\nname: Release2\n", "name"),
    ],
    ids=["permissions", "on", "name"],
)
def test_a_change_to_a_workflow_level_block_fails_the_pins(committed, old, new, block):
    assert committed.count(old) == 1
    with pytest.raises(ValueError, match=f"workflow block {block} changed"):
        patcher.check_pins(committed.replace(old, new), PIN_FILE)


def test_a_new_workflow_level_env_block_fails_the_pins(committed):
    changed = committed.replace("\njobs:\n", "\nenv:\n  A: b\n\njobs:\n", 1)
    with pytest.raises(ValueError, match="workflow block env is new"):
        patcher.check_pins(changed, PIN_FILE)


def test_the_error_names_the_job_the_workflow_file_and_the_pin_file(committed):
    changed = _insert_step(committed, HOST_ANCHOR, _run_step("npx cowsay hi"))
    with pytest.raises(ValueError) as caught:
        patcher.check_pins(changed, PIN_FILE)
    message = str(caught.value)
    assert "job host changed" in message
    assert ".github/workflows/release.yml" in message
    assert "scripts/release_workflow_pins.json" in message
    assert "--update-pins" in message


def test_writing_the_pins_makes_a_changed_workflow_pass(committed, tmp_path):
    changed = _insert_step(committed, HOST_ANCHOR, _run_step("echo reviewed"))
    pins = tmp_path / "pins.json"
    pins.write_text(PIN_FILE.read_text(encoding="utf-8"), encoding="utf-8")
    with pytest.raises(ValueError):
        patcher.check_pins(changed, pins)
    patcher.write_pins(changed, pins)
    patcher.check_pins(changed, pins)
    assert (
        json.loads(pins.read_text(encoding="utf-8"))["jobs"]["host"]
        != json.loads(PIN_FILE.read_text(encoding="utf-8"))["jobs"]["host"]
    )


def test_a_changed_header_comment_fails_the_pins(committed):
    first = committed.splitlines(keepends=True)[0]
    assert first.startswith("#")
    changed = committed.replace(first, first.rstrip("\n") + " edited\n", 1)
    with pytest.raises(ValueError, match="workflow block _preamble changed"):
        patcher.check_pins(changed, PIN_FILE)


def test_a_line_between_jobs_and_the_first_job_fails_the_pins(committed):
    changed = committed.replace("\njobs:\n", "\njobs:\n  # smuggled\n", 1)
    assert changed != committed
    with pytest.raises(ValueError, match="workflow block _jobs_header changed"):
        patcher.check_pins(changed, PIN_FILE)


def test_the_regions_add_up_to_every_byte_of_the_workflow(committed):
    assert "".join(text for _, _, text in patcher._regions(committed)) == committed


def test_generation_fails_when_the_regions_do_not_add_up(committed, monkeypatch):
    real = patcher._regions
    monkeypatch.setattr(patcher, "_regions", lambda text: real(text)[1:])
    with pytest.raises(ValueError, match="do not add up"):
        patcher.pin_table(committed)


@pytest.mark.parametrize(
    "earlier",
    ["jobs: {}\n", '"jobs": {}\n', "'jobs':\n"],
    ids=["inline", "quoted", "single-quoted"],
)
def test_a_second_jobs_declaration_fails_generation(raw, generate, earlier):
    assert raw.count("\njobs:\n") == 1
    code, err = generate(raw.replace("\njobs:\n", "\n" + earlier + "jobs:\n", 1))
    assert code == 1
    assert "repeats the region _jobs_header" in err


# --- one writer for the pin file -----------------------------------------------

WRAPPER = ROOT / "scripts" / "dist_generate.sh"


def _wrapper(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["bash", str(WRAPPER), *args],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )


def test_save_raw_refuses_the_pin_file_and_leaves_it_untouched():
    before = PIN_FILE.read_bytes()
    result = _wrapper("--save-raw", "scripts/release_workflow_pins.json")
    assert result.returncode != 0
    assert "must not point at scripts/release_workflow_pins.json" in result.stderr
    assert PIN_FILE.read_bytes() == before


def test_save_raw_refuses_the_workflow_file_and_leaves_it_untouched():
    before = WORKFLOW.read_bytes()
    result = _wrapper("--save-raw", "./.github/../.github/workflows/release.yml")
    assert result.returncode != 0
    assert "must not point at .github/workflows/release.yml" in result.stderr
    assert WORKFLOW.read_bytes() == before


def test_save_raw_refuses_a_symlink_to_the_pin_file(tmp_path):
    link = tmp_path / "raw.yml"
    link.symlink_to(PIN_FILE)
    before = PIN_FILE.read_bytes()
    result = _wrapper("--save-raw", str(link))
    assert result.returncode != 0
    assert PIN_FILE.read_bytes() == before


@pytest.mark.parametrize(
    ("args", "ambient", "seen"),
    [
        ((), "1", "unset"),
        ((), None, "unset"),
        (("--update-pins",), None, "1"),
        (("--update-pins",), "1", "1"),
    ],
    ids=["ambient-ignored", "plain", "update", "update-with-ambient"],
)
def test_the_wrapper_sets_the_update_variable_only_for_update_pins(
    tmp_path, args, ambient, seen
):
    """Run the wrapper in a scratch repo, with `dist` and `uv` replaced by shims."""
    repo = tmp_path / "repo"
    (repo / "scripts").mkdir(parents=True)
    (repo / ".github" / "workflows").mkdir(parents=True)
    shutil.copy(WRAPPER, repo / "scripts" / "dist_generate.sh")
    (repo / "dist-workspace.toml").write_text("allow-dirty = []\n")
    (repo / ".github" / "workflows" / "release.yml").write_text("x\n")
    subprocess.run(["git", "-C", str(repo), "init", "-q"], check=True)
    shims = tmp_path / "shims"
    shims.mkdir()
    record = tmp_path / "seen"
    (shims / "dist").write_text(
        "#!/usr/bin/env bash\ntouch .github/workflows/release.yml\n"
    )
    # The patcher runs through `uv run`, so the shim records the update variable and the
    # command line that uv receives.
    (shims / "uv").write_text(
        "#!/usr/bin/env bash\n"
        'printf %s "${SLOPVAC_UPDATE_PINS-unset}" > "$RECORD"\n'
        'printf %s "$*" > "$RECORD.argv"\n'
    )
    for shim in shims.iterdir():
        shim.chmod(0o755)
    env = {
        **os.environ,
        "PATH": f"{shims}{os.pathsep}{os.environ['PATH']}",
        "RECORD": str(record),
    }
    env.pop("SLOPVAC_UPDATE_PINS", None)
    if ambient:
        env["SLOPVAC_UPDATE_PINS"] = ambient
    result = subprocess.run(
        ["bash", str(repo / "scripts" / "dist_generate.sh"), *args],
        cwd=repo,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    assert record.read_text() == seen
    assert Path(f"{record}.argv").read_text() == (
        "run --locked --extra dev python scripts/patch_release_workflow.py"
    )


def test_the_patcher_script_takes_no_arguments_and_has_no_pin_writing_flag():
    result = subprocess.run(
        [sys.executable, str(SCRIPT), "--write-pins"],
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 2
    assert "takes no arguments" in result.stderr


@pytest.mark.parametrize(
    ("env", "wrote", "checked"),
    [("1", True, False), (None, False, True)],
    ids=["update", "check"],
)
def test_only_the_update_environment_makes_generation_write_the_pins(
    raw, generate, monkeypatch, env, wrote, checked
):
    calls = []
    monkeypatch.setattr(patcher, "write_pins", lambda text: calls.append("write"))
    monkeypatch.setattr(patcher, "check_pins", lambda text: calls.append("check"))
    if env:
        monkeypatch.setenv(patcher.UPDATE_PINS_ENV, env)
    code, _ = generate(raw)
    assert code == 0
    assert calls == [("write" if wrote else "check")]
    assert (("write" in calls) is wrote) and (("check" in calls) is checked)


# --- the pin table is validated on load --------------------------------------------

GOOD = "a" * 64


@pytest.mark.parametrize(
    "text",
    [
        "[]",
        "not json",
        '{"jobs": {}, "workflow": {}, "extra": 1}',
        f'{{"jobs": {{"a": "{GOOD}", "a": "{GOOD}"}}, "workflow": {{}}}}',
        '{"jobs": {"a": "short"}, "workflow": {}}',
        f'{{"jobs": {{"a": "{GOOD}"}}, "workflow": {{"b": 1}}}}',
        f'{{"jobs": {{"a": "{GOOD}"}}}}',
        '{"_comment": 1, "jobs": {}, "workflow": {}}',
        f'{{"jobs": {{"a": "{GOOD}"}}, "workflow": {{}}, "jobs": {{}}}}',
    ],
    ids=[
        "not-an-object",
        "not-json",
        "unknown-field",
        "duplicate-job",
        "short-hash",
        "non-string-hash",
        "missing-section",
        "comment-not-text",
        "duplicate-section",
    ],
)
def test_an_invalid_pin_table_is_refused(tmp_path, text):
    pins = tmp_path / "pins.json"
    pins.write_text(text, encoding="utf-8")
    with pytest.raises(ValueError, match="invalid pin table"):
        patcher.load_pins(pins)


def test_the_committed_workflow_is_the_regenerated_one(raw):
    assert patcher.harden(raw) == WORKFLOW.read_text(encoding="utf-8")


# --- the signing key is read only in the protected `release` environment -----------


def test_only_the_signing_job_references_the_signing_key_and_it_uses_the_release_environment(
    workflow,
):
    text = WORKFLOW.read_text(encoding="utf-8")
    holders = [
        name
        for name, body in workflow["jobs"].items()
        if "MINISIGN_SECRET_KEY" in str(body)
    ]
    assert holders == ["sign"]
    assert workflow["jobs"]["sign"]["environment"] == "release"
    assert text.count("secrets.MINISIGN_SECRET_KEY") == 1


# --- no job that can publish runs build output ------------------------------------

_TOKEN_MINT = "actions/create-github-app-token"


def _holds_publishing_power(job: dict) -> bool:
    """A job with a publishing credential: `contents: write`, a release App token mint, or
    publish-homebrew, which mints the tap token itself.

    This leaves out `id-token: write` and `packages: write`. The attestation and GHCR
    jobs hold those by approved departure (docs/engineering.md).
    """
    if (job.get("permissions") or {}).get("contents") == "write":
        return True
    return any(
        str(step.get("uses", "")).startswith((_TOKEN_MINT, PUBLISH_HOMEBREW))
        for step in job.get("steps", [])
    )


def _publishing_jobs(workflow) -> dict[str, dict]:
    return {
        name: job
        for name, job in workflow["jobs"].items()
        if _holds_publishing_power(job)
    }


def test_the_workflow_has_jobs_that_publish(workflow):
    assert {"host", "publish-homebrew-formula", "publish-legacy-release"} <= set(
        _publishing_jobs(workflow)
    )


# --- the reusable workflows release.yml calls ------------------------------------------


@pytest.fixture
def tree(raw, generate):
    """Generate from the raw template beside a copy of the committed callees."""
    directory = generate.target.parent

    def run(raw_text: str = raw) -> tuple[int, str]:
        return generate(raw_text)

    cast(Any, run).directory = directory
    return run


def _edit(path: Path, old: str, new: str) -> None:
    text = path.read_text(encoding="utf-8")
    assert old in text
    path.write_text(text.replace(old, new, 1), encoding="utf-8")


def test_the_generator_accepts_the_committed_callee_workflows(tree):
    assert tree() == (0, "")


@pytest.mark.parametrize(
    ("callee", "old", "new", "message"),
    [
        pytest.param(
            "release-provenance.yml",
            "permissions:\n  contents: read\n  actions: read\n",
            "",
            "release-provenance.yml has no workflow-level permissions block",
            id="no-permissions",
        ),
        pytest.param(
            "release-gate.yml",
            "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1",
            "actions/checkout@v7",
            "release-gate.yml uses actions/checkout@v7, which is not pinned",
            id="tag-instead-of-sha",
        ),
        pytest.param(
            "a11y.yml",
            "permissions:",
            "x-permissions:",
            "a11y.yml has no workflow-level permissions block",
            id="nested-callee-is-reached",
        ),
    ],
)
def test_the_generator_fails_on_a_callee_that_loses_its_floor(
    tree, callee, old, new, message
):
    _edit(tree.directory / callee, old, new)
    code, err = tree()
    assert code == 1
    assert message in err


def test_the_generator_fails_on_a_callee_that_is_missing(tree):
    (tree.directory / "release-provenance.yml").unlink()
    code, err = tree()
    assert code == 1
    assert "release-provenance.yml is called but cannot be read" in err


def _append_job(path: Path, job: str) -> None:
    """Add a job to a callee; `jobs:` is the last key of release-provenance.yml."""
    path.write_text(
        path.read_text(encoding="utf-8").rstrip("\n") + "\n" + job, encoding="utf-8"
    )


def _drop_release_gate_a11y_call(directory: Path) -> None:
    """Remove release-gate.yml's own call of a11y.yml, its only route to that callee."""
    path = directory / "release-gate.yml"
    text = path.read_text(encoding="utf-8")
    start = text.index("  a11y:\n    name: HTML report accessibility")
    call = "    uses: ./.github/workflows/a11y.yml\n"
    end = text.index(call, start) + len(call)
    path.write_text(text[:start].rstrip("\n") + "\n" + text[end:], encoding="utf-8")
    assert "a11y.yml" not in path.read_text(encoding="utf-8").split("jobs:")[1]


# A reusable-workflow call, as GitHub Actions allows it: `uses` and `with`/`secrets`,
# no runner. Each spelling is the same YAML.
_CALL = "  extra:\n    uses: {path}\n{secrets}"


def test_a_valid_reusable_call_in_a_callee_passes(tree):
    _append_job(
        tree.directory / "release-provenance.yml",
        _CALL.format(
            path="./.github/workflows/a11y.yml",
            secrets="    secrets:\n      TOKEN: ${{ secrets.TOKEN }}\n",
        ),
    )
    assert tree() == (0, "")


@pytest.mark.parametrize(
    "path",
    [
        "./.github/workflows/a11y.yml",
        '"./.github/workflows/a11y.yml"',
        "'./.github/workflows/a11y.yml'",
        "./.github/workflows/a11y.yml # the nested callee",
    ],
    ids=["plain", "double-quoted", "single-quoted", "comment"],
)
def test_every_spelling_of_a_local_call_reaches_the_nested_callee(tree, path):
    _drop_release_gate_a11y_call(tree.directory)
    _append_job(
        tree.directory / "release-provenance.yml", _CALL.format(path=path, secrets="")
    )
    assert tree() == (0, "")  # the callee is sound: the call is accepted
    _edit(tree.directory / "a11y.yml", "permissions:", "x-permissions:")
    code, err = tree()
    assert code == 1
    assert "a11y.yml has no workflow-level permissions block" in err


def test_without_the_extra_call_the_dropped_a11y_callee_is_never_audited(tree):
    """Control: with release-gate.yml's call gone, only `extra` can reach a11y.yml."""
    _drop_release_gate_a11y_call(tree.directory)
    _edit(tree.directory / "a11y.yml", "permissions:", "x-permissions:")
    assert tree() == (0, "")


@pytest.mark.parametrize(
    "inherit", ["inherit", '"inherit"', "'inherit'", "inherit # all of them"]
)
def test_every_spelling_of_secrets_inherit_on_a_called_job_fails(tree, inherit):
    _append_job(
        tree.directory / "release-provenance.yml",
        _CALL.format(
            path='"./.github/workflows/a11y.yml"', secrets=f"    secrets: {inherit}\n"
        ),
    )
    code, err = tree()
    assert code == 1
    assert "release-provenance.yml passes secrets: inherit" in err


@pytest.mark.parametrize("uses", ["actions/checkout@v7", '"actions/checkout@v7"'])
def test_a_quoted_unpinned_step_action_in_a_callee_fails(tree, uses):
    _edit(
        tree.directory / "release-gate.yml",
        "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1",
        uses,
    )
    code, err = tree()
    assert code == 1
    assert "release-gate.yml uses actions/checkout@v7, which is not pinned" in err


def test_a_rejected_audit_writes_no_pins(raw, generate, monkeypatch):
    pins_before = patcher.PINS.read_bytes()
    writes = []
    monkeypatch.setattr(patcher, "write_pins", lambda text: writes.append(text))
    monkeypatch.setenv(patcher.UPDATE_PINS_ENV, "1")
    (generate.target.parent / "release-provenance.yml").unlink()
    code, err = generate(raw)
    assert code == 1
    assert "release-provenance.yml is called but cannot be read" in err
    assert writes == []
    assert patcher.PINS.read_bytes() == pins_before


# --- the stable wheel signatures must land before the release is published -------------


def test_the_zizmor_unpinned_images_waiver_names_the_generated_container_line():
    """zizmor waives `unpinned-images` by line; a regenerated release.yml must keep that line."""
    root = Path(__file__).resolve().parents[1]
    config = yaml.safe_load((root / ".github/zizmor.yml").read_text(encoding="utf-8"))
    waived = config["rules"]["unpinned-images"]["ignore"]
    lines = (root / ".github/workflows/release.yml").read_text(encoding="utf-8").splitlines()
    containers = [
        f"release.yml:{n}" for n, line in enumerate(lines, 1) if line.lstrip().startswith("container:")
    ]
    assert containers == waived
