"""Check the MegaLinter and Trunk descriptors under integrations/.

MegaLinter publishes a JSON schema for descriptors, but it is AGPL-3.0 and cannot ship
here. Required checks therefore assert the descriptor's own keys and the types of the
fields MegaLinter reads: the top-level fields, and the per-linter fields that name the
command, its config and its install step. The nightly workflow runs the `live_upstream`
test, which validates the descriptor against the schema on the upstream default branch, so
a schema change is caught there. Trunk publishes no schema for plugin.yaml, so the Trunk
checks are structural too: they assert the fields that carry the exit code and output
contract. Both descriptors' commands also run against the real CLI. Neither descriptor can
install slopvac until a 3.0 release is on PyPI.
"""

from __future__ import annotations

import json
import re
import shlex
import shutil
import subprocess
import urllib.request
from pathlib import Path
from typing import Any

import pytest
import yaml
from jsonschema import Draft7Validator

ROOT = Path(__file__).resolve().parents[1]
MEGALINTER = (
    ROOT
    / "integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml"
)
LIVE_SCHEMA_URL = (
    "https://raw.githubusercontent.com/oxsecurity/megalinter/main/"
    "megalinter/descriptors/schemas/megalinter-descriptor.jsonschema.json"
)
TRUNK = ROOT / "integrations/trunk/linters/slopvac/plugin.yaml"
# A release pin, or the candidate release-please writes: 3.0.0 or 3.0.0-rc.15.
PIN = r"\d+\.\d+\.\d+(?:-rc\.\d+)?"
SEMVER_PIN = re.compile(rf"slopvac==({PIN})(?![\w.])")


def _load(path: Path) -> dict[str, Any]:
    return yaml.safe_load(path.read_text(encoding="utf-8"))


def _megalinter_linter() -> dict[str, Any]:
    (linter,) = _load(MEGALINTER)["linters"]
    return linter


def _trunk_linter() -> dict[str, Any]:
    (linter,) = _load(TRUNK)["lint"]["definitions"]
    return linter


def _megalinter_pin() -> str:
    (instruction,) = _megalinter_linter()["install"]["dockerfile"]
    match = SEMVER_PIN.search(instruction)
    assert match, instruction
    return match.group(1)


def _schema_errors(schema: dict[str, Any]) -> list[str]:
    errors = sorted(
        Draft7Validator(schema).iter_errors(_load(MEGALINTER)),
        key=lambda e: list(e.path),
    )
    return [e.message for e in errors]


def test_megalinter_descriptor_has_the_keys_and_field_types_megalinter_reads():
    assert _megalinter_contract_errors(_load(MEGALINTER)) == []


def _megalinter_contract_errors(descriptor: dict[str, Any]) -> list[str]:
    errors = []
    top = {"descriptor_id", "descriptor_type", "descriptor_label", "linters"}
    errors += [f"{key}: missing" for key in sorted(top - set(descriptor))]
    errors += _type_errors("", descriptor, MEGALINTER_DESCRIPTOR_TYPES)
    (linter,) = descriptor["linters"]
    required = {
        "linter_name", "name", "linter_url", "cli_lint_mode", "cli_lint_extra_args",
        "cli_version_arg_name", "install",
    }
    errors += [f"linters[0].{key}: missing" for key in sorted(required - set(linter))]
    errors += _type_errors("linters[0].", linter, MEGALINTER_LINTER_TYPES)
    install = linter.get("install")
    if not isinstance(install, dict) or not _has_type(install.get("dockerfile"), STRINGS):
        errors.append(f"linters[0].install.dockerfile: not {STRINGS}")
    if linter.get("cli_lint_mode") not in linter.get("supported_cli_lint_modes", []):
        errors.append("linters[0].cli_lint_mode: not in supported_cli_lint_modes")
    return errors


# The type of each field that MegaLinter reads to select files and build the command, and that
# the CLI smoke test below reads. The live upstream schema checks every field nightly; this
# offline subset catches a malformed local edit first. MegaLinter passes a string field as one
# argv element and spreads a list field, so a list where a string belongs still loads but runs
# the wrong command.
STRING, STRINGS, BOOLEAN = "a string", "a list of strings", "a boolean"
MEGALINTER_DESCRIPTOR_TYPES = {
    "descriptor_id": STRING,
    "descriptor_type": STRING,
    "descriptor_label": STRING,
    "descriptor_flavors": STRINGS,
    "file_extensions": STRINGS,
}
MEGALINTER_LINTER_TYPES = {
    "linter_name": STRING,
    "name": STRING,
    "linter_url": STRING,
    "config_file_name": STRING,
    "cli_config_arg_name": STRING,
    "cli_lint_mode": STRING,
    "supported_cli_lint_modes": STRINGS,
    "cli_lint_extra_args": STRINGS,
    "cli_version_arg_name": STRING,
    "cli_help_arg_name": STRING,
    "can_output_sarif": BOOLEAN,
    "cli_sarif_args": STRINGS,
}


def _has_type(value: object, kind: str) -> bool:
    if kind == STRING:
        return isinstance(value, str)
    if kind == BOOLEAN:
        return isinstance(value, bool)
    return isinstance(value, list) and all(isinstance(item, str) for item in value)


def _type_errors(where: str, fields: dict[str, Any], types: dict[str, str]) -> list[str]:
    return [
        f"{where}{key}: not {kind}"
        for key, kind in types.items()
        if key in fields and not _has_type(fields[key], kind)
    ]


@pytest.mark.parametrize(
    ("version_arg", "errors"),
    [
        ("--version", []),
        # MegaLinter passes the field as one argv element, so a list runs the wrong command.
        (["--version"], ["linters[0].cli_version_arg_name: not a string"]),
    ],
    ids=["scalar", "list"],
)
def test_the_offline_megalinter_check_rejects_a_list_where_a_string_belongs(version_arg, errors):
    descriptor = _load(MEGALINTER)
    descriptor["linters"][0]["cli_version_arg_name"] = version_arg
    assert _megalinter_contract_errors(descriptor) == errors


@pytest.mark.live_upstream
def test_megalinter_descriptor_matches_the_live_upstream_schema():
    with urllib.request.urlopen(LIVE_SCHEMA_URL, timeout=30) as response:
        schema = json.loads(response.read())
    assert _schema_errors(schema) == []


def test_megalinter_plugin_location_follows_loader_rules():
    # https://megalinter.io/latest/plugins/: URLs must contain /mega-linter-plugin-
    # and the file must be named *.megalinter-descriptor.yml.
    assert "/mega-linter-plugin-" in MEGALINTER.as_posix()
    assert MEGALINTER.name.endswith(".megalinter-descriptor.yml")


def test_megalinter_linter_name_uses_descriptor_prefix():
    descriptor = _load(MEGALINTER)
    assert _megalinter_linter()["name"] == f"{descriptor['descriptor_id']}_SLOPVAC"


def test_megalinter_install_is_a_single_run_instruction():
    # Plugins may install only through `dockerfile` entries that start with RUN.
    install = _megalinter_linter()["install"]
    assert list(install) == ["dockerfile"]
    assert all(line.startswith("RUN ") for line in install["dockerfile"])


def test_megalinter_install_pins_an_exact_wheel_version():
    (instruction,) = _megalinter_linter()["install"]["dockerfile"]
    assert "latest" not in instruction
    assert "--only-binary=:all:" in instruction
    assert _megalinter_pin()


def test_megalinter_does_not_mask_the_exit_code():
    # MegaLinter fails a file on any nonzero exit, so exit 2 fails with exit 1. Setting
    # these keys could turn a failure into a pass.
    linter = _megalinter_linter()
    assert linter["cli_lint_extra_args"] == ["lint"]
    assert not {"help_command_return_code", "version_command_return_code"} & set(linter)
    assert "cli_lint_fix_arg_name" not in linter


def test_megalinter_sarif_args_write_to_the_report_file():
    linter = _megalinter_linter()
    assert linter["can_output_sarif"] is True
    assert linter["cli_sarif_args"] == [
        "--format",
        "sarif",
        "--out",
        "{{SARIF_OUTPUT_FILE}}",
    ]


def test_trunk_parses_sarif_from_the_output_file():
    command = _trunk_linter()["commands"][0]
    assert command["output"] == "sarif"
    assert command["read_output_from"] == "tmp_file"
    assert command["run"] == "slopvac lint --format sarif --out ${tmpfile} ${target}"


def test_trunk_fails_the_tool_on_an_incomplete_check():
    # Exit 1 means findings. Exit 2 is absent from success_codes, so Trunk reports a failure.
    assert _trunk_linter()["commands"][0]["success_codes"] == [0, 1]


def test_trunk_linter_runs_on_a_file_type_it_defines():
    definition = _load(TRUNK)
    (file_type,) = definition["lint"]["files"]
    assert _trunk_linter()["files"] == [file_type["name"]]


def test_trunk_tool_and_linter_share_one_version():
    definition = _load(TRUNK)
    (tool,) = definition["tools"]["definitions"]
    assert tool["package"] == "slopvac"
    assert _trunk_linter()["tools"] == [tool["name"]]
    assert re.fullmatch(PIN, str(tool["known_good_version"]))
    assert str(tool["known_good_version"]) == str(_trunk_linter()["known_good_version"])


@pytest.mark.parametrize("version", ["3.0.0", "3.0.0-rc.15"])
def test_trunk_version_regex_reads_the_whole_version_from_the_cli_output(version):
    # Trunk's ${semver} macro is opaque here, so the regex is explicit and must keep the rc suffix.
    command = _trunk_linter()["version_command"]
    assert command["run"] == "slopvac --version"
    match = re.search(command["parse_regex"], f"slopvac {version}\n")
    assert match
    assert match.group(1) == version


def test_trunk_skips_native_windows():
    # 3.0 has no native Windows build; Windows users run Trunk under WSL.
    assert _trunk_linter()["supported_platforms"] == ["linux", "macos"]


def test_both_integrations_pin_the_same_release():
    (tool,) = _load(TRUNK)["tools"]["definitions"]
    assert str(tool["known_good_version"]) == _megalinter_pin()


@pytest.fixture(scope="session")
def slopvac_binary() -> Path:
    """Build the workspace CLI once; the argv tests run it."""
    cargo = shutil.which("cargo")
    if cargo is None:
        pytest.skip("cargo is not installed")
    subprocess.run([cargo, "build", "--quiet", "-p", "slopvac"], cwd=ROOT, check=True)
    return ROOT / "target" / "debug" / "slopvac"


def _megalinter_argv(report: Path, config: Path, target: Path) -> list[str]:
    linter = _megalinter_linter()
    sarif = [
        arg.replace("{{SARIF_OUTPUT_FILE}}", str(report))
        for arg in linter["cli_sarif_args"]
    ]
    return [
        *linter["cli_lint_extra_args"],
        linter["cli_config_arg_name"],
        str(config),
        *sarif,
        str(target),
    ]


def _trunk_argv(report: Path, config: Path, target: Path) -> list[str]:
    run = _trunk_linter()["commands"][0]["run"]
    run = run.replace("${tmpfile}", str(report)).replace("${target}", str(target))
    words = shlex.split(run)
    assert words[0] == "slopvac"
    return words[1:]


@pytest.mark.parametrize(
    "build_argv", [_megalinter_argv, _trunk_argv], ids=["megalinter", "trunk"]
)
def test_descriptor_command_is_accepted_by_the_cli(
    tmp_path, slopvac_binary, build_argv
):
    config = tmp_path / "slopvac.toml"
    config.write_text("schema_version = 3\n", encoding="utf-8")
    target = tmp_path / "doc.md"
    target.write_text("# Title\n\nA short sentence.\n", encoding="utf-8")
    report = tmp_path / "report.sarif"
    done = subprocess.run(
        [str(slopvac_binary), *build_argv(report, config, target)],
        capture_output=True,
        text=True,
        check=False,
        cwd=tmp_path,
    )
    # Exit 2 covers a clap usage error and an incomplete check; both fail the integration.
    assert done.returncode in (0, 1), done.stderr
    assert '"version"' in report.read_text(encoding="utf-8")


def test_lint_help_lists_every_descriptor_flag(slopvac_binary):
    done = subprocess.run(
        [str(slopvac_binary), "lint", "--help"],
        capture_output=True,
        text=True,
        check=True,
    )
    for flag in ("--format", "--out", "--config"):
        assert flag in done.stdout
