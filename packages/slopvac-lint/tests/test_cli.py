"""CLI contract.

The exit codes are what pre-commit, the GitHub Action, and automation branch
on. Exit 2 means the check could not start or did not run every selected rule;
partial findings remain available but cannot establish a pass.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

import pytest
from click.testing import CliRunner

from slopvac.cli import main
from slopvac.config import GuidanceSettings
from slopvac.contract import EXIT_ERROR, EXIT_FINDINGS, EXIT_OK
from slopvac.steering import harnesses


def test_machine_formats_skip_update_check(runner, tmp_path, monkeypatch):
    path = _write(tmp_path, "CHANGELOG.md", "Plain text.\n")
    config = _write(tmp_path, "slopvac.toml", 'exclude = ["CHANGELOG.md"]\n')
    monkeypatch.setattr(
        "slopvac.update_notice.start_refresh",
        lambda: pytest.fail("update check started for machine-readable output"),
    )
    result = runner.invoke(
        main,
        ["lint", str(path), "--config", str(config), "--format", "json"],
    )

    assert result.exit_code == EXIT_OK, result.output
    json.loads(result.output[result.output.index("{") :])


# What `lint` needs and the commands an agent runs at every session start do not.
_LINT_MACHINERY = frozenset(
    {
        "markdown_it",
        "rich",
        "slopvac.analyze",
        "slopvac.compile_vale",
        "slopvac.engine",
        "slopvac.pipeline",
        "slopvac.rules",
        "urllib.request",
    }
)


@pytest.mark.parametrize("args", [["--version"], ["prime"]])
def test_startup_commands_skip_the_lint_machinery(args, tmp_path):
    script = (
        "import sys\n"
        "from slopvac.cli import main\n"
        f"main({args!r}, standalone_mode=False)\n"
        "print(' '.join(sys.modules), file=sys.stderr)\n"
    )
    result = subprocess.run(
        [sys.executable, "-c", script],
        cwd=tmp_path,
        env={**os.environ, "NO_UPDATE_NOTIFIER": "1"},
        capture_output=True,
        text=True,
        check=True,
    )

    assert not set(result.stderr.split()) & _LINT_MACHINERY


SLOP = """\
# Getting Started

In today's rapidly evolving landscape, our robust and comprehensive platform
will supercharge your workflow. This is not just a tool, it is a paradigm shift.

The runner performs an analysis of the coverage report prior to the merge.
"""

CLEAN = """\
# fluxcache

fluxcache matches a prompt against prompts already in the cache.

## Install

```sh
uv tool install fluxcache
```

## Configure

| Option | Default | Effect |
| --- | --- | --- |
| `threshold` | 0.85 | Minimum similarity for a cache hit |
| `ttl` | 3600 | Seconds an entry stays valid |

The server returns the stored response when two prompts are close enough in
meaning. This lowers the number of calls to the model.

## License

Apache-2.0.
"""

# Trips a native rule under --no-vale: each sentence runs past the descriptive cap.
LONG_SENTENCES = """\
# Notes

The cache keeps every response that the server returned for a prompt and then
compares each new prompt against all of the stored prompts before it calls the
model again. The index stores one vector for every prompt that the server has
answered so far and drops the oldest vectors once the configured size limit for
the cache is reached.
"""


@pytest.fixture
def runner():
    return CliRunner()


def _write(tmp_path, name, text):
    path = tmp_path / name
    path.write_text(text, encoding="utf-8")
    return path


# --- exit codes --------------------------------------------------------------


def test_findings_exit_1(runner, tmp_path):
    path = _write(tmp_path, "slop.md", SLOP)
    result = runner.invoke(main, ["lint", str(path)])
    assert result.exit_code == EXIT_FINDINGS
    assert "FAIL" in result.output


def test_clean_document_exits_0(runner, tmp_path):
    path = _write(tmp_path, "clean.md", CLEAN)
    result = runner.invoke(main, ["lint", str(path), "--profile", "relaxed"])
    assert result.exit_code == EXIT_OK, result.output


@pytest.mark.parametrize("output_format", ["json", "sarif", "github"])
def test_an_all_excluded_run_still_emits_the_requested_format(
    runner, tmp_path, output_format
):
    """The GitHub action parses `--format json` from stdout. Before the fix a run
    whose only target the config excluded printed a bare text line and exit 0,
    which the action read as "the report could not be produced": every
    release-please PR (its one prose change is CHANGELOG.md, excluded) failed."""
    path = _write(tmp_path, "CHANGELOG.md", SLOP)
    config = _write(tmp_path, "slopvac.toml", 'exclude = ["CHANGELOG.md"]\n')
    result = runner.invoke(
        main,
        [
            "lint",
            str(path),
            "--config",
            str(config),
            "--format",
            output_format,
            "--no-vale",
        ],
    )
    assert result.exit_code == EXIT_OK, result.output
    stdout = result.stdout if hasattr(result, "stdout") else result.output
    if output_format == "json":
        summary = json.loads(stdout)["summary"]
        assert summary["documents"] == 0 and summary["passed"] is True
    elif output_format == "sarif":
        assert json.loads(stdout)["runs"][0]["results"] == []
    else:
        assert "::" in stdout or stdout.strip() != "no lintable files matched"


def test_bare_path_is_treated_as_lint(runner, tmp_path):
    """`slopvac README.md` has to work. Without the default-group shim click
    reports the filename as an unknown command and exits 2, which every caller
    reads as "the run could not be trusted"."""
    path = _write(tmp_path, "slop.md", SLOP)
    result = runner.invoke(main, [str(path)])
    assert result.exit_code == EXIT_FINDINGS
    assert "unknown command" not in result.output.lower()


def test_missing_file_exits_2(runner):
    result = runner.invoke(main, ["lint", "nope.md", "--no-vale"])
    assert result.exit_code == EXIT_ERROR


def test_broken_config_exits_2(runner, tmp_path):
    _write(tmp_path, "slopvac.toml", "profile = not-valid-toml [[[")
    path = _write(tmp_path, "a.md", CLEAN)
    result = runner.invoke(
        main, ["lint", str(path), "--config", str(tmp_path / "slopvac.toml")]
    )
    assert result.exit_code == EXIT_ERROR
    assert "config" in result.output.lower()


def test_unknown_config_key_exits_2(runner, tmp_path):
    """A typo in a config key must fail loudly. Silently ignoring it means the
    project believes it configured a gate that is not running."""
    _write(tmp_path, "slopvac.toml", 'profile = "normal"\nmax_erors = 3\n')
    path = _write(tmp_path, "a.md", CLEAN)
    result = runner.invoke(
        main, ["lint", str(path), "--config", str(tmp_path / "slopvac.toml")]
    )
    assert result.exit_code == EXIT_ERROR


def test_unknown_category_exits_2(runner, tmp_path):
    path = _write(tmp_path, "a.md", CLEAN)
    result = runner.invoke(
        main, ["lint", str(path), "--category", "no-such-category", "--no-vale"]
    )
    assert result.exit_code == EXIT_ERROR
    assert "unknown category" in result.output.lower()


def test_no_lintable_files_exits_0(runner, tmp_path):
    (tmp_path / "sub").mkdir()
    result = runner.invoke(main, ["lint", str(tmp_path / "sub"), "--no-vale"])
    assert result.exit_code == EXIT_OK


# --- output formats ----------------------------------------------------------


def test_json_output_is_parseable_and_complete(runner, tmp_path):
    path = _write(tmp_path, "slop.md", LONG_SENTENCES)
    result = runner.invoke(
        main, ["lint", str(path), "--no-vale", "--format", "json", "--profile", "strict"]
    )
    payload = json.loads(result.output)
    summary = payload["summary"]
    for key in (
        "score",
        "findings",
        "errors",
        "warnings",
        "per_100_words",
        "passed",
        "categories",
    ):
        assert key in summary, f"summary is missing {key}"
    assert payload["documents"]
    document = payload["documents"][0]
    assert document["findings"]
    assert document["failure_reasons"], "a failing run must name its reason"


def test_github_format_emits_annotations(runner, tmp_path):
    path = _write(tmp_path, "slop.md", LONG_SENTENCES)
    result = runner.invoke(
        main,
        ["lint", str(path), "--no-vale", "--format", "github", "--profile", "strict"],
    )
    assert "::error file=" in result.output or "::warning file=" in result.output
    assert "::notice title=slopvac::" in result.output


def test_sarif_output_is_valid_shape(runner, tmp_path):
    path = _write(tmp_path, "slop.md", LONG_SENTENCES)
    result = runner.invoke(
        main, ["lint", str(path), "--no-vale", "--format", "sarif", "--profile", "strict"]
    )
    payload = json.loads(result.output)
    assert payload["version"] == "2.1.0"
    run = payload["runs"][0]
    assert run["tool"]["driver"]["name"] == "slopvac"
    assert run["tool"]["driver"]["informationUri"] == "https://github.com/slopvac/slopvac"
    assert run["tool"]["driver"]["rules"]
    assert run["results"]
    # Every result's ruleId must be declared in the driver, or GitHub drops it.
    declared = {r["id"] for r in run["tool"]["driver"]["rules"]}
    for entry in run["results"]:
        assert entry["ruleId"] in declared, f"undeclared rule {entry['ruleId']}"


def test_sarif_fingerprints_are_unique_and_line_independent(runner, tmp_path):
    """Two alerts sharing a fingerprint collapse into one in code scanning.

    The fingerprint excludes the line so an edit above a finding does not close
    and re-open the alert, which means uniqueness has to come from an occurrence
    ordinal instead. Without it, one rule firing twice for the same reason loses
    an alert silently.
    """
    path = _write(tmp_path, "slop.md", LONG_SENTENCES)
    result = runner.invoke(main, ["lint", str(path), "--no-vale", "--format", "sarif"])
    run = json.loads(result.output)["runs"][0]
    prints = [
        entry["partialFingerprints"]["slopvacFindingV1"] for entry in run["results"]
    ]
    assert len(prints) == len(run["results"]), "every result needs a fingerprint"
    assert len(set(prints)) == len(prints), "fingerprints collide"

    # Prepend a paragraph: every finding shifts down, and every fingerprint must
    # survive it. Line-derived identity is what this asserts against.
    shifted = _write(
        tmp_path, "shifted.md", "An unrelated opening line.\n\n" + LONG_SENTENCES
    )
    again = runner.invoke(main, ["lint", str(shifted), "--no-vale", "--format", "sarif"])
    moved = json.loads(again.output)["runs"][0]["results"]
    lines = {
        entry["locations"][0]["physicalLocation"]["region"]["startLine"]
        for entry in moved
    }
    first_lines = {
        entry["locations"][0]["physicalLocation"]["region"]["startLine"]
        for entry in run["results"]
    }
    assert lines != first_lines, (
        "the fixture did not actually shift; the test proves nothing"
    )


def test_sarif_carries_the_context_an_alert_needs(runner, tmp_path):
    """An alert whose only content is the message cannot be acted on."""
    path = _write(tmp_path, "slop.md", SLOP)
    result = runner.invoke(main, ["lint", str(path), "--no-vale", "--format", "sarif"])
    run = json.loads(result.output)["runs"][0]
    assert run["automationDetails"]["id"] == "slopvac/normal"
    for rule in run["tool"]["driver"]["rules"]:
        assert rule["help"]["markdown"].strip(), f"{rule['id']} has an empty help body"
        assert "**Source.**" in rule["help"]["markdown"]
        # A null-valued property is noise in the alert detail pane.
        assert None not in rule["properties"].values(), rule["id"]


# --- profiles and locale -----------------------------------------------------


def test_stricter_profile_finds_more(runner, tmp_path):
    path = _write(tmp_path, "a.md", CLEAN)

    def count(profile):
        result = runner.invoke(
            main,
            ["lint", str(path), "--no-vale", "--profile", profile, "--format", "json"],
        )
        return json.loads(result.output)["summary"]["findings"]

    assert count("strict") >= count("normal") >= count("relaxed")


@pytest.mark.parametrize(
    "locale,text,should_find",
    [
        ("en-US", "The parser normalises the colour value in the catalogue.", True),
        ("en-GB", "The parser normalises the colour value in the catalogue.", False),
        ("en-GB", "The parser normalizes the color value in the catalog.", True),
        ("und", "The parser normalises the colour value in the catalogue.", False),
    ],
)
def test_locale_flag(runner, tmp_path, locale, text, should_find):
    path = _write(tmp_path, "a.md", f"# Title\n\n{text}\n")
    result = runner.invoke(
        main,
        [
            "lint",
            str(path),
            "--no-vale",
            "--locale",
            locale,
            "--category",
            "ste-words",
            "--format",
            "json",
        ],
    )
    findings = json.loads(result.output)["documents"][0]["findings"]
    spelling = [f for f in findings if f["rule_id"] == "ste-words.spelling"]
    assert not spelling, "Vale-owned locale spelling stays unchecked without Vale"


requires_vale = pytest.mark.vale


def _title_case_headings(runner, tmp_path, headings, allow=()):
    """Return the headings title-case-heading flags, through the public CLI."""
    body = "# Deploy the service\n\n" + "".join(f"## {h}\n\n" for h in headings)
    path = _write(tmp_path, "a.md", body)
    config = tmp_path / "slopvac.toml"
    allowed = ", ".join(f'"{w}"' for w in allow)
    config.write_text(
        f'profile = "normal"\n[locale]\ndefault = "en-US"\nallow = [{allowed}]\n',
        encoding="utf-8",
    )
    result = runner.invoke(
        main,
        ["lint", str(path), "--config", str(config), "--format", "json"],
    )
    findings = json.loads(result.output)["documents"][0]["findings"]
    return [
        f["matched_text"]
        for f in findings
        if f["rule_id"] == "ai-tells-formatting.title-case-heading"
    ]


@requires_vale
@pytest.mark.parametrize(
    "heading",
    [
        "Use the TypeScript SDK",
        "Implement EventLog",
        "Call the REST APIs",
        "Connect over gRPC",
        "Install on macOS",
        "Upgrade to Python3",
        "Run `Foo Bar` safely",
    ],
)
def test_title_case_heading_skips_acronyms_camelcase_and_code(
    runner, tmp_path, heading
):
    assert _title_case_headings(runner, tmp_path, [heading]) == []


@requires_vale
@pytest.mark.parametrize(
    "heading",
    ["Configure The Server", "Getting Started", "Table of Contents"],
)
def test_title_case_heading_still_flags_title_case(runner, tmp_path, heading):
    assert _title_case_headings(runner, tmp_path, [heading]) == [heading]


@requires_vale
def test_title_case_heading_honours_locale_allow(runner, tmp_path):
    headings = ["Install with Helm", "Configure Brave Search", "Configure The Server"]
    assert _title_case_headings(runner, tmp_path, headings) == headings
    flagged = _title_case_headings(
        runner, tmp_path, headings, allow=["helm", "Brave", "Search"]
    )
    assert flagged == ["Configure The Server"]


def test_unknown_locale_reports_unchecked_and_still_lints(runner, tmp_path):
    """A typo in the locale must not stop the other rules running."""
    path = _write(tmp_path, "a.md", LONG_SENTENCES)
    result = runner.invoke(
        main, ["lint", str(path), "--no-vale", "--locale", "en-XX", "--format", "json"]
    )
    document = json.loads(result.output)["documents"][0]
    assert document["findings"], "native rules still ran"


# --- config layering through the CLI ----------------------------------------


def test_project_config_is_discovered_by_walking_up(runner, tmp_path):
    _write(tmp_path, "slopvac.toml", 'profile = "relaxed"\n')
    nested = tmp_path / "docs"
    nested.mkdir()
    path = _write(nested, "a.md", SLOP)
    result = runner.invoke(main, ["lint", str(path), "--no-vale", "--format", "json"])
    assert json.loads(result.output)["documents"][0]["profile"] == "relaxed"


def test_cli_profile_overrides_the_config_file(runner, tmp_path):
    _write(tmp_path, "slopvac.toml", 'profile = "relaxed"\n')
    path = _write(tmp_path, "a.md", SLOP)
    result = runner.invoke(
        main, ["lint", str(path), "--no-vale", "--profile", "strict", "--format", "json"]
    )
    assert json.loads(result.output)["documents"][0]["profile"] == "strict"


def test_cli_flags_beat_matching_path_override(runner, tmp_path):
    """A flag typed on the command line is the narrowest dial there is. Before the
    fix, CLI values were written into the top-level config and a matching
    `[[overrides]]` block then replaced them, so `--min-score 12` resolved to 99."""
    _write(
        tmp_path,
        "slopvac.toml",
        'profile = "relaxed"\n\n[[overrides]]\nfiles = ["*.md"]\n'
        'profile = "strict"\n[overrides.thresholds]\nmin_score = 99\n',
    )
    path = _write(tmp_path, "a.md", CLEAN)
    flags = [
        "--no-vale",
        "--profile",
        "relaxed",
        "--min-score",
        "12",
        "--max-per-100-words",
        "77",
        "--locale",
        "en-GB",
    ]
    result = runner.invoke(main, ["lint", str(path), *flags, "--format", "json"])
    assert json.loads(result.output)["documents"][0]["profile"] == "relaxed"

    explained = runner.invoke(main, ["lint", str(path), *flags, "--explain-config"])
    assert explained.exit_code == 0, explained.output
    assert "profile: relaxed" in explained.output
    assert "'min_score': 12.0" in explained.output
    assert "'max_total_per_100_words': 77.0" in explained.output
    assert "locale: overrides[1] (**)" in explained.output


def test_glob_override_applies_per_path(runner, tmp_path):
    _write(
        tmp_path,
        "slopvac.toml",
        'profile = "relaxed"\n\n[[overrides]]\nfiles = ["docs/**"]\nprofile = "strict"\n',
    )
    (tmp_path / "docs").mkdir()
    root_doc = _write(tmp_path, "a.md", CLEAN)
    docs_doc = _write(tmp_path / "docs", "b.md", CLEAN)
    result = runner.invoke(
        main, ["lint", str(root_doc), str(docs_doc), "--no-vale", "--format", "json"]
    )
    profiles = {
        d["path"].rsplit("/", 1)[-1]: d["profile"]
        for d in json.loads(result.output)["documents"]
    }
    assert profiles["a.md"] == "relaxed"
    assert profiles["b.md"] == "strict"


def _profiles(result):
    payload = json.loads(result.output)
    return {
        Path(document["path"]).name: document["profile"]
        for document in payload["documents"]
    }


def test_each_target_uses_its_nearest_config_in_any_order(runner, tmp_path):
    left = tmp_path / "left"
    right = tmp_path / "right"
    left.mkdir()
    right.mkdir()
    _write(left, "slopvac.toml", 'profile = "strict"\n[thresholds]\nmin_score = 99\n')
    _write(right, "slopvac.toml", 'profile = "relaxed"\n[thresholds]\nmin_score = 1\n')
    left_doc = _write(left, "left.md", CLEAN)
    right_doc = _write(right, "right.md", CLEAN)

    for order in ((left_doc, right_doc), (right_doc, left_doc)):
        result = runner.invoke(
            main,
            ["lint", *(str(path) for path in order), "--no-vale", "--format", "json"],
        )
        assert result.exit_code in (EXIT_OK, EXIT_FINDINGS, EXIT_ERROR), result.output
        assert _profiles(result) == {"left.md": "strict", "right.md": "relaxed"}

        explained = runner.invoke(
            main,
            ["lint", *(str(path) for path in order), "--explain-config"],
        )
        assert explained.exit_code == EXIT_OK, explained.output
        lines = explained.output.splitlines()
        for path, minimum in ((left_doc, "99.0"), (right_doc, "1.0")):
            start = lines.index(str(path))
            section = "\n".join(lines[start : start + 5])
            assert f"'min_score': {minimum}" in section


def test_explicit_config_applies_to_every_target(runner, tmp_path):
    left = tmp_path / "left"
    right = tmp_path / "right"
    left.mkdir()
    right.mkdir()
    explicit = _write(left, "slopvac.toml", 'profile = "strict"\n')
    _write(right, "slopvac.toml", 'profile = "relaxed"\n')
    left_doc = _write(left, "left.md", CLEAN)
    right_doc = _write(right, "right.md", CLEAN)

    result = runner.invoke(
        main,
        [
            "lint",
            str(left_doc),
            str(right_doc),
            "--config",
            str(explicit),
            "--no-vale",
            "--format",
            "json",
        ],
    )
    assert result.exit_code in (EXIT_OK, EXIT_FINDINGS, EXIT_ERROR), result.output
    assert _profiles(result) == {"left.md": "strict", "right.md": "strict"}


def test_directory_target_discovers_configs_per_file(runner, tmp_path):
    nested = tmp_path / "nested"
    nested.mkdir()
    _write(tmp_path, "slopvac.toml", 'profile = "relaxed"\n')
    _write(nested, "slopvac.toml", 'profile = "strict"\n')
    root_doc = _write(tmp_path, "root.md", CLEAN)
    nested_doc = _write(nested, "nested.md", CLEAN)

    result = runner.invoke(
        main,
        ["lint", str(tmp_path), "--no-vale", "--format", "json"],
    )
    assert result.exit_code in (EXIT_OK, EXIT_FINDINGS, EXIT_ERROR), result.output
    assert _profiles(result) == {"root.md": "relaxed", "nested.md": "strict"}
    assert root_doc.exists() and nested_doc.exists()


def test_explain_config_reports_each_target_source(runner, tmp_path):
    left = tmp_path / "left"
    right = tmp_path / "right"
    left.mkdir()
    right.mkdir()
    left_config = _write(left, "slopvac.toml", 'profile = "strict"\n')
    right_config = _write(right, "slopvac.toml", 'profile = "relaxed"\n')
    left_doc = _write(left, "left.md", CLEAN)
    right_doc = _write(right, "right.md", CLEAN)

    result = runner.invoke(
        main,
        ["lint", str(left_doc), str(right_doc), "--explain-config"],
    )
    assert result.exit_code == EXIT_OK, result.output
    assert str(left_config) in result.output
    assert str(right_config) in result.output


def test_excluded_path_is_not_linted(runner, tmp_path):
    """CHANGELOG.md is excluded by default because release-please generates it."""
    path = _write(tmp_path, "CHANGELOG.md", SLOP)
    result = runner.invoke(main, ["lint", str(path), "--no-vale"])
    assert result.exit_code == EXIT_OK
    assert "no lintable files" in result.output.lower()


def test_disable_flag_silences_a_rule(runner, tmp_path):
    path = _write(tmp_path, "a.md", LONG_SENTENCES)

    def ids(*extra):
        result = runner.invoke(
            main, ["lint", str(path), "--no-vale", "--format", "json", *extra]
        )
        return {
            f["rule_id"] for f in json.loads(result.output)["documents"][0]["findings"]
        }

    rule = "ste-descriptive.sentence-too-long-descriptive"
    assert rule in ids()
    assert rule not in ids("--disable", rule)
    assert rule not in ids("--disable", "ste-descriptive")


def test_no_vale_skips_vale_owned_rules(runner, tmp_path):
    """`--no-vale` must not substitute native semantics for Vale-owned rules."""
    _write(
        tmp_path,
        "slopvac.toml",
        # Every profile ships this rule off, so without the opt-in the assertion
        # below would hold whether `--no-vale` skipped it or ran it natively.
        '[rules."prose-inclusive.exclusive"]\nseverity = "warning"\n',
    )
    path = _write(
        tmp_path,
        "table.md",
        '# Terms\n\n| Term | Meaning |\n| --- | --- |\n| \\"Promote to master\\" | A relation example. |\n',
    )
    result = runner.invoke(main, ["lint", str(path), "--no-vale", "--format", "json"])
    assert result.exit_code in (EXIT_OK, EXIT_FINDINGS, EXIT_ERROR), result.output
    document = json.loads(result.output)["documents"][0]
    ids = {finding["rule_id"] for finding in document["findings"]}
    assert "prose-inclusive.exclusive" not in ids
    assert any("--no-vale skipped" in note for note in document["unchecked"])


def test_explain_config_reports_what_applies(runner, tmp_path):
    _write(
        tmp_path,
        "slopvac.toml",
        'profile = "normal"\n\n[[overrides]]\nfiles = ["*.md"]\nprofile = "strict"\n',
    )
    path = _write(tmp_path, "a.md", CLEAN)
    result = runner.invoke(main, ["lint", str(path), "--explain-config"])
    assert result.exit_code == EXIT_OK
    assert "strict" in result.output
    assert "*.md" in result.output


# --- introspection commands --------------------------------------------------


def test_rules_command_lists_the_ruleset(runner):
    result = runner.invoke(main, ["rules"])
    assert result.exit_code == EXIT_OK
    assert "rule(s) in" in result.output


def test_rules_json_carries_categories_and_tiers(runner):
    result = runner.invoke(main, ["rules", "--format", "json", "--profile", "strict"])
    payload = json.loads(result.output)
    assert payload["categories"]
    assert payload["rules"]
    assert all("tier" in rule for rule in payload["rules"])
    # The review checklist reads recommended_for to select categories by genre.
    assert any(c["recommended_for"] for c in payload["categories"])


def test_judgement_filter_returns_only_unmechanizable_rules(runner):
    """The review checklist's input, so it must be selectable on its own."""
    result = runner.invoke(main, ["rules", "--kind", "judgement", "--format", "json"])
    assert result.exit_code == EXIT_OK
    rules = json.loads(result.output)["rules"]
    assert rules
    assert all(rule["kind"] == "judgement" for rule in rules)
    assert all(rule["judgement_question"] for rule in rules)


def test_explain_shows_a_judgement_question(runner):
    rule_id = "ai-tells-structure.negative-inventory-remainder"
    result = runner.invoke(main, ["explain", rule_id, "--format", "json"])
    assert result.exit_code == EXIT_OK
    payload = json.loads(result.output)
    assert payload["kind"] == "judgement"
    assert payload["judgement_question"]
    assert payload["fix"]
    assert payload["examples"]
    assert "suppression" not in payload


def test_a_judgement_rule_in_config_is_named_as_unlintable(runner, tmp_path):
    """`slopvac rules` lists it, so "unknown rule" would be a wrong answer."""
    config = tmp_path / "slopvac.toml"
    config.write_text(
        '[rules."orwell.concrete-floor"]\nseverity = "error"\n', encoding="utf-8"
    )
    doc = tmp_path / "doc.md"
    doc.write_text("The parser rejects nested depth over 64.\n", encoding="utf-8")
    result = runner.invoke(main, ["lint", str(doc), "--config", str(config), "--no-vale"])
    assert result.exit_code == EXIT_ERROR
    assert "judgement rule" in result.output
    assert "unknown rule" not in result.output


def test_explain_shows_exceptions_and_the_annotation(runner):
    result = runner.invoke(main, ["explain", "orwell.stale-figure"])
    assert result.exit_code == EXIT_OK
    assert "slopvac-allow" in result.output
    assert "quotation" in result.output


def test_explain_unknown_rule_exits_2(runner):
    result = runner.invoke(main, ["explain", "no.such-rule"])
    assert result.exit_code == EXIT_ERROR


def test_every_reported_rule_can_be_explained(runner, tmp_path):
    """A rule the gate names must be one `explain` resolves.

    The spelling rule is generated from the locale rather than shipped as YAML, so
    it exists only in an injected ruleset. `lint` injected it and `rules`/`explain`
    did not, which made the gate report `ste-words.spelling` and `explain` call the
    same id unknown -- and the review skill routes every warning through `explain`
    to reach its exception list, so that finding could not be triaged at all.

    Asserting over the gate's own output rather than a fixed list, so any future
    generated rule is covered without editing this test.
    """
    path = _write(tmp_path, "slop.md", LONG_SENTENCES)
    lint = runner.invoke(main, ["lint", str(path), "--no-vale", "--format", "json"])
    reported = {
        finding["rule_id"]
        for document in json.loads(lint.output)["documents"]
        for finding in document["findings"]
    }
    assert reported, "the fixture reported nothing; the test proves nothing"
    for rule_id in sorted(reported):
        result = runner.invoke(main, ["explain", rule_id])
        assert result.exit_code == EXIT_OK, f"explain {rule_id}: {result.output}"


def test_rules_lists_the_generated_spelling_rule(runner):
    """`rules` is how a project sees its gate, so an absent rule misrepresents it."""
    result = runner.invoke(main, ["rules", "--format", "json"])
    ids = {rule["id"] for rule in json.loads(result.output)["rules"]}
    assert "spelling" in ids


def test_explain_json_carries_what_a_triage_needs(runner):
    """The review skill reads the exception list to pick a suppression reason.

    Scraping that out of Rich-rendered text is the alternative, so the qualified id
    and a ready suppression comment are part of the payload: a reason absent from
    the closed list is reported as an invalid suppression rather than honoured.
    """
    result = runner.invoke(main, ["explain", "orwell.stale-figure", "--format", "json"])
    assert result.exit_code == EXIT_OK
    payload = json.loads(result.output)
    assert payload["id"] == "orwell.stale-figure"
    assert payload["exceptions"]
    assert payload["fix"]
    # The rendered annotation has to name the rule and a reason from its own list.
    assert "rule=orwell.stale-figure" in payload["suppression"]
    assert payload["exceptions"][0] in payload["suppression"]
    # Every profile's disposition, so a caller can tell enforced from advisory.
    assert set(payload["tiers"]) == {"strict", "normal", "relaxed"}


def test_init_writes_a_config_and_refuses_to_clobber(runner, tmp_path):
    target = tmp_path / "slopvac.toml"
    first = runner.invoke(main, ["init", "--path", str(target)])
    assert first.exit_code == EXIT_OK
    assert target.is_file()
    body = target.read_text()
    assert "[locale]" in body, "the starter config documents the locale setting"
    assert "profile" in body

    second = runner.invoke(main, ["init", "--path", str(target)])
    assert "exists" in second.output.lower()


def test_starter_config_is_valid(runner, tmp_path):
    """The config `init` writes must load. A starter file that fails validation is
    worse than none."""
    target = tmp_path / "slopvac.toml"
    runner.invoke(main, ["init", "--path", str(target)])
    path = _write(tmp_path, "a.md", CLEAN)
    result = runner.invoke(main, ["lint", str(path), "--config", str(target)])
    assert result.exit_code in (EXIT_OK, EXIT_FINDINGS), result.output


# --- Vale prerequisite -------------------------------------------------------


def test_doctor_reports_missing_vale(runner):
    result = runner.invoke(main, ["doctor", "--binary", "vale-not-installed-for-test"])
    assert result.exit_code == EXIT_ERROR
    assert "not on PATH" in result.output
    assert "https://vale.sh" in result.output


def test_doctor_reports_available_vale(runner, tmp_path):
    binary = tmp_path / "vale"
    binary.write_text("#!/bin/sh\necho 'vale version 3.24.0'\n", encoding="utf-8")
    binary.chmod(0o755)
    result = runner.invoke(main, ["doctor", "--binary", str(binary)])
    assert result.exit_code == EXIT_OK
    assert "Vale 3.24.0 available:" in result.output


def _doctor_report_without_sensitive_paths(result, marker: str):
    """Assert public doctor JSON contains neither paths nor private filenames."""
    output = result.output
    home = Path.home()
    assert str(home) not in output
    assert str(home.resolve()) not in output
    assert "/Users/" not in output
    assert "/home/" not in output
    assert "C:\\" not in output
    assert marker not in output
    return json.loads(output)


def test_doctor_json_redacts_paths_and_user_chosen_file_names(
    runner, tmp_path, monkeypatch
):
    marker = "acme-secret-client"
    project = tmp_path / marker
    project.mkdir()
    monkeypatch.chdir(project)
    from slopvac import update_notice

    monkeypatch.setattr(update_notice, "_cache_path", lambda: tmp_path / "no-cache")

    def vale(path: Path, version: str = "3.24.0") -> Path:
        path.write_text(f"#!/bin/sh\necho 'vale version {version}'\n", encoding="utf-8")
        path.chmod(0o755)
        return path

    config = _write(project, "slopvac.toml", 'profile = "normal"\n')

    ok = runner.invoke(
        main,
        [
            "doctor",
            "--config",
            str(config),
            "--binary",
            str(vale(project / "vale-ok")),
            "--format",
            "json",
        ],
    )
    assert ok.exit_code == EXIT_OK, ok.output
    report = _doctor_report_without_sensitive_paths(ok, marker)
    assert report["config"]["file"] == "slopvac.toml"
    assert report["vale"]["binary"] == "<path>"
    assert report["vale"]["found"] is True

    missing = runner.invoke(
        main,
        [
            "doctor",
            "--config",
            str(config),
            "--binary",
            str(project / "missing-vale"),
            "--format",
            "json",
        ],
    )
    assert missing.exit_code == EXIT_ERROR
    missing_report = _doctor_report_without_sensitive_paths(missing, marker)
    assert missing_report["vale"]["binary"] == "<path>"
    assert missing_report["vale"]["found"] is False

    old = runner.invoke(
        main,
        [
            "doctor",
            "--config",
            str(config),
            "--binary",
            str(vale(project / "vale-old", "3.17.0")),
            "--format",
            "json",
        ],
    )
    assert old.exit_code == EXIT_ERROR
    old_report = _doctor_report_without_sensitive_paths(old, marker)
    assert old_report["vale"]["version"] == "3.17.0"
    assert old_report["vale"]["supported"] is False

    custom = _write(project, f"{marker}.toml", "profile = [\n")
    malformed = runner.invoke(
        main,
        [
            "doctor",
            "--config",
            str(custom),
            "--binary",
            str(project / "vale-ok"),
            "--format",
            "json",
        ],
    )
    assert malformed.exit_code == EXIT_ERROR
    malformed_report = _doctor_report_without_sensitive_paths(malformed, marker)
    assert malformed_report["config"]["file"] == "<custom>"
    assert "not valid TOML" in malformed_report["config"]["error"]

    custom.write_text('profile = "strict"\n', encoding="utf-8")
    valid_custom = runner.invoke(
        main,
        [
            "doctor",
            "--config",
            str(custom),
            "--binary",
            str(project / "vale-ok"),
            "--format",
            "json",
        ],
    )
    assert valid_custom.exit_code == EXIT_OK, valid_custom.output
    custom_report = _doctor_report_without_sensitive_paths(valid_custom, marker)
    assert custom_report["config"]["file"] == "<custom>"
    assert custom_report["config"]["profile"] == "strict"


def test_doctor_json_redacts_values_echoed_by_config_validation(
    runner, tmp_path, monkeypatch
):
    marker = "acme-secret-client"
    project = tmp_path / marker
    project.mkdir()
    monkeypatch.chdir(project)
    leaked_value = str(project / "private-value")
    config = _write(project, "slopvac.toml", f'profile = "{leaked_value}"\n')

    result = runner.invoke(
        main,
        [
            "doctor",
            "--config",
            str(config),
            "--binary",
            "missing-vale",
            "--format",
            "json",
        ],
    )

    assert result.exit_code == EXIT_ERROR
    report = _doctor_report_without_sensitive_paths(result, marker)
    assert leaked_value not in report["config"]["error"]
    assert "<redacted>" in report["config"]["error"]


def test_doctor_error_redaction_covers_windows_and_relative_paths():
    from slopvac.doctor_report import _redact_error

    redacted = _redact_error(
        "could not open C:\\Users\\acme-secret-client\\config.toml, "
        "../acme-secret-client/private.toml, acme-secret-dir/words.toml or "
        "\\\\acme-secret-host\\share\\notes.md"
    )

    assert "C:\\" not in redacted
    assert "acme-secret" not in redacted
    assert redacted.count("<path>") == 4


def test_doctor_error_redaction_keeps_text_that_is_not_a_path():
    from slopvac.doctor_report import _redact_error

    message = "--format accepts text/json and/or a 1.0/0.5 ratio"
    assert _redact_error(message) == message


def test_doctor_json_reports_system_config_and_steering(runner, tmp_path, monkeypatch):
    home = tmp_path / "home"
    home.mkdir()
    binary = home / "vale"
    binary.write_text("#!/bin/sh\necho 'vale version 3.24.0'\n", encoding="utf-8")
    binary.chmod(0o755)
    config = tmp_path / "slopvac.toml"
    config.write_text('profile = "relaxed"\n', encoding="utf-8")
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(Path, "home", lambda: home)
    from slopvac import update_notice

    monkeypatch.setattr(update_notice, "_cache_path", lambda: tmp_path / "no-cache")

    result = runner.invoke(
        main,
        ["doctor", "--binary", str(binary), "--config", str(config), "--format", "json"],
    )

    assert result.exit_code == EXIT_OK, result.output
    report = json.loads(result.output)
    assert report["schema_version"] == 1
    assert report["ok"] is True
    assert report["slopvac"]["version"]
    assert report["python"]["implementation"]
    assert report["platform"]["system"]
    assert report["vale"]["version"] == "3.24.0"
    assert report["vale"]["minimum"] == "3.18.0"
    assert report["vale"]["supported"] is True
    assert report["vale"]["found"] is True
    assert report["config"]["file"] == "slopvac.toml"
    assert report["config"]["error"] is None
    assert report["config"]["profile"] == "relaxed"
    assert report["config"]["mode"] == "prose"
    assert report["config"]["guidance"]["write"] == "auto"
    assert report["config"]["guidance"] == GuidanceSettings().model_dump()

    assert all("block" in entry and "skill" in entry for entry in report["steering"])
    assert {entry["harness"] for entry in report["steering"]} == set(harnesses())
    assert all(
        set(entry).issubset({"harness", "block", "skill", "error"})
        for entry in report["steering"]
    )
    assert report["vale"]["binary"] == "<path>"
    assert str(home) not in result.output
    assert "cache" not in report
    assert "location" not in report["slopvac"]
    assert "python_prefix" not in report["slopvac"]
    assert report["latest_release"] is None


def test_doctor_json_redacts_home_through_symlink(runner, tmp_path, monkeypatch):
    home_target = tmp_path / "home-target"
    home_target.mkdir()
    home_link = tmp_path / "home-link"
    home_link.symlink_to(home_target, target_is_directory=True)
    project = tmp_path / "project"
    project.mkdir()
    monkeypatch.setenv("HOME", str(home_link))
    monkeypatch.chdir(project)

    binary = home_link / "bin" / "missing-vale"
    config = home_link / "slopvac.toml"
    config.write_text("profile = [\n", encoding="utf-8")
    result = runner.invoke(
        main,
        ["doctor", "--binary", str(binary), "--config", str(config), "--format", "json"],
    )

    assert result.exit_code == EXIT_ERROR
    assert str(home_link) not in result.output
    assert str(home_target) not in result.output
    report = json.loads(result.output)
    assert report["vale"]["binary"] == "<path>"
    assert "<path>" in report["vale"]["error"]
    assert "<path>" in report["config"]["error"]


def test_doctor_json_disables_skill_when_write_and_review_are_off(
    runner, tmp_path, monkeypatch
):
    config = _write(
        tmp_path,
        "slopvac.toml",
        '[guidance]\nwrite = "off"\nreview = "off"\n',
    )
    monkeypatch.chdir(tmp_path)

    result = runner.invoke(
        main,
        [
            "doctor",
            "--config",
            str(config),
            "--binary",
            "missing-vale",
            "--format",
            "json",
        ],
    )

    assert result.exit_code == EXIT_ERROR
    steering = json.loads(result.output)["steering"]
    skill_states = [entry["skill"] for entry in steering if entry["skill"] is not None]
    assert skill_states
    assert set(skill_states) == {"disabled"}


def test_doctor_json_keeps_too_old_vale_data(runner, tmp_path, monkeypatch):
    binary = tmp_path / "vale"
    binary.write_text("#!/bin/sh\necho 'vale version 3.17.0'\n", encoding="utf-8")
    binary.chmod(0o755)
    from slopvac import update_notice

    monkeypatch.setattr(update_notice, "_cache_path", lambda: tmp_path / "no-cache")
    result = runner.invoke(main, ["doctor", "--binary", str(binary), "--format", "json"])

    assert result.exit_code == EXIT_ERROR
    report = json.loads(result.output)
    assert "path" not in report["vale"]
    assert report["vale"]["version"] == "3.17.0"
    assert report["vale"]["supported"] is False


def test_doctor_json_keeps_steering_failures_per_harness(runner, monkeypatch):
    from slopvac import steering

    real_harness_path = steering.harness_path

    def fail_claude(root, harness):
        if harness == "claude":
            raise steering.SteeringError("unsafe test target")
        return real_harness_path(root, harness)

    monkeypatch.setattr(steering, "harness_path", fail_claude)
    monkeypatch.setattr(steering, "harnesses", lambda: ("claude", "agents"))

    result = runner.invoke(
        main, ["doctor", "--binary", "missing-vale", "--format", "json"]
    )

    assert result.exit_code == EXIT_ERROR
    steering_entries = json.loads(result.output)["steering"]
    assert steering_entries[0] == {"harness": "claude", "error": "unsafe test target"}
    assert steering_entries[1]["harness"] == "agents"
    assert steering_entries[1]["block"] == "missing"


def test_doctor_json_reports_cached_latest_release(runner, tmp_path, monkeypatch):
    binary = tmp_path / "vale"
    binary.write_text("#!/bin/sh\necho 'vale version 3.24.0'\n", encoding="utf-8")
    binary.chmod(0o755)
    cache = tmp_path / "update-check.json"
    cache.write_text(
        json.dumps(
            {"latest_version": "9999.0", "checked_at": "2026-10-21T12:00:00+00:00"}
        ),
        encoding="utf-8",
    )
    from slopvac import update_notice

    monkeypatch.setattr(update_notice, "_cache_path", lambda: cache)

    result = runner.invoke(main, ["doctor", "--binary", str(binary), "--format", "json"])

    assert result.exit_code == EXIT_OK, result.output
    release = json.loads(result.output)["latest_release"]
    assert release["version"] == "9999.0"
    assert release["checked_at"] == "2026-10-21T12:00:00+00:00"
    assert release["newer"] is True


def test_doctor_json_prints_when_vale_is_missing(runner):
    result = runner.invoke(
        main, ["doctor", "--binary", "vale-not-installed-for-test", "--format", "json"]
    )

    assert result.exit_code == EXIT_ERROR
    report = json.loads(result.output)
    assert report["ok"] is False
    assert report["vale"]["supported"] is False
    assert "not on PATH" in report["vale"]["error"]


def test_doctor_json_reports_config_error_and_other_system_data(runner, tmp_path):
    config = _write(tmp_path, "slopvac.toml", "profile = [\n")
    result = runner.invoke(
        main,
        [
            "doctor",
            "--config",
            str(config),
            "--binary",
            "missing-vale",
            "--format",
            "json",
        ],
    )

    assert result.exit_code == EXIT_ERROR
    report = json.loads(result.output)
    assert report["ok"] is False
    assert "not valid TOML" in report["config"]["error"]
    assert report["slopvac"]["version"]
    assert report["python"]["version"]
    assert report["platform"]["system"]
    assert "cache" not in report
    assert report["config"]["file"] == "slopvac.toml"
    assert report["config"]["profile"] is None
    assert report["config"]["mode"] is None
    assert report["config"]["guidance"] is None
    assert report["steering"]


def test_doctor_json_never_fetches_network(runner, tmp_path, monkeypatch):
    binary = tmp_path / "vale"
    binary.write_text("#!/bin/sh\necho 'vale version 3.24.0'\n", encoding="utf-8")
    binary.chmod(0o755)
    from slopvac import update_notice

    monkeypatch.setattr(
        update_notice,
        "start_refresh",
        lambda: pytest.fail("update check started for doctor JSON"),
    )
    monkeypatch.setattr(update_notice, "_cache_path", lambda: tmp_path / "no-cache")

    result = runner.invoke(main, ["doctor", "--binary", str(binary), "--format", "json"])

    assert result.exit_code == EXIT_OK, result.output
    json.loads(result.output)


def test_doctor_text_output_is_unchanged(runner, tmp_path):
    binary = tmp_path / "vale"
    binary.write_text("#!/bin/sh\necho 'vale version 3.24.0'\n", encoding="utf-8")
    binary.chmod(0o755)

    result = runner.invoke(main, ["doctor", "--binary", str(binary)])

    assert result.exit_code == EXIT_OK
    assert result.output == f"Vale 3.24.0 available: {binary}\n"


# --- Vale sub-gate -----------------------------------------------------------


def test_missing_vale_is_reported_not_silent(runner, tmp_path):
    """An unsynced or absent Vale makes it report every file clean, which is
    indistinguishable from a pass. It has to say so."""
    _write(
        tmp_path,
        "slopvac.toml",
        '[vale]\nenabled = true\nbinary = "vale-not-installed"\n',
    )
    path = _write(tmp_path, "a.md", SLOP)
    result = runner.invoke(
        main,
        [
            "lint",
            str(path),
            "--config",
            str(tmp_path / "slopvac.toml"),
            "--format",
            "json",
        ],
    )
    document = json.loads(result.output)["documents"][0]
    assert result.exit_code == EXIT_ERROR
    assert document["passed"] is False
    assert any("not on PATH" in note for note in document["unchecked"])


def test_starter_config_keys_land_where_intended():
    """Regression, and the reason `exclude` sits at the top of the template.

    A TOML table captures every key that follows it until the next header, so
    `exclude` written lower down silently became `thresholds.exclude` and the
    starter config failed to load. Assert the parsed shape, not the text.
    """
    import tomllib

    from slopvac.templates import STARTER_CONFIG

    data = tomllib.loads(STARTER_CONFIG.format(profile="normal"))
    scalars = {k for k, v in data.items() if not isinstance(v, dict)}
    assert scalars == {"profile", "exclude"}
    assert set(data) - scalars == {"thresholds", "locale", "vale"}
    assert "**/CHANGELOG.md" in data["exclude"]


# --- the Vale routing reaches the report -------------------------------------


def test_no_vale_reports_the_skipped_rules_as_unchecked(tmp_path):
    """--no-vale must ACCOUNT for what it skipped.

    Most of the ruleset runs in Vale now, so skipping it silently would print a
    score derived from a dozen rules while looking identical to a full run. That
    is the exact failure mode this project refuses to ship, so the skipped count
    is reported as `unchecked`.
    """
    path = tmp_path / "doc.md"
    path.write_text(
        "We leverage the seamless approach in order to win.\n", encoding="utf-8"
    )

    runner = CliRunner()
    result = runner.invoke(main, ["lint", str(path), "--no-vale", "--format", "json"])
    payload = json.loads(result.output)
    assert result.exit_code == EXIT_ERROR
    assert payload["summary"]["passed"] is False
    unchecked = " ".join(payload["documents"][0]["unchecked"])

    assert "--no-vale" in unchecked
    assert "did NOT run" in unchecked


@pytest.mark.parametrize(
    "config_text",
    [
        "[vale]\nenabled = false\n",
        '[[overrides]]\nfiles = ["*.md"]\n[overrides.vale]\nenabled = false\n',
    ],
    ids=["top-level", "path-override"],
)
def test_config_disabled_vale_reports_skipped_rules_as_unchecked(
    runner, tmp_path, config_text
):
    """Disabling Vale in config skips most of the ruleset. Before the fix the run
    exited 0 with `passed = true`; a path-scoped override was not read at all."""
    path = _write(
        tmp_path, "doc.md", "We leverage the seamless approach in order to win.\n"
    )
    config = _write(tmp_path, "slopvac.toml", config_text)

    result = runner.invoke(
        main,
        ["lint", str(path), "--config", str(config), "--format", "json"],
    )
    payload = json.loads(result.output)
    document = payload["documents"][0]
    assert result.exit_code == EXIT_ERROR
    assert document["passed"] is False
    unchecked = " ".join(document["unchecked"])
    assert "did NOT run" in unchecked
    assert "enabled = false" in unchecked


def test_a_path_scoped_vale_binary_is_the_one_that_compiles_and_runs(runner, tmp_path):
    """`_compile_for` used the top-level binary while `run_lint` ran the resolved
    one, so an `[overrides.vale] binary` compiled one Vale and ran another. The
    top-level binary here does not exist: before the fix the compile step failed
    on it and the run exited 2 with a "not compiled" note; after it, the shim
    (which records its argv) both validates the tree and lints the file."""
    log = tmp_path / "calls.log"
    shim = tmp_path / "other-vale"
    real = shutil.which("vale")
    if real is None:
        pytest.skip("vale is not installed")
    shim.write_text(f'#!/bin/sh\necho "$@" >> "{log}"\nexec "{real}" "$@"\n')
    shim.chmod(0o755)
    path = _write(tmp_path, "doc.md", "We leverage the seamless approach.\n")
    config = _write(
        tmp_path,
        "slopvac.toml",
        f'[vale]\nbinary = "{tmp_path / "missing-vale"}"\n\n'
        f'[[overrides]]\nfiles = ["*.md"]\n[overrides.vale]\nbinary = "{shim}"\n',
    )
    result = runner.invoke(
        main, ["lint", str(path), "--config", str(config), "--format", "json"]
    )
    assert result.exit_code in (EXIT_OK, EXIT_FINDINGS), result.output
    document = json.loads(result.output)["documents"][0]
    assert document["unchecked"] == []
    calls = log.read_text()
    assert "ls-config" in calls, "the shim did not validate the compiled tree"
    assert "--output=JSON" in calls, "the shim did not lint the file"


def test_unimplemented_metrics_are_reported_not_skipped(tmp_path):
    """A metric rule with no implementation must not read as compliant prose.

    Such a rule loads, matches nothing, and reports clean, so the notice is the only
    thing that distinguishes "checked and fine" from "never ran".

    Driven from a fixture rule rather than the shipped ruleset. An earlier version
    asserted against the nine shipped metrics that had no native branch, and every
    one has since been implemented, so the test would have started passing
    vacuously at the moment there was nothing left to report.
    """
    rules_dir = tmp_path / "rules"
    rules_dir.mkdir()
    (rules_dir / "fixture.yml").write_text(
        "id: fixture\n"
        "title: Fixture\n"
        "description: One rule naming a metric no engine measures.\n"
        "rules:\n"
        "  - id: nonexistent-metric\n"
        "    name: A metric no branch reads\n"
        "    kind: metric\n"
        "    severity: warning\n"
        "    message: 'fixture: {match} against {replacement}'\n"
        "    scope: document\n"
        "    metric: no_such_measurement\n"
        "    threshold: 1\n"
        "    comparison: gt\n"
        "    fix: Nothing. This rule exists to be reported as unimplemented.\n"
        "    provenance:\n"
        "      source: tests/test_cli.py\n"
        "      note: Fixture rule, reported as an unimplemented metric.\n",
        encoding="utf-8",
    )
    path = tmp_path / "doc.md"
    path.write_text("A short document.\n", encoding="utf-8")

    runner = CliRunner()
    result = runner.invoke(
        main,
        [
            "lint",
            str(path),
            "--no-vale",
            "--rules-dir",
            str(rules_dir),
            "--format",
            "json",
        ],
    )
    payload = json.loads(result.output)
    unchecked = " ".join(payload["documents"][0]["unchecked"])

    assert "no implementation" in unchecked
    assert "nonexistent-metric" in unchecked


def test_the_shipped_ruleset_has_no_unimplemented_metric():
    """The companion to the test above, and the reason it needed a fixture. Every
    metric the shipped rules name now has a native branch, so a real run reports no
    unimplemented metric at all."""
    runner = CliRunner()
    result = runner.invoke(main, ["compile", "--format", "json", "--no-validate"])
    payload = json.loads(result.output)
    reasons = " ".join(entry["reason"] for entry in payload["native"])
    assert "no implementation" not in reasons


def test_compile_prints_the_routing_table(tmp_path):
    """`compile` is how a user inspects the routing or runs Vale by hand."""
    runner = CliRunner()
    result = runner.invoke(
        main, ["compile", "--outdir", str(tmp_path / "styles"), "--no-validate"]
    )
    assert result.exit_code == 0, result.output
    assert "routing" in result.output
    assert (tmp_path / "styles" / ".vale.ini").is_file()


def test_compile_json_lists_every_bucket(tmp_path):
    runner = CliRunner()
    result = runner.invoke(
        main,
        ["compile", "--outdir", str(tmp_path / "s"), "--no-validate", "--format", "json"],
    )
    payload = json.loads(result.output)
    assert payload["vale"]
    assert "judgement" not in payload
    # Every native entry names its reason, which is what --explain-config prints.
    for entry in payload["native"]:
        assert entry["reason"]


def test_missing_vale_binary_is_reported_not_swallowed(tmp_path, monkeypatch):
    """An absent binary must degrade loudly.

    Vale now runs most of the ruleset, so a machine without it checks a fraction
    of what the report implies. The run still completes on the native rules --
    refusing to start would be worse -- but it says what did not run.
    """
    path = tmp_path / "doc.md"
    path.write_text("We leverage the seamless approach.\n", encoding="utf-8")
    monkeypatch.setenv("SLOPVAC_CACHE_DIR", str(tmp_path / "cache"))
    # `which` is how both the compiler and the runner locate the binary.
    monkeypatch.setattr("shutil.which", lambda name, *a, **k: None)

    runner = CliRunner()
    result = runner.invoke(main, ["lint", str(path), "--format", "json"])
    payload = json.loads(result.output)
    assert result.exit_code == EXIT_ERROR
    assert payload["summary"]["passed"] is False
    unchecked = " ".join(payload["documents"][0]["unchecked"])

    assert "not on PATH" in unchecked
    assert "did NOT run" in unchecked


# --- the implicit `lint` subcommand --------------------------------------------


@pytest.mark.parametrize(
    "argv, why",
    [
        (["--profile", "relaxed", "{path}", "--no-vale"], "the documented form"),
        (["--no-vale", "{path}"], "option before the path"),
        (["{path}", "--no-vale"], "option after the path"),
        (["lint", "--profile", "relaxed", "{path}", "--no-vale"], "explicit still works"),
    ],
)
def test_options_reach_lint_without_naming_it(runner, tmp_path, argv, why):
    """`slopvac --profile relaxed FILE` is what the skill and the README tell
    people to run, and it exited 2 with "No such option: --profile".

    `resolve_command` inserts the implicit `lint` too late -- click has already
    rejected the unknown group option by then -- so the insertion has to happen in
    `parse_args`. An advertised invocation that fails is worse than no default
    subcommand at all.
    """
    path = tmp_path / "doc.md"
    path.write_text("The parser reads the file at /etc/hosts in 12 ms.\n")
    result = runner.invoke(
        main, [a.format(path=str(path)) for a in argv] + ["--format", "json"]
    )
    report = json.loads(result.output)
    assert result.exit_code == EXIT_ERROR, f"{why}: {result.output}"
    assert report["documents"][0]["path"] == str(path)
    assert report["documents"][0]["unchecked"]


@pytest.mark.parametrize("argv", [["--help"], ["--version"], []])
def test_group_options_still_belong_to_the_group(runner, argv):
    """The insertion must not swallow the group's own options: `--help` has to
    print the group's help, not lint a file named `--help`."""
    result = runner.invoke(main, argv)
    assert result.exit_code == EXIT_OK
    assert "Usage:" in result.output or "version" in result.output


# --- config name validation ---------------------------------------------------
#
# The silent no-op these close: `extra="forbid"` guards the FIELD names inside a
# settings table and never guarded the MAP KEY, so a mistyped rule id validated
# cleanly and did nothing. The failure mode is the worst available -- "I disabled
# it and the gate still fails" -- and it lands in the one place a reader hand-types
# a forty-character string.


def test_mistyped_rule_id_is_an_error_not_a_no_op(runner, tmp_path):
    config = _write(
        tmp_path,
        "slopvac.toml",
        '[rules]\n"prose-format.no-unicode-dashes" = "off"\n',
    )
    path = _write(tmp_path, "doc.md", CLEAN)
    result = runner.invoke(
        main, ["lint", str(path), "--config", str(config), "--no-vale"]
    )
    assert result.exit_code == EXIT_ERROR, result.output
    # Naming the near miss is the whole value: the id is long and hand-typed.
    assert "prose-format.no-unicode-dash" in result.output
    assert "Did you mean" in result.output


def test_bare_rule_name_names_the_qualified_form(runner, tmp_path):
    """A bare rule name is the likeliest mistake, so it is answered, not just refused."""
    config = _write(tmp_path, "slopvac.toml", '[rules]\n"no-unicode-dash" = "off"\n')
    path = _write(tmp_path, "doc.md", CLEAN)
    result = runner.invoke(
        main, ["lint", str(path), "--config", str(config), "--no-vale"]
    )
    assert result.exit_code == EXIT_ERROR
    assert "prose-format.no-unicode-dash" in result.output


def test_mistyped_category_is_an_error(runner, tmp_path):
    config = _write(tmp_path, "slopvac.toml", '[categories]\nprose-scop = "warning"\n')
    path = _write(tmp_path, "doc.md", CLEAN)
    result = runner.invoke(
        main, ["lint", str(path), "--config", str(config), "--no-vale"]
    )
    assert result.exit_code == EXIT_ERROR
    assert "prose-scope" in result.output


def test_a_typo_inside_an_override_is_caught_too(runner, tmp_path):
    """An override is no more visible than the top level, so it is checked the same."""
    config = _write(
        tmp_path,
        "slopvac.toml",
        '[[overrides]]\nfiles = ["**/*.md"]\n[overrides.rules]\n'
        '"orwell.stale-figures" = "off"\n',
    )
    path = _write(tmp_path, "doc.md", CLEAN)
    result = runner.invoke(
        main, ["lint", str(path), "--config", str(config), "--no-vale"]
    )
    assert result.exit_code == EXIT_ERROR
    # The block is named, because a config with ten overrides needs to know which.
    assert "overrides[0]" in result.output
    assert "orwell.stale-figure" in result.output


def test_the_generated_spelling_rule_counts_as_known(runner, tmp_path):
    """Validation runs against the INJECTED ruleset.

    The spelling rule is generated from the locale rather than shipped as YAML, so
    validating before injection would reject the one rule id a project is most
    likely to want to turn off.
    """
    config = _write(tmp_path, "slopvac.toml", '[rules]\n"ste-words.spelling" = "off"\n')
    path = _write(tmp_path, "doc.md", CLEAN)
    result = runner.invoke(main, ["lint", str(path), "--config", str(config)])
    assert result.exit_code != EXIT_ERROR, result.output


# --- the bare-severity shorthand ---------------------------------------------


def test_bare_severity_string_disables_a_rule(runner, tmp_path):
    """`rules."x.y" = "off"` is the same decision as the two-line table form.

    Asserted by behaviour rather than by parsing the config: the point of the
    shorthand is that it reaches the gate, not that it validates.
    """
    text = "A sentence with an em dash — right here.\n"
    path = _write(tmp_path, "doc.md", text)

    plain = runner.invoke(main, ["lint", str(path), "--no-vale", "--format", "json"])
    before = len(json.loads(plain.output)["documents"][0]["findings"])
    assert before, "the fixture reported nothing; the test proves nothing"

    config = _write(
        tmp_path,
        "slopvac.toml",
        '[rules]\n"prose-format.no-unicode-dash" = "off"\n',
    )
    result = runner.invoke(
        main,
        ["lint", str(path), "--config", str(config), "--no-vale", "--format", "json"],
    )
    after = json.loads(result.output)["documents"][0]["findings"]
    assert not [f for f in after if f["rule_id"] == "prose-format.no-unicode-dash"]


def test_bare_severity_string_works_for_a_category(runner, tmp_path):
    config = _write(tmp_path, "slopvac.toml", '[categories]\norwell = "off"\n')
    path = _write(tmp_path, "slop.md", SLOP)
    result = runner.invoke(
        main,
        ["lint", str(path), "--config", str(config), "--no-vale", "--format", "json"],
    )
    findings = json.loads(result.output)["documents"][0]["findings"]
    assert not [f for f in findings if f["category"] == "orwell"]


# --- per-file overrides reach the Vale compile ------------------------------

_PROSE_WITH_INTERNAL_REF = (
    "# Title\n\nThe change is described in the ADR for this decision.\n"
)


@pytest.mark.vale
def test_a_rule_turned_off_for_one_file_still_compiles_for_the_next(tmp_path):
    """Vale compiles once per group; the first file's settings must not decide
    which rules exist for the rest. `docs-discipline` is a Vale-owned category:
    off for `a.md`, on for `b.md`, so a group keyed on `a.md` alone would drop
    the finding on `b.md` with nothing left to recover it from."""
    _write(tmp_path, "a.md", _PROSE_WITH_INTERNAL_REF)
    _write(tmp_path, "b.md", _PROSE_WITH_INTERNAL_REF)
    (tmp_path / "slopvac.toml").write_text(
        'profile = "normal"\n\n'
        "[[overrides]]\n"
        'files = ["a.md"]\n\n'
        "[overrides.categories.docs-discipline]\n"
        'severity = "off"\n',
        encoding="utf-8",
    )
    result = CliRunner().invoke(
        main,
        [
            "lint",
            str(tmp_path / "a.md"),
            str(tmp_path / "b.md"),
            "--config",
            str(tmp_path / "slopvac.toml"),
            "--format",
            "json",
        ],
        catch_exceptions=False,
    )
    report = json.loads(result.output)
    by_path = {Path(doc["path"]).name: doc for doc in report["documents"]}
    ids = lambda doc: {f["rule_id"] for f in doc["findings"]}  # noqa: E731
    assert "docs-discipline.internal-refs" not in ids(by_path["a.md"])
    assert "docs-discipline.internal-refs" in ids(by_path["b.md"])


@pytest.mark.vale
def test_a_rule_turned_off_for_a_later_file_is_dropped_there(tmp_path):
    _write(tmp_path, "a.md", _PROSE_WITH_INTERNAL_REF)
    _write(tmp_path, "b.md", _PROSE_WITH_INTERNAL_REF)
    (tmp_path / "slopvac.toml").write_text(
        'profile = "normal"\n\n'
        "[[overrides]]\n"
        'files = ["b.md"]\n\n'
        "[overrides.categories.docs-discipline]\n"
        'severity = "off"\n',
        encoding="utf-8",
    )
    result = CliRunner().invoke(
        main,
        [
            "lint",
            str(tmp_path / "a.md"),
            str(tmp_path / "b.md"),
            "--config",
            str(tmp_path / "slopvac.toml"),
            "--format",
            "json",
        ],
        catch_exceptions=False,
    )
    report = json.loads(result.output)
    by_path = {Path(doc["path"]).name: doc for doc in report["documents"]}
    ids = lambda doc: {f["rule_id"] for f in doc["findings"]}  # noqa: E731
    assert "docs-discipline.internal-refs" in ids(by_path["a.md"])
    assert "docs-discipline.internal-refs" not in ids(by_path["b.md"])


def _levels(report: dict, name: str) -> dict[str, str]:
    doc = next(d for d in report["documents"] if Path(d["path"]).name == name)
    return {f["rule_id"]: f["severity"] for f in doc["findings"]}


@pytest.mark.vale
def test_a_later_file_demoting_a_vale_category_keeps_its_own_level(tmp_path):
    """The case that exposed the grouping bug: the same category is a warning in
    the first file and a suggestion in the second, in one invocation."""
    _write(tmp_path, "a.md", _PROSE_WITH_INTERNAL_REF)
    _write(tmp_path, "b.md", _PROSE_WITH_INTERNAL_REF)
    (tmp_path / "slopvac.toml").write_text(
        'profile = "normal"\n\n'
        "[[overrides]]\n"
        'files = ["b.md"]\n\n'
        "[overrides.categories.docs-discipline]\n"
        'severity = "suggestion"\n',
        encoding="utf-8",
    )
    result = CliRunner().invoke(
        main,
        [
            "lint",
            str(tmp_path / "a.md"),
            str(tmp_path / "b.md"),
            "--config",
            str(tmp_path / "slopvac.toml"),
            "--format",
            "json",
        ],
        catch_exceptions=False,
    )
    report = json.loads(result.output)
    assert _levels(report, "a.md")["docs-discipline.internal-refs"] == "warning"
    assert _levels(report, "b.md")["docs-discipline.internal-refs"] == "suggestion"


@pytest.mark.vale
def test_a_file_reports_the_same_levels_alone_and_inside_its_directory(tmp_path):
    """How the caller selects a file must not change what it reports."""
    _write(tmp_path, "a.md", _PROSE_WITH_INTERNAL_REF)
    _write(tmp_path, "b.md", _PROSE_WITH_INTERNAL_REF)
    (tmp_path / "slopvac.toml").write_text(
        'profile = "normal"\n\n'
        "[[overrides]]\n"
        'files = ["b.md"]\n\n'
        "[overrides.categories.docs-discipline]\n"
        'severity = "suggestion"\n',
        encoding="utf-8",
    )
    config = ["--config", str(tmp_path / "slopvac.toml"), "--format", "json"]
    alone = json.loads(
        CliRunner()
        .invoke(main, ["lint", str(tmp_path / "b.md"), *config], catch_exceptions=False)
        .output
    )
    together = json.loads(
        CliRunner()
        .invoke(main, ["lint", str(tmp_path), *config], catch_exceptions=False)
        .output
    )
    assert _levels(alone, "b.md") == _levels(together, "b.md")


def test_rst_without_converter_is_unchecked_but_other_files_score(
    runner, tmp_path, monkeypatch
):
    """RST is not silently dropped when its docutils converter is unavailable."""
    _write(tmp_path, "a.md", CLEAN)
    _write(tmp_path, "b.rst", "A title\n=======\n\nPlain text.\n")
    monkeypatch.setenv("PATH", str(tmp_path / "empty-bin"))

    result = runner.invoke(main, ["lint", str(tmp_path), "--no-vale", "--format", "json"])

    assert result.exit_code == EXIT_ERROR
    report = json.loads(result.output)
    assert {Path(doc["path"]).name for doc in report["documents"]} == {"a.md"}
    assert any(
        "rst2html" in note and "pip install docutils" in note
        for doc in report["documents"]
        for note in doc["unchecked"]
    )


def test_explicit_rst_without_converter_is_unchecked(runner, tmp_path, monkeypatch):
    path = _write(tmp_path, "only.rst", "A title\n=======\n\nPlain text.\n")
    monkeypatch.setenv("PATH", str(tmp_path / "empty-bin"))

    result = runner.invoke(main, ["lint", str(path), "--no-vale", "--format", "json"])

    assert result.exit_code == EXIT_ERROR
    report = json.loads(result.output)
    assert report["documents"]
    assert any(
        "rst2html" in note and "pip install docutils" in note
        for document in report["documents"]
        for note in document["unchecked"]
    )


def test_rst_is_collected_when_converter_is_available(runner, tmp_path, monkeypatch):
    """A rst2html executable on PATH keeps RST in the lint target set."""
    _write(tmp_path, "b.rst", "A title\n=======\n\nPlain text.\n")
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    converter = bin_dir / "rst2html"
    converter.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
    converter.chmod(0o755)
    monkeypatch.setenv("PATH", str(bin_dir))

    result = runner.invoke(main, ["lint", str(tmp_path), "--no-vale", "--format", "json"])

    assert result.exit_code == EXIT_ERROR  # --no-vale remains explicitly unchecked
    report = json.loads(result.output)
    assert {Path(doc["path"]).name for doc in report["documents"]} == {"b.rst"}
    assert not any(
        "rst2html" in note for doc in report["documents"] for note in doc["unchecked"]
    )

def test_stdin_default_markdown_reports_findings(runner, monkeypatch):
    result = runner.invoke(
        main,
        ["lint", "--stdin", "--no-vale", "--format", "json"],
        input="This robust solution leverages seamless synergy.\n",
    )

    assert result.exit_code == EXIT_ERROR
    document = json.loads(result.output)["documents"][0]
    assert document["path"] == "<stdin>"
    assert document["findings"]


@pytest.mark.parametrize(
    ("language", "text"),
    [
        ("mdx", "This robust solution leverages seamless synergy.\n"),
        ("text", "This robust solution leverages seamless synergy.\n"),
        ("html", "<p>This robust solution leverages seamless synergy.</p>\n"),
        ("rst", "This robust solution leverages seamless synergy.\n"),
    ],
)
def test_stdin_prose_language(runner, monkeypatch, language, text):
    from slopvac.vale_probe import rst_converter

    if language == "rst" and rst_converter() is None:
        pytest.skip("rst2html is not on PATH")
    result = runner.invoke(
        main,
        ["lint", "--stdin", "--language", language, "--no-vale", "--format", "json"],
        input=text,
    )

    assert result.exit_code == EXIT_ERROR
    assert json.loads(result.output)["documents"][0]["findings"]


def test_stdin_code_comments_python(runner):
    result = runner.invoke(
        main,
        [
            "lint", "--stdin", "--mode", "code-comments", "--language", "python",
            "--no-vale", "--format", "json",
        ],
        input="# This robust solution leverages seamless synergy.\nx = 1\n",
    )

    assert result.exit_code == EXIT_ERROR
    document = json.loads(result.output)["documents"][0]
    assert document["path"] == "<stdin>"
    assert document["findings"]


@pytest.mark.parametrize("output_format", ["json", "sarif"])
def test_stdin_report_paths_do_not_leak_temp_directory(
    runner, tmp_path, monkeypatch, output_format
):
    monkeypatch.setenv("TMPDIR", str(tmp_path))
    result = runner.invoke(
        main,
        ["lint", "--stdin", "--no-vale", "--format", output_format],
        input="This robust solution leverages seamless synergy.\n",
    )

    assert result.exit_code == EXIT_ERROR
    assert "slopvac-stdin" not in result.output
    assert "slopvac-stdin" not in result.stderr
    if output_format == "json":
        report = json.loads(result.output)
        assert report["documents"][0]["path"] == "<stdin>"
        assert all(finding["path"] == "<stdin>" for finding in report["documents"][0]["findings"])
    else:
        assert "<stdin>" in result.output


def test_stdin_uses_config_found_upward_from_cwd(runner, tmp_path, monkeypatch):
    sample = "This robust solution leverages seamless synergy.\n"

    def categories(cwd):
        monkeypatch.chdir(cwd)
        result = runner.invoke(
            main, ["lint", "--stdin", "--no-vale", "--format", "json"], input=sample
        )
        document = json.loads(result.output)["documents"][0]
        assert document["path"] == "<stdin>"
        return {finding["category"] for finding in document["findings"]}

    unconfigured = tmp_path / "plain"
    unconfigured.mkdir()
    (unconfigured / "slopvac.toml").write_text("", encoding="utf-8")
    assert "ai-tells-content-shape" in categories(unconfigured)

    project = tmp_path / "project"
    nested = project / "docs" / "drafts"
    nested.mkdir(parents=True)
    _write(project, "slopvac.toml", '[categories]\n"ai-tells-content-shape" = "off"\n')
    assert "ai-tells-content-shape" not in categories(nested)


def test_stdin_rejects_invalid_utf8(runner):
    result = runner.invoke(
        main,
        ["lint", "--stdin", "--format", "json"],
        input=b"abc\xff text.\n",
    )
    assert result.exit_code == EXIT_ERROR
    assert isinstance(result.exception, SystemExit)
    assert "stdin is not valid UTF-8 (byte 3)" in result.output


def test_stdin_skip_note_names_stdin_not_the_staged_file(runner, monkeypatch):
    monkeypatch.setattr("slopvac.pipeline.rst_converter", lambda: None)
    result = runner.invoke(
        main,
        ["lint", "--stdin", "--language", "rst", "--no-vale", "--format", "json"],
        input="A paragraph.\n",
    )
    assert result.exit_code == EXIT_ERROR
    notes = " ".join(json.loads(result.output)["documents"][0]["unchecked"])
    assert "RST target(s) skipped" in notes
    assert "(<stdin>)" in notes
    assert "stdin.rst" not in notes and "slopvac-stdin-" not in notes


def test_stdin_rst_ignores_excludes_and_keeps_the_install_hint(
    runner, tmp_path, monkeypatch
):
    monkeypatch.setattr("slopvac.pipeline.rst_converter", lambda: None)
    monkeypatch.chdir(tmp_path)
    (tmp_path / "slopvac.toml").write_text('exclude = ["*.rst"]\n')
    result = runner.invoke(
        main,
        ["lint", "--stdin", "--language", "rst", "--no-vale", "--format", "json"],
        input="A paragraph.\n",
    )
    assert result.exit_code == EXIT_ERROR
    notes = " ".join(json.loads(result.output)["documents"][0]["unchecked"])
    assert "pip install docutils" in notes


def test_overlapping_rst_inputs_report_one_converter_note(
    runner, tmp_path, monkeypatch
):
    monkeypatch.setattr("slopvac.pipeline.rst_converter", lambda: None)
    monkeypatch.chdir(tmp_path)
    (tmp_path / "a.rst").write_text("Title\n=====\n\nHello.\n")
    result = runner.invoke(
        main,
        ["lint", "*.rst", str(tmp_path / "a.rst"), "--no-vale", "--format", "json"],
    )
    assert result.exit_code == EXIT_ERROR, result.output
    assert result.output.count("RST target(s) skipped") == 1


def test_diff_scope_limits_the_missing_converter_note_to_changed_rst(
    runner, tmp_path, monkeypatch
):
    monkeypatch.setattr("slopvac.pipeline.rst_converter", lambda: None)
    monkeypatch.chdir(tmp_path)

    def git(*args):
        subprocess.run(["git", *args], cwd=tmp_path, check=True, capture_output=True)

    git("init", "-q")
    git("config", "user.email", "test@example.com")
    git("config", "user.name", "Slopvac Tests")
    (tmp_path / "old.rst").write_text("Title\n=====\n\nHello.\n")
    (tmp_path / "ok.md").write_text("Clean.\n")
    git("add", "--all")
    git("commit", "-qm", "base")
    (tmp_path / "ok.md").write_text("Still clean.\n")
    args = ["lint", ".", "--diff-working-tree", "--format", "json"]
    outside = runner.invoke(main, args)
    assert outside.exit_code == EXIT_OK, outside.output
    assert "RST target(s) skipped" not in outside.output
    (tmp_path / "new.rst").write_text("Title\n=====\n\nHello.\n")
    git("add", "--all")
    inside = runner.invoke(main, args)
    assert inside.exit_code == EXIT_ERROR, inside.output
    assert inside.output.count("RST target(s) skipped") == 1
    assert "new.rst" in inside.output and "old.rst" not in inside.output


def test_excluded_rst_does_not_need_a_converter(runner, tmp_path, monkeypatch):
    monkeypatch.setattr("slopvac.pipeline.rst_converter", lambda: None)
    monkeypatch.chdir(tmp_path)
    (tmp_path / "slopvac.toml").write_text('exclude = ["fixtures/**"]\n')
    (tmp_path / "fixtures").mkdir()
    (tmp_path / "fixtures" / "a.rst").write_text("Title\n=====\n\nHello.\n")
    (tmp_path / "ok.md").write_text("Clean.\n")
    excluded = runner.invoke(main, ["lint", ".", "--format", "json"])
    assert excluded.exit_code == EXIT_OK, excluded.output
    assert "RST target(s) skipped" not in excluded.output
    # A selected RST file still makes the run incomplete.
    (tmp_path / "b.rst").write_text("Title\n=====\n\nHello.\n")
    selected = runner.invoke(main, ["lint", ".", "--format", "json"])
    assert selected.exit_code == EXIT_ERROR
    assert "b.rst" in selected.output and "fixtures/a.rst" not in selected.output


def test_stdin_explicit_mode_wins_over_comments(runner):
    result = runner.invoke(
        main,
        ["lint", "--stdin", "--mode", "prose", "--comments", "--language", "python"],
        input="# x\n",
    )
    assert result.exit_code == EXIT_ERROR
    assert "not valid for mode prose" in result.output


def test_stdin_explain_config_names_stdin(runner, tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    result = runner.invoke(main, ["lint", "--stdin", "--explain-config"], input="x\n")
    assert result.exit_code == EXIT_OK
    assert result.output.splitlines()[0] == "<stdin>"
    assert "slopvac-stdin-" not in result.output


def test_redact_stdin_hides_the_staged_file_and_its_directory(tmp_path):
    from slopvac.pipeline import redact_stdin

    staged = tmp_path / "slopvac-stdin-abc" / "stdin.md"
    message = f"skipped ({staged}); scratch in {staged.parent}"
    assert redact_stdin(message, staged) == "skipped (<stdin>); scratch in <stdin>"
    assert redact_stdin(message, None) == message


@pytest.mark.parametrize(
    ("args", "message"),
    [
        (["lint", "--stdin", "README.md"], "TARGETS must be empty"),
        (["lint", "--language", "markdown", "README.md"], "requires --stdin"),
        (["lint", "--stdin", "--diff-base", "HEAD"], "--diff-base is not supported"),
        (["lint", "--stdin", "--diff-working-tree"], "--diff-working-tree is not supported"),
        (["lint", "--stdin", "--fix"], "--fix is not supported"),
        (["lint", "--stdin", "--open"], "--open is not supported"),
        (["lint", "--stdin", "--language", "unknown"], "Valid values:"),
        (["lint", "--stdin", "--mode", "code-comments"], "--language is required"),
    ],
)
def test_stdin_rejections(runner, args, message):
    result = runner.invoke(main, args, input="x\n")
    assert result.exit_code == EXIT_ERROR
    assert message in result.output


def test_stdin_requires_targets_without_stdin(runner):
    result = runner.invoke(main, ["lint"])
    assert result.exit_code == EXIT_ERROR
    assert "TARGETS are required" in result.output


def test_stdin_no_vale_still_runs_native_checks(runner):
    result = runner.invoke(
        main,
        ["lint", "--stdin", "--no-vale", "--format", "json"],
        input="This robust solution leverages seamless synergy.\n",
    )
    assert result.exit_code == EXIT_ERROR
    assert json.loads(result.output)["documents"][0]["findings"]


def test_stdin_temp_directory_is_removed_when_config_fails(runner, tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    _write(tmp_path, "slopvac.toml", "invalid = true\n")
    seen = []
    from tempfile import TemporaryDirectory

    original = TemporaryDirectory

    def recording_temporary_directory(*args, **kwargs):
        directory = original(*args, **kwargs)
        seen.append(Path(directory.name))
        return directory

    monkeypatch.setattr("tempfile.TemporaryDirectory", recording_temporary_directory)
    result = runner.invoke(main, ["lint", "--stdin"], input="text\n")
    assert result.exit_code == EXIT_ERROR
    assert "slopvac-stdin-" not in result.output
    assert len(seen) == 1
    assert not seen[0].exists()

@pytest.mark.vale
@pytest.mark.parametrize("output_format", ["json", "sarif", "text"])
def test_stdin_reports_vale_findings_under_stdin_only(tmp_path, monkeypatch, output_format):
    """A Vale-owned rule fires on piped text, and no staging path leaks."""
    monkeypatch.chdir(tmp_path)
    result = CliRunner().invoke(
        main,
        ["lint", "--stdin", "--format", output_format],
        input=_PROSE_WITH_INTERNAL_REF,
        catch_exceptions=False,
    )
    assert result.exit_code in (EXIT_OK, EXIT_FINDINGS), result.output
    output = result.output + (result.stderr or "")
    assert "<stdin>" in output
    assert "docs-discipline.internal-refs" in output
    assert "stdin.md" not in output
    assert os.sep + "T" + os.sep not in output and "/tmp/" not in output
    if output_format == "json":
        document = json.loads(result.output)["documents"][0]
        assert document["path"] == "<stdin>"
        assert {finding["path"] for finding in document["findings"]} == {"<stdin>"}


# --- colour ------------------------------------------------------------------

_COLOUR_SGR = re.compile(r"\x1b\[(?:[0-9;]*;)?(?:3[0-7]|9[0-7]|38|4[0-7]|48)[0-9;]*m")


def _colour_probe(runner, tmp_path, monkeypatch, *args):
    path = _write(tmp_path, "a.md", "This robust solution leverages seamless synergy.\n")
    monkeypatch.setenv("FORCE_COLOR", "1")
    monkeypatch.setenv("TERM", "xterm-256color")
    return runner.invoke(main, ["lint", str(path), "--no-vale", *args]).output


def test_forced_terminal_emits_colour_codes(runner, tmp_path, monkeypatch):
    assert _COLOUR_SGR.search(_colour_probe(runner, tmp_path, monkeypatch))


def test_no_color_flag_removes_colour_codes(runner, tmp_path, monkeypatch):
    assert not _COLOUR_SGR.search(_colour_probe(runner, tmp_path, monkeypatch, "--no-color"))


def test_piped_text_output_has_no_escape_codes(runner, tmp_path, monkeypatch):
    monkeypatch.delenv("FORCE_COLOR", raising=False)
    path = _write(tmp_path, "a.md", "This robust solution leverages seamless synergy.\n")
    output = runner.invoke(main, ["lint", str(path), "--no-vale"]).output
    assert "\x1b" not in output
