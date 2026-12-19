"""The no-hand-json allow list is closed, matches what the rule finds and can only shrink.

Tests that run the rule need ast-grep. The Rust static job in CI has it and sets
REQUIRE_AST_GREP=1, so there a missing binary fails the test instead of skipping it.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections import Counter
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts" / "ci"))

import check_no_hand_json as gate  # noqa: E402

TEMP = "TEMPORARY(slopvac-8l4.12.88)"
REAL = (ROOT / gate.RULE).read_text()
GLOBS = [
    '  - "**/tests/**" # exempt glob',
    '  - "**/benches/**" # exempt glob',
    '  - "**/examples/**" # exempt glob',
    '  - "**/tests.rs" # exempt glob',
]


@pytest.fixture
def ast_grep() -> None:
    if shutil.which("ast-grep") is None:
        if os.environ.get("REQUIRE_AST_GREP"):
            pytest.fail("ast-grep is not on PATH but REQUIRE_AST_GREP is set")
        pytest.skip("ast-grep is not on PATH")


def rule_text(
    entries: list[str], totals: dict[str, int], extra: list[str] | None = None
) -> str:
    """The real rule with its ignore list and total lines replaced."""
    head, _, tail = REAL.partition("ignores:\n")
    head = "\n".join(ln for ln in head.splitlines() if not ln.startswith("# total "))
    rule = tail[tail.index("\nrule:\n") + 1 :]
    lines = [f"# total {category} {count}" for category, count in totals.items()]
    ignores = [*GLOBS, *entries, *(extra or [])]
    return "\n".join([head, *lines, "ignores:", *ignores, rule])


def entry(category: str, count: int, path: str = "crates/a/src/lib.rs") -> str:
    return f"  - {path} # allow {category} {count}"


def scratch(tmp_path: Path, text: str, source: str) -> Path:
    (tmp_path / "ast-grep" / "rules").mkdir(parents=True)
    (tmp_path / gate.RULE).write_text(text)
    src = tmp_path / "crates" / "a" / "src"
    src.mkdir(parents=True)
    (src / "lib.rs").write_bytes(source.encode())
    return tmp_path


def pin_it(root: Path) -> None:
    """Pin the sanctioned directives of a scratch checkout, as `--print-pin` would."""
    (root / gate.PIN).write_text(gate.pin_text(root))


def git(root: Path, *args: str) -> None:
    subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args],
        cwd=root,
        check=True,
        capture_output=True,
    )


def committed(tmp_path: Path, text: str, source: str) -> Path:
    root = scratch(tmp_path, text, source)
    git(root, "init", "-q")
    git(root, "add", ".")
    git(root, "commit", "-q", "-m", "base", "--no-gpg-sign")
    return root


ONE = "fn f() { json!(1); }\n"
TWO = "fn f() { json!(1); json!(2); }\n"
BASE_TEXT = rule_text([entry(TEMP, 1)], {TEMP: 1})


# --- the file as written in the repository -------------------------------------------------


def test_the_repository_list_is_well_formed() -> None:
    assert gate.parse(REAL).errors == []


def test_the_repository_allow_list_matches_the_rule(ast_grep: None) -> None:
    assert gate.check(ROOT) == []


# --- strict parsing (no ast-grep needed) ----------------------------------------------------


@pytest.mark.parametrize(
    ("extra", "totals", "expected"),
    [
        pytest.param(
            ["  - crates/a/src/lib.rs"], {}, "needs '# allow", id="unannotated-ignore"
        ),
        pytest.param(
            ["  - crates/a/src/lib.rs # nothing to see"],
            {},
            "needs '# allow",
            id="odd-note",
        ),
        pytest.param(
            ["  - crates/a/src/lib.rs # allow misc 1"],
            {"misc": 1},
            "unknown category",
            id="unknown-category",
        ),
        pytest.param(
            ["  - crates/a/src/lib.rs # allow TEMPORARY 1"],
            {"TEMPORARY": 1},
            "unknown category",
            id="temporary-without-bead",
        ),
        pytest.param(
            ["  - crates/a/src/lib.rs # allow digest-input 1"],
            {"digest-input": 1},
            None,
            id="valid-entry",
        ),
    ],
)
def test_parse_rejects_an_ignore_without_a_valid_annotation(
    extra: list[str], totals: dict[str, int], expected: str | None
) -> None:
    errors = gate.parse(rule_text([], totals, extra)).errors
    if expected is None:
        assert errors == []
    else:
        assert any(expected in error for error in errors)


def test_parse_rejects_a_duplicate_total() -> None:
    text = rule_text([entry("digest-input", 1)], {"digest-input": 1}).replace(
        "ignores:", "# total digest-input 1\nignores:"
    )
    assert any("duplicate total" in e for e in gate.parse(text).errors)


def test_parse_rejects_a_malformed_total() -> None:
    text = rule_text([], {}).replace("ignores:", "# total digest-input many\nignores:")
    assert any("malformed total" in e for e in gate.parse(text).errors)


def test_file_problems_report_a_missing_total_and_a_wrong_sum() -> None:
    rule = gate.parse(
        rule_text(
            [entry("digest-input", 2), entry(TEMP, 1, "crates/b/src/lib.rs")],
            {"digest-input": 3},
        )
    )
    errors = gate.file_problems(
        rule, Counter({"crates/a/src/lib.rs": 2, "crates/b/src/lib.rs": 1})
    )
    assert errors == [
        "total TEMPORARY(slopvac-8l4.12.88): declared None, entries sum to 1",
        "total digest-input: declared 3, entries sum to 2",
    ]


def test_a_glob_outside_the_fixed_set_is_rejected() -> None:
    rule = gate.parse(rule_text([], {}, ['  - "crates/**" # exempt glob']))
    assert any(
        "not one of the fixed test globs" in e
        for e in gate.file_problems(rule, Counter())
    )


@pytest.mark.parametrize(
    ("parent", "declared"),
    [
        pytest.param("#[cfg(test)]\nmod tests;\n", True, id="cfg-test"),
        pytest.param(
            "#[cfg(test)]\n// note\n#[allow(x)]\n/* note */\nmod tests;\n",
            True,
            id="comments-between",
        ),
        pytest.param("#[cfg(all(unix, test))]\npub mod tests;\n", True, id="all-test"),
        pytest.param("mod tests;\n", False, id="no-attribute"),
        pytest.param("// #[cfg(test)]\nmod tests;\n", False, id="line-comment-attribute"),
        pytest.param(
            "/* #[cfg(test)] */\nmod tests;\n", False, id="block-comment-attribute"
        ),
        pytest.param(
            "/*\n#[cfg(test)]\n*/\nmod tests;\n", False, id="multiline-block-comment"
        ),
        pytest.param("#[cfg(not(test))]\nmod tests;\n", False, id="not-test"),
        pytest.param(
            "#[cfg(any(test, unix))]\nmod tests;\n", False, id="any-test-or-unix"
        ),
        pytest.param(
            '#[cfg_attr(feature = "x", cfg(test))]\nmod tests;\n', False, id="cfg-attr"
        ),
        pytest.param(
            "#[cfg(test)]\nmod other;\nmod tests;\n",
            False,
            id="attribute-on-another-module",
        ),
        pytest.param("#[cfg(test)]\nmod tests { fn f() {} }\n", False, id="inline-body"),
    ],
)
def test_an_exempt_test_module_must_be_declared_under_cfg_test(
    ast_grep: None, tmp_path: Path, parent: str, declared: bool
) -> None:
    src = tmp_path / "crates" / "a" / "src"
    src.mkdir(parents=True)
    (src / "lib.rs").write_text(parent)
    assert gate.declares_test_module(tmp_path, "crates/a/src/tests.rs") is declared


def test_a_tests_rs_file_must_be_a_cfg_test_module(
    ast_grep: None, tmp_path: Path
) -> None:
    src = tmp_path / "crates" / "a" / "src"
    src.mkdir(parents=True)
    (src / "lib.rs").write_text("mod tests;\n")
    (src / "tests.rs").write_text("fn f() {}\n")
    rule = gate.parse(rule_text([], {}))
    assert any("tests.rs" in e for e in gate.exempt_problems(tmp_path, rule))


@pytest.mark.parametrize(
    ("source", "flagged"),
    [
        pytest.param('#[path = "tests.rs"]\nmod elsewhere;\n', True, id="path-attribute"),
        pytest.param(
            '#[path = "../src/tests.rs"]\nmod t;\n', True, id="path-in-another-dir"
        ),
        pytest.param(
            '#[cfg_attr(not(test), path = "tests.rs")]\nmod t;\n', True, id="cfg-attr"
        ),
        pytest.param(
            '/* note */ #[/* c */ path /* c */ = "tests.rs"]\nmod t;\n',
            True,
            id="comments-inside-attribute",
        ),
        pytest.param(
            '#[path = "tests.rs"]\nmod t { fn f() {} }\n', True, id="inline-body"
        ),
        pytest.param('// #[path = "tests.rs"]\nmod t;\n', True, id="commented-out"),
        pytest.param('const NAME: &str = "tests.rs";\n', True, id="plain-string"),
        pytest.param('#[path = r"tests.rs"]\nmod t;\n', True, id="raw-literal"),
        pytest.param('#[path = "other.rs"]\nmod t;\n', False, id="another-file"),
        pytest.param('#[path = "my_tests.rs"]\nmod t;\n', False, id="longer-name"),
    ],
)
def test_any_quoted_mention_of_an_exempt_tests_rs_is_refused(
    ast_grep: None, tmp_path: Path, source: str, flagged: bool
) -> None:
    src = tmp_path / "crates" / "a" / "src"
    src.mkdir(parents=True)
    (src / "lib.rs").write_text("#[cfg(test)]\nmod tests;\n")
    (src / "other.rs").write_text(source)
    (src / "tests.rs").write_text("fn f() {}\n")
    rule = gate.parse(rule_text([], {}))
    errors = gate.exempt_problems(tmp_path, rule)
    refused = [e for e in errors if "mentions" in e]
    assert bool(refused) is flagged
    if flagged:
        assert "crates/a/src/tests.rs" in refused[0] and "other.rs" in refused[0]
    assert not any("parent does not" in e for e in errors)


def test_a_loader_in_a_hidden_directory_is_refused(
    ast_grep: None, tmp_path: Path
) -> None:
    src = tmp_path / "crates" / "a" / "src"
    (src / ".hidden").mkdir(parents=True)
    (src / "lib.rs").write_text("#[cfg(test)]\nmod tests;\n")
    (src / "tests.rs").write_text("fn f() {}\n")
    (src / ".hidden" / "loader.rs").write_text('#[path = "../tests.rs"]\nmod t;\n')
    rule = gate.parse(rule_text([], {}))
    assert any(".hidden/loader.rs" in e for e in gate.exempt_problems(tmp_path, rule))


def test_a_comment_before_path_cannot_hide_a_load(ast_grep: None, tmp_path: Path) -> None:
    src = tmp_path / "crates" / "a" / "src"
    src.mkdir(parents=True)
    (src / "lib.rs").write_text("#[cfg(test)]\nmod tests;\n")
    (src / "tests.rs").write_text("fn f() {}\n")
    (src / "x.rs").write_text('#[/* c */ path /* c */ = "tests.rs"]\nmod t;\n')
    rule = gate.parse(rule_text([], {}))
    assert any("x.rs" in e for e in gate.exempt_problems(tmp_path, rule))


def test_a_nested_comment_cannot_cause_a_false_reading(
    ast_grep: None, tmp_path: Path
) -> None:
    src = tmp_path / "crates" / "a" / "src"
    src.mkdir(parents=True)
    (src / "lib.rs").write_text("#[cfg(test)]\nmod tests;\n")
    (src / "tests.rs").write_text("fn f() {}\n")
    (src / "x.rs").write_text("/* a /* path */ b */\nmod t;\n")
    rule = gate.parse(rule_text([], {}))
    assert gate.exempt_problems(tmp_path, rule) == []


def test_the_same_basename_in_another_crate_is_refused_not_ignored(
    ast_grep: None, tmp_path: Path
) -> None:
    for crate in ("a", "b"):
        src = tmp_path / "crates" / crate / "src"
        src.mkdir(parents=True)
        (src / "lib.rs").write_text(
            '#[cfg(test)]\n#[path = "patterns.rs"]\nmod patterns;\n'
            if crate == "a"
            else '#[path = "patterns.rs"]\nmod patterns;\n'
        )
        (src / "patterns.rs").write_text("fn f() {}\n")
    rule = gate.parse(
        rule_text([], {}, ["  - crates/a/src/patterns.rs # exempt test-module"])
    )
    errors = gate.exempt_problems(tmp_path, rule)
    assert any("crates/b/src/lib.rs:1" in e for e in errors)
    assert not any("crates/a/src/lib.rs" in e for e in errors)


def test_the_declaring_line_alone_passes(ast_grep: None, tmp_path: Path) -> None:
    src = tmp_path / "crates" / "a" / "src"
    src.mkdir(parents=True)
    (src / "lib.rs").write_text('#[cfg(test)]\n#[path = "fixtures.rs"]\nmod fixtures;\n')
    (src / "fixtures.rs").write_text("fn f() {}\n")
    rule = gate.parse(
        rule_text([], {}, ["  - crates/a/src/fixtures.rs # exempt test-module"])
    )
    assert gate.exempt_problems(tmp_path, rule) == []


def test_a_second_path_load_of_an_exempt_test_module_is_refused(
    ast_grep: None, tmp_path: Path
) -> None:
    src = tmp_path / "crates" / "a" / "src"
    src.mkdir(parents=True)
    (src / "lib.rs").write_text(
        '#[cfg(test)]\n#[path = "fixtures.rs"]\nmod fixtures;\n'
        '#[path = "fixtures.rs"]\nmod again;\n'
    )
    (src / "fixtures.rs").write_text("fn f() {}\n")
    rule = gate.parse(
        rule_text([], {}, ["  - crates/a/src/fixtures.rs # exempt test-module"])
    )
    errors = gate.exempt_problems(tmp_path, rule)
    assert any("lib.rs:4" in e and "rename the test module" in e for e in errors)


def test_the_real_migrate_path_declarations_pass(ast_grep: None) -> None:
    declared = [
        line
        for source in (ROOT / "crates" / "slopvac-migrate" / "src").glob("*.rs")
        for line in source.read_text().splitlines()
        if re.fullmatch(r'#\[path = "[a-z]+_tests\.rs"\]', line)
    ]
    assert len(declared) == 3
    assert [
        e for e in gate.exempt_problems(ROOT, gate.parse(REAL)) if "migrate" in e
    ] == []
    assert gate.check(ROOT) == []


# --- growth against a base (no ast-grep needed) ---------------------------------------------


def growth_errors(base: str, head: str, label: bool = False) -> list[str]:
    return gate.growth_problems(gate.parse(base), gate.parse(head), label)


def test_raising_a_pin_and_its_total_is_growth() -> None:
    base = rule_text([entry("digest-input", 1)], {"digest-input": 1})
    head = rule_text([entry("digest-input", 2)], {"digest-input": 2})
    errors = growth_errors(base, head)
    assert len(errors) == 2
    assert "count raised 1 -> 2" in errors[0]
    assert "total digest-input: raised 1 -> 2" in errors[1]


def test_a_new_file_entry_is_growth() -> None:
    base = rule_text([entry("digest-input", 1)], {"digest-input": 1})
    head = rule_text(
        [entry("digest-input", 1), entry("digest-input", 1, "crates/b/src/lib.rs")],
        {"digest-input": 2},
    )
    assert any(
        "crates/b/src/lib.rs: new digest-input entry" in e
        for e in growth_errors(base, head)
    )


def test_a_new_exempt_module_is_growth() -> None:
    base = rule_text([], {})
    head = rule_text([], {}, ["  - crates/a/src/x.rs # exempt test-module"])
    assert any("new exempt test module" in e for e in growth_errors(base, head))


def test_moving_a_file_from_temporary_to_permanent_is_growth() -> None:
    base = rule_text([entry(TEMP, 1)], {TEMP: 1})
    head = rule_text([entry("digest-input", 1)], {"digest-input": 1})
    assert any("category" in e for e in growth_errors(base, head))


def test_permanent_growth_passes_with_the_label() -> None:
    base = rule_text([entry("digest-input", 1)], {"digest-input": 1})
    head = rule_text([entry("digest-input", 2)], {"digest-input": 2})
    assert growth_errors(base, head, label=True) == []


@pytest.mark.parametrize("label", [False, True])
def test_temporary_growth_never_passes(label: bool) -> None:
    head = rule_text([entry(TEMP, 2)], {TEMP: 2})
    errors = growth_errors(BASE_TEXT, head, label)
    assert errors
    assert all(e.startswith("TEMPORARY growth is never allowed") for e in errors)


@pytest.mark.parametrize("label", [False, True])
def test_a_new_temporary_entry_never_passes(label: bool) -> None:
    head = rule_text([entry(TEMP, 1), entry(TEMP, 1, "crates/b/src/lib.rs")], {TEMP: 2})
    assert growth_errors(BASE_TEXT, head, label)


def test_shrinking_passes() -> None:
    head = rule_text([], {})
    assert growth_errors(BASE_TEXT, head) == []


@pytest.mark.parametrize(
    ("labels", "expected"),
    [
        ('["no-hand-json-growth", "ci"]', True),
        ('["ci"]', False),
        ("[]", False),
        ("not json", False),
        ('{"name": "no-hand-json-growth"}', False),
        (None, False),
    ],
)
def test_the_label_is_read_from_a_json_list_of_names(
    labels: str | None, expected: bool
) -> None:
    assert gate.has_label(labels) is expected


# --- the checker boundary, with the rule running (needs ast-grep) -----------------------------


@pytest.mark.parametrize(
    ("pinned", "source", "needle"),
    [
        pytest.param(2, TWO, None, id="in-step"),
        pytest.param(2, ONE, "pinned 2 but the rule finds 1", id="one-site-removed"),
        pytest.param(1, TWO, "pinned 1 but the rule finds 2", id="site-added"),
        pytest.param(
            1, "fn f() {}\n", "no finding left, delete the entry", id="all-removed"
        ),
    ],
)
def test_the_pinned_count_must_equal_the_findings(
    ast_grep: None, tmp_path: Path, pinned: int, source: str, needle: str | None
) -> None:
    text = rule_text([entry("digest-input", pinned)], {"digest-input": pinned})
    errors = gate.check(scratch(tmp_path, text, source))
    if needle is None:
        assert errors == []
    else:
        assert len(errors) == 1
        assert needle in errors[0]


def test_a_total_that_differs_from_its_entries_fails(
    ast_grep: None, tmp_path: Path
) -> None:
    root = scratch(
        tmp_path, rule_text([entry("digest-input", 1)], {"digest-input": 2}), ONE
    )
    assert gate.check(root) == ["total digest-input: declared 2, entries sum to 1"]


def test_raised_pin_with_a_new_match_fails_against_the_base(
    ast_grep: None, tmp_path: Path
) -> None:
    root = committed(
        tmp_path, rule_text([entry("digest-input", 1)], {"digest-input": 1}), ONE
    )
    (root / gate.RULE).write_text(
        rule_text([entry("digest-input", 2)], {"digest-input": 2})
    )
    (root / "crates/a/src/lib.rs").write_text(TWO)
    errors = gate.check(root, base="HEAD")
    assert any("count raised 1 -> 2" in e for e in errors)
    assert gate.check(root, base="HEAD", labels='["no-hand-json-growth"]') == []


def merge_checkout(tmp_path: Path) -> Path:
    """Build the pull_request merge checkout: the PR merged into a base that renamed a path.

    Tag ``old-base`` is the commit the event records as the PR base; it is stale after the
    rename. HEAD is the merge commit, whose first parent is the base tip.
    """
    root = committed(
        tmp_path, rule_text([entry("digest-input", 1)], {"digest-input": 1}), ONE
    )
    git(root, "tag", "old-base")
    git(root, "checkout", "-q", "-b", "pr")
    (root / "README.md").write_text("pr\n")
    git(root, "add", ".")
    git(root, "commit", "-q", "-m", "pr", "--no-gpg-sign")
    git(root, "checkout", "-q", "-")
    renamed = "crates/b/src/lib.rs"
    (root / "crates/b/src").mkdir(parents=True)
    git(root, "mv", "crates/a/src/lib.rs", renamed)
    (root / gate.RULE).write_text(
        rule_text([entry("digest-input", 1, renamed)], {"digest-input": 1})
    )
    git(root, "add", ".")
    git(root, "commit", "-q", "-m", "rename", "--no-gpg-sign")
    git(root, "merge", "-q", "--no-ff", "-m", "merge", "--no-gpg-sign", "pr")
    return root


def test_a_rename_on_the_base_side_passes_with_the_merge_parent_base(
    ast_grep: None, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    """The entry point reads the base from the merge checkout, so a stale event base is moot."""
    root = merge_checkout(tmp_path)
    assert gate.main(["check", str(root), "--base-from-merge", "--labels", "[]"]) == 0
    # The old selection, the event's base commit, reads the renamed entry as growth.
    assert gate.main(["check", str(root), "--base", "old-base", "--labels", "[]"]) == 1
    assert "new digest-input entry" in capsys.readouterr().err


def test_the_merge_parent_base_fails_closed_without_a_merge_commit(
    ast_grep: None, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    root = committed(
        tmp_path, rule_text([entry("digest-input", 1)], {"digest-input": 1}), ONE
    )
    assert gate.main(["check", str(root), "--base-from-merge"]) == 2
    assert "needs HEAD to be a merge commit" in capsys.readouterr().err


def test_the_workflow_step_takes_the_base_from_the_merge_checkout() -> None:
    workflow = yaml.safe_load((ROOT / ".github/workflows/test.yml").read_text())
    steps = [s for job in workflow["jobs"].values() for s in job.get("steps", [])]
    (step,) = [s for s in steps if s.get("name") == "No-hand-json allow list"]
    assert "--base-from-merge" in step["run"]
    assert "pull_request.base.sha" not in json.dumps(step)


def test_a_new_file_entry_fails_against_the_base(ast_grep: None, tmp_path: Path) -> None:
    root = committed(tmp_path, rule_text([], {}), "fn f() {}\n")
    (root / gate.RULE).write_text(
        rule_text([entry("digest-input", 1)], {"digest-input": 1})
    )
    (root / "crates/a/src/lib.rs").write_text(ONE)
    assert any("new digest-input entry" in e for e in gate.check(root, base="HEAD"))


def test_a_raised_temporary_count_fails_even_with_the_label(
    ast_grep: None, tmp_path: Path
) -> None:
    root = committed(tmp_path, BASE_TEXT, ONE)
    (root / gate.RULE).write_text(rule_text([entry(TEMP, 2)], {TEMP: 2}))
    (root / "crates/a/src/lib.rs").write_text(TWO)
    errors = gate.check(root, base="HEAD", labels='["no-hand-json-growth"]')
    assert errors
    assert all("TEMPORARY growth is never allowed" in e for e in errors)


def test_an_unannotated_ignore_fails_the_check(ast_grep: None, tmp_path: Path) -> None:
    root = scratch(tmp_path, rule_text([], {}, ["  - crates/a/src/lib.rs"]), ONE)
    assert any("needs '# allow" in e for e in gate.check(root))


def test_a_base_without_the_rule_has_nothing_to_compare(
    ast_grep: None, tmp_path: Path
) -> None:
    root = scratch(
        tmp_path, rule_text([entry("digest-input", 1)], {"digest-input": 1}), ONE
    )
    git(root, "init", "-q")
    (root / "README.md").write_text("x\n")
    git(root, "add", "README.md")
    git(root, "commit", "-q", "-m", "base", "--no-gpg-sign")
    assert gate.check(root, base="HEAD") == []


def test_an_unknown_base_is_an_error_not_a_pass(ast_grep: None, tmp_path: Path) -> None:
    root = committed(tmp_path, rule_text([], {}), "fn f() {}\n")
    with pytest.raises(RuntimeError, match="not a commit"):
        gate.check(root, base="0" * 40)


def test_merge_group_mode_skips_growth_but_keeps_the_file_checks(
    ast_grep: None, tmp_path: Path
) -> None:
    root = committed(
        tmp_path, rule_text([entry("digest-input", 1)], {"digest-input": 1}), ONE
    )
    (root / gate.RULE).write_text(
        rule_text([entry("digest-input", 2)], {"digest-input": 2})
    )
    (root / "crates/a/src/lib.rs").write_text(TWO)
    assert gate.check(root, base="HEAD")  # the pull request run sees the growth
    assert gate.check(root) == []  # no base: the queue skips only the growth comparison
    (root / gate.RULE).write_text(
        rule_text([entry("digest-input", 2)], {"digest-input": 3})
    )
    assert gate.check(root) == ["total digest-input: declared 3, entries sum to 2"]


def test_the_command_line_reads_the_labels_it_is_given(
    ast_grep: None, tmp_path: Path
) -> None:
    root = committed(
        tmp_path, rule_text([entry("digest-input", 1)], {"digest-input": 1}), ONE
    )
    (root / gate.RULE).write_text(
        rule_text([entry("digest-input", 2)], {"digest-input": 2})
    )
    (root / "crates/a/src/lib.rs").write_text(TWO)
    script = ROOT / "scripts" / "ci" / "check_no_hand_json.py"

    def run(*extra: str) -> int:
        return subprocess.run(
            [sys.executable, str(script), str(root), "--base", "HEAD", *extra],
            capture_output=True,
            check=False,
        ).returncode

    assert run() == 1
    assert run("--labels", json.dumps(["no-hand-json-growth"])) == 0
    assert run("--labels", json.dumps(["other"])) == 1


# --- the cfg(test) regex of the rule ---------------------------------------------------------


def predicates(depth: int) -> list[tuple]:
    """Every cfg predicate over three atoms with all/any/not of one or two arguments."""
    atoms: list[tuple] = [("atom", "test"), ("atom", "unix"), ("atom", 'feature = "x"')]
    levels = [atoms]
    for _ in range(depth):
        seen = [p for level in levels for p in level]
        made: list[tuple] = [("not", (p,)) for p in seen]
        for op in ("all", "any"):
            for p in seen:
                made.append((op, (p,)))
                made.extend((op, (p, q)) for q in seen)
        levels.append(made)
    return [p for level in levels for p in level]


def render(p: tuple) -> str:
    if p[0] == "atom":
        return p[1]
    return f"{p[0]}({', '.join(render(a) for a in p[1])})"


def holds(p: tuple, env: dict[str, bool]) -> bool:
    if p[0] == "atom":
        return env[p[1]]
    values = [holds(a, env) for a in p[1]]
    if p[0] == "not":
        return not values[0]
    return all(values) if p[0] == "all" else any(values)


def false_whenever_test_is_false(p: tuple) -> bool:
    return not any(
        holds(p, {"test": False, "unix": unix, 'feature = "x"': feature})
        for unix in (False, True)
        for feature in (False, True)
    )


CFG = re.compile(gate.cfg_test_regex())
PREDICATES = predicates(2)


def matches(p: tuple) -> bool:
    return CFG.match(f"#[cfg({render(p)})]") is not None


def test_every_predicate_the_regex_exempts_is_false_whenever_test_is_false() -> None:
    # Soundness, by brute force over the truth table, with no mirror of the regex's structure.
    unsound = [
        render(p)
        for p in PREDICATES
        if matches(p) and not false_whenever_test_is_false(p)
    ]
    assert unsound == []


def test_without_not_the_regex_exempts_every_predicate_that_requires_test() -> None:
    # Completeness for the formulas that have no `not`. Such a formula only gets truer when an
    # atom turns true, so it requires `test` exactly when it is false with `test` false and
    # every other atom true. A formula with `not` may be missed, which is the safe side.
    missed = [
        render(p)
        for p in PREDICATES
        if "not(" not in render(p)
        and not holds(p, {"test": False, "unix": True, 'feature = "x"': True})
        and not matches(p)
    ]
    assert missed == []


@pytest.mark.parametrize(
    ("attribute", "exempt"),
    [
        ("#[cfg(all(any(unix, windows), test))]", True),
        ("#[cfg( all( unix , test ) )]", True),
        ("#[cfg(any(test, all(test, unix)))]", True),
        ("#[cfg(any(test, unix))]", False),
        ("#[cfg(all(any(test, unix), unix))]", False),
        ("#[cfg(not(test))]", False),
        ('#[cfg_attr(feature = "x", cfg(test))]', False),
        ("#[cfg(testing)]", False),
        ('#[cfg(feature = "test")]', False),
        # Lexical edge cases, each worked out by hand.
        ("#[cfg(test)]", True),
        ("#[cfg( test )]", True),
        ("#[cfg(\n    test\n)]", True),
        ("#[cfg(all(\n    unix,\n    test,\n))]", True),  # a trailing comma is valid cfg
        ("#[cfg(all(\n    unix,\n    test\n))]", True),
        ("#[cfg(all(unix,test))]", True),
        ("#[cfg(any(test,test))]", True),
        ("#[cfg(Test)]", False),
        ("#[cfg(test_)]", False),
        ("#[cfg(r#test)]", False),
        ("#[cfg(all(test_support, unix))]", False),
        ('#[cfg(all(feature = "x", test))]', True),
        ("#[cfg(all(any(all(unix, test), test), unix))]", False),
        ("#[cfg(all(any(all(unix, test), test), test))]", True),
        ("#![cfg(test)]", False),
        ("#[cfg(test)] fn f() {}", False),
        ("#[cfg(test)]\n#[cfg(unix)]", False),
        # A comma-delimited `test` inside a quoted value or a comment is no predicate.
        ('#[cfg(all(feature = "a, test, b"))]', False),
        ('#[cfg(all(feature = "a", feature = "b, test, c"))]', False),
        ("#[cfg(all(/* a, test, */ unix))]", False),
        ("#[cfg(all(unix, // a, test,\n unix))]", False),
        ("#[cfg(all(unix, test /* x */))]", False),
        ('#[cfg(any(test, all(feature = "a, test, b")))]', False),
    ],
)
def test_named_predicates(attribute: str, exempt: bool) -> None:
    assert bool(CFG.match(attribute)) is exempt


def test_the_rule_file_carries_the_generated_regex_at_both_exemption_sites() -> None:
    found = re.findall(r"regex: '(\^#\\\[cfg.*)'$", REAL, flags=re.MULTILINE)
    assert found == [gate.cfg_test_regex()] * 2


# --- suppression comments ---------------------------------------------------------------------
#
# ast-grep drops the findings that a comment holding `ast-grep-ignore` covers, and it reads the
# comment its own way: a line comment runs to a line feed (a vertical tab or a bare CR stays
# inside it), and block comments nest. The checker scans a copy with the marker neutralised.

STRIPPED = gate.without_allow_list(REAL)
NEW_FILE = "crates/a/src/lib.rs"

# Each source is a new production file, off the allow list, that uses json!.
FORMS = {
    "suppress-all": "// ast-grep-ignore\n\nfn f() { json!(1); }\n",
    "vertical-tab": "// ast-grep-ignore: user-text-literal\x0b, no-hand-json\nfn f() { json!(1); }\n",
    "bare-cr": "// ast-grep-ignore: user-text-literal\r, no-hand-json\nfn f() { json!(1); }\n",
    "nested-block": (
        "/* /* ast-grep-ignore: user-text-literal */\n , no-hand-json */\nfn f() { json!(1); }\n"
    ),
}


def plain_scan(root: Path) -> Counter[str]:
    """What a scan of the checkout reports: the suppression comments apply."""
    rule = root / "plain-rule.yml"
    rule.write_text(STRIPPED)
    done = subprocess.run(
        ["ast-grep", "scan", "--rule", "plain-rule.yml", "--json=compact"],
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
    )
    rule.unlink()
    return (
        Counter(item["file"] for item in json.loads(done.stdout))
        if done.stdout.strip()
        else Counter()
    )


def tree_bytes(root: Path) -> dict[str, bytes]:
    return {
        path.relative_to(root).as_posix(): path.read_bytes()
        for path in sorted(root.rglob("*"))
        if path.is_file() and ".git" not in path.parts
    }


def assert_the_gate_fails(tmp_path: Path, source: str) -> None:
    """The scan of the checkout is blind to the file, and the checker still fails, end to end.

    The assertions name the file and the exit status, never the wording of a message.
    """
    root = scratch(tmp_path, rule_text([], {}), source)
    assert plain_scan(root) == Counter()
    assert gate.neutralised_scan(root, "no-hand-json", STRIPPED) == Counter({NEW_FILE: 1})
    errors = gate.check(root)
    assert [e for e in errors if NEW_FILE in e], errors
    script = ROOT / "scripts" / "ci" / "check_no_hand_json.py"
    done = subprocess.run(
        [sys.executable, str(script), str(root)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 1
    assert NEW_FILE in done.stderr


def test_a_new_production_file_with_a_suppress_all_directive_and_json_fails_the_gate(
    ast_grep: None, tmp_path: Path
) -> None:
    assert_the_gate_fails(tmp_path, FORMS["suppress-all"])


def test_a_vertical_tab_in_a_suppression_comment_does_not_hide_the_rule(
    ast_grep: None, tmp_path: Path
) -> None:
    assert_the_gate_fails(tmp_path, FORMS["vertical-tab"])


def test_a_bare_cr_in_a_suppression_comment_does_not_hide_the_rule(
    ast_grep: None, tmp_path: Path
) -> None:
    assert_the_gate_fails(tmp_path, FORMS["bare-cr"])


def test_a_nested_block_comment_does_not_hide_the_rule(
    ast_grep: None, tmp_path: Path
) -> None:
    assert_the_gate_fails(tmp_path, FORMS["nested-block"])


@pytest.mark.parametrize("form", FORMS)
def test_the_marker_is_neutral_in_the_copy(
    ast_grep: None, tmp_path: Path, form: str
) -> None:
    root = scratch(tmp_path, rule_text([], {}), FORMS[form])
    assert plain_scan(root) == Counter()
    found = gate.neutralised_scan(root, "no-hand-json", STRIPPED)
    assert found == Counter({"crates/a/src/lib.rs": 1})


@pytest.mark.parametrize(
    "opening",
    [
        "// ast-grep-ignore",
        "//! ast-grep-ignore",
        "/// ast-grep-ignore",
        "/* ast-grep-ignore */",
        "/*! ast-grep-ignore */",
        "// ast-grep-ignore: no-hand-json",
        "// ast-grep-ignore : no-hand-json",
        "// ast-grep-ignore:no-hand-json",
    ],
)
def test_every_comment_form_of_a_file_level_suppression_fails_the_gate(
    ast_grep: None, tmp_path: Path, opening: str
) -> None:
    root = scratch(tmp_path, rule_text([], {}), f"{opening}\n\nfn f() {{ json!(1); }}\n")
    errors = gate.check(root)
    assert [e for e in errors if NEW_FILE in e], errors


def test_a_next_line_suppression_of_this_rule_fails_the_gate(
    ast_grep: None, tmp_path: Path
) -> None:
    source = "fn g() {}\n// ast-grep-ignore: no-hand-json\nfn f() { json!(1); }\n"
    errors = gate.check(scratch(tmp_path, rule_text([], {}), source))
    assert [e for e in errors if NEW_FILE in e], errors


def test_the_documented_user_text_suppression_stays_legal(
    ast_grep: None, tmp_path: Path
) -> None:
    source = (
        '// ast-grep-ignore: user-text-literal\nfn f() { println!("cannot read"); }\n'
    )
    root = scratch(tmp_path, rule_text([], {}), source)
    assert [e for e in gate.check(root) if NEW_FILE in e]  # not pinned yet
    pin_it(root)
    assert gate.check(root) == []


@pytest.mark.parametrize(
    "line",
    [
        "// ast-grep-ignore",
        "//! ast-grep-ignore",
        "/* ast-grep-ignore */",
        "// ast-grep-ignore: derive-without-catalog",
        "// ast-grep-ignore: user-text-literal, derive-without-catalog",
        "// ast-grep-ignore : user-text-literal",
        "// ast-grep-ignore:user-text-literal",
        "// ast-grep-ignore: user-text-literal\r, derive-without-catalog",
        "// ast-grep-ignore: user-text-literal\x0b, derive-without-catalog",
        "// AST-GREP-IGNORE",
        "// ast-grep-ignore: user-text-literal /* ast-grep-ignore */",
    ],
)
def test_a_suppression_other_than_the_documented_one_fails_the_gate(
    ast_grep: None, tmp_path: Path, line: str
) -> None:
    # A suppress-all comment, or a rule-scoped one for any other standard, hides findings
    # (slopvac-8l4.21.25) without a review of the registry rule.
    source = f'{line}\nfn f() {{ println!("cannot read"); }}\n'
    errors = gate.check(scratch(tmp_path, rule_text([], {}), source))
    assert [e for e in errors if "lib.rs:1:" in e and "ast-grep-ignore" in e], errors


def test_every_suppression_in_the_repository_is_the_documented_one(
    ast_grep: None,
) -> None:
    assert gate.suppression_problems(ROOT) == []


def test_a_suppression_of_another_rule_does_not_hide_a_json_finding(
    ast_grep: None, tmp_path: Path
) -> None:
    # `ast-grep-ignore: user-text-literal` names another rule, so the finding below still
    # counts against the pinned entry.
    text = rule_text([entry("digest-input", 1)], {"digest-input": 1})
    source = "// ast-grep-ignore: user-text-literal\nfn f() { json!(1); }\n"
    root = scratch(tmp_path, text, source)
    pin_it(root)
    assert gate.check(root) == []


def test_a_block_comment_naming_another_rule_on_a_later_line_fails_the_gate(
    ast_grep: None, tmp_path: Path
) -> None:
    # ast-grep reads the whole block comment: the second line drops the derive finding, while
    # the first line alone is the sanctioned spelling.
    root = tmp_path
    (root / "ast-grep" / "rules").mkdir(parents=True)
    shutil.copy(
        ROOT / "ast-grep" / "rules" / "derive-without-catalog.yml",
        root / "ast-grep" / "rules",
    )
    (root / "sgconfig.yml").write_bytes(b"ruleDirs:\n  - ast-grep/rules\n")
    src = root / "crates" / "slopvac-messages" / "src"
    src.mkdir(parents=True)
    file = src / "lib.rs"
    file.write_text(
        "/* ast-grep-ignore: user-text-literal\n , derive-without-catalog */\n#[derive(Error)]\nstruct E;\n"
    )
    scan = [
        "ast-grep",
        "scan",
        "--rule",
        "ast-grep/rules/derive-without-catalog.yml",
        "--json=compact",
    ]
    done = subprocess.run(scan, cwd=root, capture_output=True, text=True, check=False)
    assert json.loads(done.stdout) == []  # the real rule is blind to the file
    errors = gate.suppression_problems(root)
    assert [e for e in errors if "crates/slopvac-messages/src/lib.rs:1:" in e], errors
    # The same line comment form is the sanctioned one, so the block form is what fails.
    file.write_text(
        "// ast-grep-ignore: user-text-literal\n#[derive(Error)]\nstruct E;\n"
    )
    pin_it(root)
    assert gate.suppression_problems(root) == []


def test_a_crlf_checkout_of_the_sanctioned_directive_passes(
    ast_grep: None, tmp_path: Path
) -> None:
    source = (
        '// ast-grep-ignore: user-text-literal\r\nfn f() {\r\n    println!("x");\r\n}\r\n'
    )
    root = scratch(tmp_path, rule_text([], {}), source)
    pin_it(root)
    assert gate.suppression_problems(root) == []


def real_user_text_scan(root: Path) -> list[object]:
    """The findings of the real user-text-literal rule on a scratch checkout, as `ast-grep scan`."""
    rules = root / "ast-grep" / "rules"
    rules.mkdir(parents=True, exist_ok=True)
    shutil.copy(ROOT / "ast-grep" / "rules" / "user-text-literal.yml", rules)
    (root / "sgconfig.yml").write_bytes(b"ruleDirs:\n  - ast-grep/rules\n")
    done = subprocess.run(
        [
            "ast-grep",
            "scan",
            "--rule",
            "ast-grep/rules/user-text-literal.yml",
            "--json=compact",
        ],
        cwd=root,
        capture_output=True,
        text=True,
        check=False,
    )
    return json.loads(done.stdout)


def test_a_raw_c_string_with_a_quote_does_not_hide_a_bare_directive(
    ast_grep: None, tmp_path: Path
) -> None:
    # A C raw string with an interior quote once ended a hand tokeniser early, so the bare
    # directive on the next line read as text inside a string.
    source = (
        'const A: &CStr = cr#"x"y"#;\n'
        "// ast-grep-ignore\n"
        'fn f() { println!("cannot read"); }\n'
    )
    root = scratch(tmp_path, rule_text([], {}), source)
    assert real_user_text_scan(root) == []  # the real rule is blind to the call
    errors = gate.suppression_problems(root)
    assert [e for e in errors if "lib.rs:2:" in e], errors


def test_a_tab_turned_into_a_space_in_a_pinned_call_fails_the_pin(
    ast_grep: None, tmp_path: Path
) -> None:
    source = '// ast-grep-ignore: user-text-literal\nfn f() {\n\tprintln!("x");\n}\n'
    root = scratch(tmp_path, rule_text([], {}), source)
    pin_it(root)
    assert gate.suppression_problems(root) == []
    assert real_user_text_scan(root) == []
    (root / "crates" / "a" / "src" / "lib.rs").write_text(source.replace("\t", " "))
    errors = gate.suppression_problems(root)
    assert [e for e in errors if NEW_FILE in e], errors


def test_a_block_comment_before_the_directive_fails_the_own_line_check(
    ast_grep: None, tmp_path: Path
) -> None:
    source = (
        "/* explanation */ // ast-grep-ignore: user-text-literal\n"
        'fn f() { println!("cannot read"); }\n'
    )
    root = scratch(tmp_path, rule_text([], {}), source)
    pin_it(root)
    # ast-grep itself does not honour this form, but a later version might, so the gate refuses
    # every directive that is not alone on its line.
    errors = gate.suppression_problems(root)
    assert [e for e in errors if "lib.rs:1:" in e], errors


def test_marker_text_inside_strings_is_not_a_comment(
    ast_grep: None, tmp_path: Path
) -> None:
    source = (
        'const A: &str = "// ast-grep-ignore";\n'
        'const B: &str = r#"/* ast-grep-ignore: x */ "quoted" "#;\n'
        'const C: &[u8] = b"// ast-grep-ignore";\n'
        "fn f<'a>(c: &'a str) -> char { '\"' }\n"
    )
    root = scratch(tmp_path, rule_text([], {}), source)
    assert gate.suppression_problems(root) == []


@pytest.mark.parametrize(
    "line",
    [
        "// AST-GREP-IGNORE: user-text-literal",
        "// ast-grep-ignore: USER-TEXT-LITERAL",
        "//  ast-grep-ignore: user-text-literal",
        "/* ast-grep-ignore: user-text-literal */",
        "let x = 1; // ast-grep-ignore: user-text-literal",
    ],
)
def test_only_the_exact_own_line_comment_is_sanctioned(
    ast_grep: None, tmp_path: Path, line: str
) -> None:
    root = scratch(tmp_path, rule_text([], {}), f'{line}\nfn f() {{ println!("x"); }}\n')
    pin_it(root)
    errors = gate.suppression_problems(root)
    assert [e for e in errors if "lib.rs:1:" in e], errors


def test_a_new_sanctioned_directive_outside_the_pin_names_the_file(
    ast_grep: None, tmp_path: Path
) -> None:
    source = '// ast-grep-ignore: user-text-literal\nfn f() { println!("x"); }\n'
    root = scratch(tmp_path, rule_text([], {}), source)
    errors = gate.suppression_problems(root)
    assert [e for e in errors if NEW_FILE in e and "catalog" in e], errors
    pin_it(root)
    (root / "crates" / "a" / "src" / "lib.rs").write_text(source.replace('"x"', '"y"'))
    errors = gate.suppression_problems(root)
    assert len(errors) == 2, errors  # the changed call is new, and the old pin is stale


def test_the_repository_pin_matches_the_tree(ast_grep: None) -> None:
    assert gate.pin_text(ROOT) == (ROOT / gate.PIN).read_text()


# --- the neutralised copy ---------------------------------------------------------------------


# The marker with its last letter cut off. It is built in two pieces so the typos linter does not
# read the source as a misspelling of "ignore". The bytes at run time are the same.
NEAR_MISS = b"ast-grep-" + b"igno" + b"r"


def test_the_copy_differs_from_the_source_only_at_the_markers(tmp_path: Path) -> None:
    # Every byte but the marker stays: CRLF, a bare CR, VT, a NUL, and bytes that are not UTF-8.
    source = (
        b"//! ast-grep-ignore\r\n"
        b"fn f() {} // AST-Grep-Ignore: a\x0b, b\r"
        b"/* ast-grep-ignore */ \xff\xfe\x00 ast-grep-ignoreast-grep-ignore\n"
        b"no marker here, nor " + NEAR_MISS + b" or ast_grep_ignore\n"
    )
    expected = (
        b"//! ast-grep-inert_\r\n"
        b"fn f() {} // ast-grep-inert_: a\x0b, b\r"
        b"/* ast-grep-inert_ */ \xff\xfe\x00 ast-grep-inert_ast-grep-inert_\n"
        b"no marker here, nor " + NEAR_MISS + b" or ast_grep_ignore\n"
    )
    root = tmp_path / "checkout"
    (root / "crates" / "a" / "src" / "deep").mkdir(parents=True)
    (root / "crates" / "a" / "src" / "deep" / "m.rs").write_bytes(source)
    (root / "crates" / "a" / "src" / "plain.rs").write_bytes(b"fn p() {}\n")
    (root / "crates" / "a" / "src" / "notes.txt").write_bytes(b"ast-grep-ignore\n")
    (root / "sgconfig.yml").write_bytes(b"ruleDirs:\n  - ast-grep/rules\n")
    before = tree_bytes(root)
    copy = tmp_path / "copy"
    gate.copy_neutralised(root, copy, "no-hand-json", "id: no-hand-json\n")
    assert tree_bytes(root) == before
    assert tree_bytes(copy) == {
        "crates/a/src/deep/m.rs": expected,
        "crates/a/src/plain.rs": b"fn p() {}\n",
        "sgconfig.yml": b"ruleDirs:\n  - ast-grep/rules\n",
        "ast-grep/rules/no-hand-json.yml": b"id: no-hand-json\n",
    }


@pytest.mark.parametrize("runs", ["passing", "failing"])
def test_the_checkout_is_untouched_after_a_run(
    ast_grep: None, tmp_path: Path, runs: str
) -> None:
    pinned = rule_text([entry("digest-input", 1)], {"digest-input": 1})
    if runs == "passing":
        root = scratch(tmp_path, pinned, "fn f() { json!(1); }\n")
    else:
        root = scratch(tmp_path, rule_text([], {}), FORMS["vertical-tab"])
    before = tree_bytes(root)
    errors = gate.check(root)
    assert (errors == []) is (runs == "passing")
    assert tree_bytes(root) == before


def test_the_copy_is_removed_also_when_the_scan_fails(
    ast_grep: None, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    scratch_dir = tmp_path / "tmp"
    scratch_dir.mkdir()
    monkeypatch.setattr(tempfile, "tempdir", str(scratch_dir))
    root = scratch(tmp_path / "checkout", rule_text([], {}), "fn f() {}\n")
    assert gate.neutralised_scan(root, "no-hand-json", STRIPPED) == Counter()
    assert list(scratch_dir.iterdir()) == []
    with pytest.raises(RuntimeError):
        gate.neutralised_scan(root, "no-hand-json", "id: [unclosed")
    assert list(scratch_dir.iterdir()) == []


def visited_by_the_copy_scan(root: Path, tmp_path: Path) -> set[str]:
    """The files ast-grep applies the rule to in the copy, with the checker's own flags.

    The rule has no `ignores` here, so the answer is every file its `files` glob reaches.
    """
    data = yaml.safe_load(REAL)
    del data["ignores"]
    copy = tmp_path / "parity-copy"
    gate.copy_neutralised(root, copy, "no-hand-json", yaml.safe_dump(data))
    command = [*gate.scan_command("no-hand-json"), "--inspect", "entity"]
    done = subprocess.run(command, cwd=copy, capture_output=True, text=True, check=False)
    return {
        line.split("|")[2].split(":")[0]
        for line in done.stderr.splitlines()
        if line.startswith("sg: entity|file|") and "appliedRuleCount=1" in line
    }


def test_the_copy_scan_visits_every_file_that_was_copied(
    ast_grep: None, tmp_path: Path
) -> None:
    visited = visited_by_the_copy_scan(ROOT, tmp_path)
    assert visited
    assert visited == {path.as_posix() for path in gate.scanned_sources(ROOT)}


def test_the_copy_scan_visits_a_hidden_directory(ast_grep: None, tmp_path: Path) -> None:
    root = scratch(tmp_path / "checkout", rule_text([], {}), "fn f() {}\n")
    hidden = root / "crates" / "a" / "src" / ".gen"
    hidden.mkdir()
    (hidden / "m.rs").write_text("fn g() {}\n")
    visited = visited_by_the_copy_scan(root, tmp_path)
    assert visited == {"crates/a/src/lib.rs", "crates/a/src/.gen/m.rs"}


HIDDEN_FILE = "crates/a/src/.gen/m.rs"


def test_a_whitelisted_hidden_directory_cannot_hide_a_suppressed_json(
    ast_grep: None, tmp_path: Path
) -> None:
    """A checkout `.ignore` can whitelist a dot directory, so the checkout scan reads it."""
    root = scratch(tmp_path, rule_text([], {}), "fn f() {}\n")
    (root / ".ignore").write_text("!.gen/\n")
    hidden = root / "crates" / "a" / "src" / ".gen"
    hidden.mkdir()
    module = hidden / "m.rs"
    # The whitelist works: without a suppression the checkout scan reports the file.
    module.write_text("fn g() { json!(1); }\n")
    assert plain_scan(root) == Counter({HIDDEN_FILE: 1})
    # With a suppress-all directive the checkout scan is blind again, and the checker is not.
    module.write_text(FORMS["suppress-all"])
    assert plain_scan(root) == Counter()
    errors = gate.check(root)
    assert [e for e in errors if HIDDEN_FILE in e], errors
    script = ROOT / "scripts" / "ci" / "check_no_hand_json.py"
    done = subprocess.run(
        [sys.executable, str(script), str(root)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 1
    assert HIDDEN_FILE in done.stderr


# --- the ignores that ast-grep reads ----------------------------------------------------------


def restyle(text: str, old: str, new: str) -> str:
    assert old in text
    return text.replace(old, new)


@pytest.mark.parametrize(
    "mutate",
    [
        pytest.param(
            lambda t: restyle(t, "ignores:\n  - ", "ignores:\n- "),
            id="first-entry-unindented",
        ),
        pytest.param(
            lambda t: re.sub(r"(?m)^  - ", "- ", t), id="whole-sequence-unindented"
        ),
        pytest.param(
            lambda t: restyle(t, "rule:\n", 'ignores: ["crates/**"]\nrule:\n'),
            id="second-key",
        ),
        pytest.param(
            lambda t: re.sub(
                r"(?ms)^ignores:\n.*?^rule:", 'ignores: ["crates/**"]\nrule:', t
            ),
            id="flow-style",
        ),
        pytest.param(
            lambda t: restyle(
                t,
                "ignores:\n",
                "ignores:\n  - crates/a/src/lib.rs # allow digest-input 1\n- crates/b/src/lib.rs\n",
            ),
            id="entry-after-the-block-in-another-style",
        ),
    ],
)
def test_an_ignores_list_that_ast_grep_reads_but_the_line_parser_misses_fails(
    mutate,
) -> None:
    text = mutate(rule_text([entry("digest-input", 1)], {"digest-input": 1}))
    assert gate.parse(text).errors


def test_a_reordered_ignore_list_fails() -> None:
    annotated = ["a", "b"]
    assert gate.effective_ignores_problems("ignores: [b, a]\n", annotated)
    assert gate.effective_ignores_problems("ignores: [a, a, b]\n", annotated)
    assert gate.effective_ignores_problems("ignores: [a, b, c]\n", annotated)
    assert gate.effective_ignores_problems("ignores: [a, b]\n", annotated) == []


def test_a_repeated_yaml_key_fails() -> None:
    assert any(
        "duplicate key" in e
        for e in gate.effective_ignores_problems("ignores: [a]\nignores: [a]\n", ["a"])
    )
