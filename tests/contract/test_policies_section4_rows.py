"""Every row of the policies.md section 4 conformance table has a marked Rust test.

The release gate's `conformance` item runs `test(/^conformance::/)`. A row counts only when a
test inside a `mod conformance { ... }` block carries the doc line `/// Conformance: <ID>`. The
row IDs come from the section 4 table itself, so a new row needs a marked test at once, and a
marker that names an ID the table does not have is stale. A row that no test proves yet is on
the `UNGATED` list instead, with a reason and a bead, and must carry no marker.

A marker counts only on a runnable test: a `#[test]` or `#[rstest]` function with no `#[ignore]`.
A test limited with `#[cfg(...)]` counts only when the cfg admits Linux, the OS of the gate. The
checker reads three conditions exactly: `unix`, `test` and `target_os = "linux"`. Any other cfg
(`not(...)`, `all(...)`, `any(...)`, a feature, another OS) is false for Linux, so it fails
closed. A row whose only marked tests are limited that way has no covered test, and the check
fails.

In CI (`SLOPVAC_REQUIRE_NEXTEST`) each counted test must also appear in the output of
`cargo nextest list`, under its own test binary. A missing nextest or a failed list fails the
check.

The checks that read the repository and the checks of the checker itself (on trees built in
`tmp_path`) share one function, `check`.
"""

from __future__ import annotations

import importlib.util
import os
import re
import subprocess
import sys
from collections.abc import Callable, Mapping
from dataclasses import dataclass, field
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import pytest

REPO = Path(__file__).resolve().parents[2]

if "rust_markers" not in sys.modules:
    _spec = importlib.util.spec_from_file_location(
        "rust_markers", REPO / "scripts" / "contract" / "rust_markers.py"
    )
    assert _spec is not None and _spec.loader is not None
    _module = importlib.util.module_from_spec(_spec)
    sys.modules["rust_markers"] = _module
    _spec.loader.exec_module(_module)
rust_markers = sys.modules["rust_markers"]
Marked = rust_markers.Marked

# Row families whose tests run under the gate. Every family of the section 4 table is gated: the
# N, R, C, H and V rows. A row has a marked Rust test, or an entry in `UNGATED`.
GATED_FAMILIES = frozenset("NRCHV")


@dataclass(frozen=True)
class Ungated:
    """A row that no gated test proves yet: the reason in one line, and the bead that tracks it."""

    row: str
    reason: str
    bead: str


# The rows the gate does not cover. A row here must carry no marker, because a marker would
# claim coverage that the marked test does not prove. Each entry names the work that gates it.
UNGATED = (
    Ungated(
        "V2",
        "the upgrade diagnostic names no install-specific command",
        "slopvac-8l4.13.138",
    ),
    Ungated(
        "V5",
        "the diagnostic names only the rejected plugin API",
        "slopvac-8l4.13.139",
    ),
    Ungated(
        "V6",
        "no test compares the code lock with the previous release's lock",
        "slopvac-8l4.13.140",
    ),
    Ungated(
        "V9",
        "the release gate does not run the Python SDK conformance test",
        "slopvac-8l4.13.141",
    ),
    Ungated(
        "V10",
        "the row needs the section 5.2 mapping correction",
        "slopvac-8l4.13.142",
    ),
    Ungated(
        "C5",
        "the check needs a terminal, and the test support has no PTY helper",
        "slopvac-8l4.13.143",
    ),
    Ungated(
        "R2",
        "no test checks the document name in the trace records",
        "slopvac-8l4.13.145",
    ),
    Ungated(
        "R3",
        "no test checks the required path labels in the trace records",
        "slopvac-8l4.13.146",
    ),
    Ungated(
        "V8",
        "the test does not run the removed invocations, and fallback lint accepts compile's removed --format",
        "slopvac-8l4.13.147",
    ),
    Ungated(
        "C4",
        "no stripped-output snapshot covers every severity and both verdicts",
        "slopvac-8l4.13.148",
    ),
    Ungated(
        "V4",
        "the refusal test does not assert both supported ranges",
        "slopvac-8l4.13.149",
    ),
    Ungated(
        "R4",
        "no test drives report --gh, so the gh adapter's stderr handling is unchecked",
        "slopvac-8l4.13.150",
    ),
    Ungated(
        "C2",
        "the test checks only stdout, with logging off",
        "slopvac-8l4.13.151",
    ),
    Ungated(
        "R1",
        "the sentinel sits outside the slopvac block, so the settings path never runs",
        "slopvac-8l4.13.152",
    ),
)

_BEAD = re.compile(r"^(?:TBD-[A-Z]+[0-9]+|slopvac-[a-z0-9]+(?:\.[0-9]+)*)$")

_SECTION = re.compile(r"^## 4\. Conformance tests$", re.MULTILINE)
_ROW = re.compile(r"^\|\s*([A-Z]+[0-9]+)\s*\|", re.MULTILINE)


def _family(row: str) -> str:
    return row.rstrip("0123456789")


def table_rows(policies: Path) -> list[str]:
    """The row IDs of the section 4 table, in table order."""
    text = policies.read_text(encoding="utf-8")
    start = _SECTION.search(text)
    assert start, f"{policies} has no section 4 heading"
    rest = text[start.end() :]
    end = re.search(r"^## ", rest, re.MULTILINE)
    return _ROW.findall(rest[: end.start()] if end else rest)


def markers(root: Path) -> list[Marked]:
    """Every `/// Conformance:` doc line under `root/crates/*/tests`, with the test it sits on."""
    return rust_markers.markers(root, rust_markers.CONFORMANCE)


@dataclass
class Problems:
    rows_without_a_test: list[str] = field(default_factory=list)
    markers_naming_an_unknown_row: list[str] = field(default_factory=list)
    tests_outside_the_module: list[str] = field(default_factory=list)
    markers_that_do_not_count: list[str] = field(default_factory=list)
    ungated_rows_with_a_marker: list[str] = field(default_factory=list)
    bad_ungated_entries: list[str] = field(default_factory=list)
    table_without_gated_rows: bool = False

    def any(self) -> bool:
        return bool(
            self.rows_without_a_test
            or self.markers_naming_an_unknown_row
            or self.tests_outside_the_module
            or self.markers_that_do_not_count
            or self.ungated_rows_with_a_marker
            or self.bad_ungated_entries
            or self.table_without_gated_rows
        )


def _entry_problem(entry: Ungated, rows: list[str], families: frozenset[str]) -> str | None:
    """Why `entry` is not a valid ungated entry, or None."""
    if entry.row not in rows:
        return "the table has no such row"
    if _family(entry.row) not in families:
        return "the row is outside the gated families"
    if not entry.reason.strip() or "\n" in entry.reason:
        return "the reason must be one non-empty line"
    if not _BEAD.fullmatch(entry.bead):
        return f"`{entry.bead}` is not a bead id"
    return None


def check(
    root: Path,
    families: frozenset[str] = GATED_FAMILIES,
    ungated: tuple[Ungated, ...] = (),
) -> Problems:
    """Compare the table in `root/docs/contract/policies.md` with the markers under `root`."""
    rows = table_rows(root / "docs/contract/policies.md")
    found = markers(root)
    problems = Problems()
    covered = {i for m in found if m.counts for i in m.ids}
    problems.table_without_gated_rows = not any(_family(r) in families for r in rows)
    seen: set[str] = set()
    for entry in ungated:
        why = "the row is listed twice" if entry.row in seen else _entry_problem(entry, rows, families)
        seen.add(entry.row)
        if why:
            problems.bad_ungated_entries.append(f"{entry.row}: {why}")
    for row in rows:
        if _family(row) not in families:
            continue
        if row in seen:
            if row in covered:
                problems.ungated_rows_with_a_marker.append(row)
        elif row not in covered:
            problems.rows_without_a_test.append(row)
    for m in found:
        where = f"{m.path.relative_to(root)}:{m.line} {m.test}"
        unknown = [i for i in m.ids if i not in rows] or ([] if m.ids else ["(no ID)"])
        if unknown:
            problems.markers_naming_an_unknown_row.append(f"{where}: {', '.join(unknown)}")
        if not m.inside and not m.problem:
            problems.tests_outside_the_module.append(where)
        elif not m.counts:
            problems.markers_that_do_not_count.append(f"{where}: {m.why}")
    return problems


# --- the repository ---------------------------------------------------------------------------

_REAL_ROWS = [
    r for r in table_rows(REPO / "docs/contract/policies.md") if _family(r) in GATED_FAMILIES
]


def test_the_table_parsed_into_gated_rows() -> None:
    assert _REAL_ROWS, "the section 4 table gave no N rows"
    assert not check(REPO, ungated=UNGATED).table_without_gated_rows


@pytest.mark.parametrize("row", _REAL_ROWS)
def test_the_row_has_a_test_marked_under_the_conformance_module(row: str) -> None:
    assert row not in check(REPO, ungated=UNGATED).rows_without_a_test, (
        f"no test under `mod conformance` carries `/// Conformance: {row}`"
    )


def test_every_marker_names_a_row_of_the_table() -> None:
    assert check(REPO, ungated=UNGATED).markers_naming_an_unknown_row == []


def test_every_marked_test_sits_in_the_conformance_module() -> None:
    assert check(REPO, ungated=UNGATED).tests_outside_the_module == []


def _binary(path: Path, root: Path) -> str:
    """The nextest binary id of the test target that holds `path`: `<package>::<target>`.

    The package is the directory under `crates/`. The target is the file stem under `tests/`. A
    counted tag sits only in a top-level file there.
    """
    parts = path.relative_to(root).parts
    return f"{parts[1]}::{Path(parts[3]).stem}"


def unlisted(found: list[Marked], listing: str, root: Path) -> list[str]:
    """The counted tests that `cargo nextest list --message-format oneline` does not show.

    A line of the listing is `<binary id> <test name>`. A test matches only under its own binary,
    by its name or by a parametrized case of it (`<name>::case_1_x`).
    """
    pairs = [line.split(None, 1) for line in listing.splitlines() if line.strip()]
    missing = []
    for m in found:
        if not m.counts:
            continue
        binary = _binary(m.path, root)
        name = f"conformance::{m.test}"
        if not any(
            len(pair) == 2 and pair[0] == binary and (pair[1] == name or pair[1].startswith(name + "::"))
            for pair in pairs
        ):
            missing.append(f"{m.path.relative_to(root)}:{m.line} {m.test}")
    return missing


def _nextest_listing(env: Mapping[str, str] = os.environ, run: Callable[..., Any] = subprocess.run) -> str:
    """The nextest listing of the gate filter, or a skip off CI, or a failure on CI.

    `SLOPVAC_REQUIRE_NEXTEST`, which CI sets, makes the check run nextest itself, whatever else is
    set. A missing nextest or a failed list is then a failure, never a skip, and a saved listing
    never stands in. Without it, `SLOPVAC_CONFORMANCE_LIST` names a saved listing to read, and
    with neither the check skips.
    """
    saved = env.get("SLOPVAC_CONFORMANCE_LIST")
    required = bool(env.get("SLOPVAC_REQUIRE_NEXTEST"))
    if saved and not required:
        return Path(saved).read_text(encoding="utf-8")
    if not required:
        pytest.skip("set SLOPVAC_REQUIRE_NEXTEST, or SLOPVAC_CONFORMANCE_LIST to a saved listing")
    try:
        done = run(
            ["cargo", "nextest", "list", "--locked", "--workspace", "-E", "test(/^conformance::/)",
             "--message-format", "oneline"],
            cwd=REPO, capture_output=True, text=True, check=True, timeout=1500,
        )
    except (OSError, subprocess.SubprocessError) as error:
        pytest.fail(f"the nextest listing of the gate filter failed: {type(error).__name__}")
    return done.stdout


def test_every_counted_test_is_in_the_nextest_list_of_the_gate() -> None:
    """The pytest reads the source; nextest knows what the gate runs. They must agree."""
    assert unlisted(markers(REPO), _nextest_listing(), REPO) == []


def _no_nextest(argv: list[str], **_: Any) -> Any:
    raise FileNotFoundError(argv[0])


def test_required_mode_fails_without_nextest_even_when_a_saved_listing_exists(tmp_path: Path) -> None:
    saved = tmp_path / "list.txt"
    saved.write_text("demo::demo conformance::first\n", encoding="utf-8")
    env = {"SLOPVAC_REQUIRE_NEXTEST": "1", "SLOPVAC_CONFORMANCE_LIST": str(saved)}
    with pytest.raises(pytest.fail.Exception):
        _nextest_listing(env, _no_nextest)


def test_a_saved_listing_is_read_when_nextest_is_not_required(tmp_path: Path) -> None:
    saved = tmp_path / "list.txt"
    saved.write_text("demo::demo conformance::first\n", encoding="utf-8")
    assert _nextest_listing({"SLOPVAC_CONFORMANCE_LIST": str(saved)}, _no_nextest) == (
        "demo::demo conformance::first\n"
    )


def test_the_listing_builds_with_the_lock_file() -> None:
    calls: list[list[str]] = []

    def run(argv: list[str], **_: Any) -> Any:
        calls.append(argv)
        return SimpleNamespace(stdout="")

    _nextest_listing({"SLOPVAC_REQUIRE_NEXTEST": "1"}, run)
    assert "--locked" in calls[0]


# --- the checker, on trees built here ---------------------------------------------------------


def _tree(tmp_path: Path, rows: list[str], source: str) -> Path:
    policies = tmp_path / "docs/contract/policies.md"
    policies.parent.mkdir(parents=True)
    table = "\n".join(f"| {row} | A row. | `bead` |" for row in rows)
    policies.write_text(
        f"## 3. Other\n\n| X9 | not a section 4 row |\n\n## 4. Conformance tests\n\n"
        f"| ID | Test | Owner |\n|---|---|---|\n{table}\n\n## 5. Follow-up\n\n| N77 | no |\n",
        encoding="utf-8",
    )
    tests = tmp_path / "crates/demo/tests"
    tests.mkdir(parents=True)
    (tests / "demo.rs").write_text(source, encoding="utf-8")
    return tmp_path


_MARKED = """\
mod conformance {
    /// Conformance: N1
    #[test]
    fn first() {}

    /// Conformance: N2, N3
    #[rstest]
    #[case::a(
        1
    )]
    fn second_and_third() {}
}
"""


def test_a_clean_tree_has_no_problems(tmp_path: Path) -> None:
    root = _tree(tmp_path, ["N1", "N2", "N3"], _MARKED)
    assert not check(root).any()


def test_a_row_with_no_marked_test_is_reported(tmp_path: Path) -> None:
    root = _tree(tmp_path, ["N1", "N2", "N3", "N4"], _MARKED)
    assert check(root).rows_without_a_test == ["N4"]


def test_a_marker_naming_an_unknown_row_is_reported(tmp_path: Path) -> None:
    source = _MARKED.replace("N2, N3", "N2, N99")
    root = _tree(tmp_path, ["N1", "N2", "N3"], source)
    problems = check(root)
    assert problems.markers_naming_an_unknown_row == [
        "crates/demo/tests/demo.rs:11 second_and_third: N99"
    ]
    assert problems.rows_without_a_test == ["N3"]


def test_a_marker_with_no_row_id_is_reported(tmp_path: Path) -> None:
    source = _MARKED.replace("N2, N3", "soon")
    root = _tree(tmp_path, ["N1", "N2", "N3"], source)
    assert check(root).markers_naming_an_unknown_row == [
        "crates/demo/tests/demo.rs:11 second_and_third: (no ID)"
    ]


def test_a_marked_test_outside_the_conformance_module_is_reported(tmp_path: Path) -> None:
    source = _MARKED + "\n/// Conformance: N4\n#[test]\nfn outside() {}\n"
    root = _tree(tmp_path, ["N1", "N2", "N3", "N4"], source)
    problems = check(root)
    assert problems.tests_outside_the_module == ["crates/demo/tests/demo.rs:16 outside"]
    assert problems.rows_without_a_test == ["N4"]


def test_a_row_outside_the_gated_families_needs_no_test(tmp_path: Path) -> None:
    root = _tree(tmp_path, ["N1", "N2", "N3", "Z1"], _MARKED)
    assert not check(root).any()


def test_only_the_section_4_table_names_rows(tmp_path: Path) -> None:
    root = _tree(tmp_path, ["N1"], "")
    assert table_rows(root / "docs/contract/policies.md") == ["N1"]


# --- what counts as a runnable test -----------------------------------------------------------


def _one_test(attrs: str, table: list[str] | None = None, tmp: Path | None = None) -> Problems:
    source = f"mod conformance {{\n    /// Conformance: N1\n{attrs}    fn only() {{}}\n}}\n"
    assert tmp is not None
    return check(_tree(tmp, table or ["N1"], source))


def test_a_marked_helper_that_is_not_a_test_does_not_count(tmp_path: Path) -> None:
    assert _one_test("", tmp=tmp_path).rows_without_a_test == ["N1"]


def test_a_marked_ignored_test_does_not_count(tmp_path: Path) -> None:
    attrs = "    #[test]\n    #[ignore]\n"
    assert _one_test(attrs, tmp=tmp_path).rows_without_a_test == ["N1"]


@pytest.mark.parametrize("attrs", ["    #[test]\n", "    #[rstest]\n    #[case::a(1)]\n"])
def test_a_marked_test_or_rstest_counts(tmp_path: Path, attrs: str) -> None:
    assert not _one_test(attrs, tmp=tmp_path).any()


@pytest.mark.parametrize("os_name", ["linux", "unix"])
def test_a_test_limited_to_linux_counts(tmp_path: Path, os_name: str) -> None:
    cfg = f'target_os = "{os_name}"' if os_name == "linux" else "unix"
    attrs = f"    #[cfg({cfg})]\n    #[test]\n"
    assert not _one_test(attrs, tmp=tmp_path).any()


@pytest.mark.parametrize("cfg", ['target_os = "macos"', "windows"])
def test_a_test_limited_to_another_os_does_not_count(tmp_path: Path, cfg: str) -> None:
    attrs = f"    #[cfg({cfg})]\n    #[test]\n"
    assert _one_test(attrs, tmp=tmp_path).rows_without_a_test == ["N1"]


def _tree_with(tmp: Path, source: str) -> Problems:
    return check(_tree(tmp, ["N1"], source))


@pytest.mark.parametrize(
    "source",
    [
        '#![cfg(target_os = "macos")]\n\nmod conformance {\n    /// Conformance: N1\n    #[test]\n    fn t() {}\n}\n',
        '#[cfg(target_os = "macos")]\nmod conformance {\n    /// Conformance: N1\n    #[test]\n    fn t() {}\n}\n',
    ],
    ids=["file-level", "on-the-module"],
)
def test_a_module_limited_to_another_os_does_not_count(tmp_path: Path, source: str) -> None:
    assert _tree_with(tmp_path, source).rows_without_a_test == ["N1"]


def test_a_module_limited_to_linux_counts(tmp_path: Path) -> None:
    source = '#![cfg(target_os = "linux")]\n\nmod conformance {\n    /// Conformance: N1\n    #[test]\n    fn t() {}\n}\n'
    assert not _tree_with(tmp_path, source).any()


@pytest.mark.parametrize(
    "cfg",
    [
        'not(target_os = "linux")',
        'all(unix, not(target_os = "linux"))',
        'any(target_os = "macos", windows)',
        'all(target_os = "linux", unix)',
        'feature = "extra"',
    ],
    ids=["not-linux", "all-with-not", "any-of-others", "all-of-linux-and-unix", "feature"],
)
def test_a_cfg_the_checker_cannot_read_exactly_does_not_count(tmp_path: Path, cfg: str) -> None:
    attrs = f"    #[cfg({cfg})]\n    #[test]\n"
    assert _one_test(attrs, tmp=tmp_path).rows_without_a_test == ["N1"]


@pytest.mark.parametrize(
    "attrs",
    [
        '    #[cfg (target_os = "macos")]\n    #[test]\n',
        '    #[ cfg ( not(unix) ) ]\n    #[test]\n',
        '    #[cfg_attr(unix, cfg(windows))]\n    #[test]\n',
        '    #[cfg_attr(feature = "x", ignore)]\n    #[test]\n',
        '    #[cfg_attr (unix, ignore)]\n    #[test]\n',
    ],
    ids=["spaced-cfg", "spaced-inside", "cfg-attr-cfg", "cfg-attr-feature", "spaced-cfg-attr"],
)
def test_a_spaced_cfg_or_a_cfg_attr_the_checker_cannot_read_does_not_count(
    tmp_path: Path, attrs: str
) -> None:
    assert _one_test(attrs, tmp=tmp_path).rows_without_a_test == ["N1"]


@pytest.mark.parametrize(
    "attrs",
    [
        "    #[cfg ( unix )]\n    #[test]\n",
        '    #[cfg_attr(windows, ignore = "no")]\n    #[test]\n',
        '    #[cfg_attr( target_os = "macos" , ignore)]\n    #[test]\n',
    ],
    ids=["spaced-linux", "cfg-attr-windows", "cfg-attr-macos"],
)
def test_a_spaced_linux_cfg_or_an_inert_cfg_attr_counts(tmp_path: Path, attrs: str) -> None:
    assert not _one_test(attrs, tmp=tmp_path).any()


@pytest.mark.parametrize(
    "source",
    [
        '#![ cfg ( target_os = "macos" ) ]\n\nmod conformance {\n    /// Conformance: N1\n    #[test]\n    fn t() {}\n}\n',
        '#![cfg_attr(unix, cfg(windows))]\n\nmod conformance {\n    /// Conformance: N1\n    #[test]\n    fn t() {}\n}\n',
        '#[cfg_attr(unix, cfg(windows))]\nmod conformance {\n    /// Conformance: N1\n    #[test]\n    fn t() {}\n}\n',
    ],
    ids=["file-spaced", "file-cfg-attr", "module-cfg-attr"],
)
def test_a_scope_with_a_spaced_cfg_or_a_cfg_attr_does_not_count(tmp_path: Path, source: str) -> None:
    assert _tree_with(tmp_path, source).rows_without_a_test == ["N1"]


def test_an_attribute_written_inside_a_string_is_not_read_as_a_cfg(tmp_path: Path) -> None:
    attrs = '    #[doc = "See #[cfg_attr(unix, ignore)]"]\n    #[test]\n'
    assert not _one_test(attrs, tmp=tmp_path).any()


@pytest.mark.parametrize(
    "attrs",
    [
        '    #[cfg_attr(target_os = "\\x6cinux", ignore)]\n    #[test]\n',
        '    #[cfg_attr(target_os = "mac\\x6fs", ignore)]\n    #[test]\n',
        '    #[cfg_attr(windows, ignore)]\n    #[cfg(windows)]\n    #[test]\n',
        '    #[cfg(windows)]\n    #[cfg_attr(windows, ignore)]\n    #[test]\n',
    ],
    ids=["escaped-linux", "escaped-macos", "inert-then-cfg", "cfg-then-inert"],
)
def test_an_escaped_value_or_a_later_linux_excluding_cfg_does_not_count(
    tmp_path: Path, attrs: str
) -> None:
    assert _one_test(attrs, tmp=tmp_path).rows_without_a_test == ["N1"]


_CONFORMANCE_T = "mod conformance {\n    /// Conformance: N1\n    #[test]\n    fn t() {}\n}\n"


def test_a_multiline_inert_file_attribute_counts(tmp_path: Path) -> None:
    source = "#![cfg_attr(\n    windows,\n    allow(dead_code)\n)]\n\n" + _CONFORMANCE_T
    assert not _tree_with(tmp_path, source).any()


@pytest.mark.parametrize(
    "source",
    [
        "#![cfg(\n    windows\n)]\n\n" + _CONFORMANCE_T,
        "#[cfg(\n    windows\n)]\n" + _CONFORMANCE_T,
        "#[cfg_attr(\n    unix,\n    cfg(windows)\n)]\n" + _CONFORMANCE_T,
    ],
    ids=["file-multiline", "module-multiline", "module-cfg-attr-multiline"],
)
def test_a_multiline_linux_excluding_scope_attribute_does_not_count(
    tmp_path: Path, source: str
) -> None:
    assert _tree_with(tmp_path, source).rows_without_a_test == ["N1"]


@pytest.mark.parametrize(
    "source",
    [
        '#![cfg_attr(windows, doc = r#"\n]\n"#)]\n#![cfg(windows)]\n\n' + _CONFORMANCE_T,
        '#![cfg_attr(windows, doc = "\n]\n")]\n#![cfg(windows)]\n\n' + _CONFORMANCE_T,
    ],
    ids=["raw-string", "string"],
)
def test_a_bracket_inside_a_scope_attribute_value_does_not_hide_a_later_cfg(
    tmp_path: Path, source: str
) -> None:
    assert _tree_with(tmp_path, source).rows_without_a_test == ["N1"]


@pytest.mark.parametrize(
    "source",
    [
        "/*\n#![cfg_attr(unix, cfg(windows))]\n*/\n" + _CONFORMANCE_T,
        "/* outer /*\n#![cfg(windows)]\n*/ */\n" + _CONFORMANCE_T,
        "// #![cfg(windows)]\n" + _CONFORMANCE_T,
        'const NOTE: &str = r#"\n#![cfg_attr(unix, cfg(windows))]\n"#;\n\n' + _CONFORMANCE_T,
        'const NOTE: &str = "\n#[cfg(windows)]\n";\n' + _CONFORMANCE_T,
    ],
    ids=["block-comment", "nested-block-comment", "line-comment", "raw-string", "string"],
)
def test_a_scope_attribute_inside_a_comment_or_string_is_not_read(
    tmp_path: Path, source: str
) -> None:
    assert not _tree_with(tmp_path, source).any()


@pytest.mark.parametrize(
    "between",
    ["\n", "\n// a comment\n\n", "/* a block\n   comment */\n", "#[allow(dead_code)]\n\n"],
    ids=["a-blank-line", "a-comment", "a-block-comment", "another-attribute"],
)
def test_a_module_attribute_across_trivia_does_not_count(tmp_path: Path, between: str) -> None:
    # Rust attaches an outer attribute to the next item across blank lines and comments.
    source = "#[cfg_attr(unix, cfg(windows))]\n" + between + _CONFORMANCE_T
    assert _tree_with(tmp_path, source).rows_without_a_test == ["N1"]


def test_a_module_attribute_of_an_earlier_item_does_not_count(tmp_path: Path) -> None:
    source = "#[cfg(windows)]\nfn helper() {}\n\n" + _CONFORMANCE_T
    assert not _tree_with(tmp_path, source).any()


def test_a_module_that_is_not_linux_does_not_count(tmp_path: Path) -> None:
    source = (
        '#[cfg(not(target_os = "linux"))]\n'
        "mod conformance {\n    /// Conformance: N1\n    #[test]\n    fn t() {}\n}\n"
    )
    assert _tree_with(tmp_path, source).rows_without_a_test == ["N1"]


def test_an_inner_attribute_of_a_sibling_module_does_not_reach_the_test(
    tmp_path: Path,
) -> None:
    source = "mod platform {\n    #![cfg(windows)]\n}\n\n" + _CONFORMANCE_T
    assert not _tree_with(tmp_path, source).any()


@pytest.mark.parametrize(
    "source",
    [
        "mod conformance {\n    #![cfg(windows)]\n\n    /// Conformance: N1\n    #[test]\n    fn t() {}\n}\n",
        "mod outer {\n    #![cfg(windows)]\n}\n\n#![cfg(windows)]\n\n" + _CONFORMANCE_T,
        "mod conformance {\n    /// Conformance: N1\n    #[test]\n    fn t() {\n        #![cfg(windows)]\n    }\n}\n",
    ],
    ids=["enclosing-module", "file-beside-a-sibling", "the-test-body"],
)
def test_an_inner_attribute_of_an_enclosing_scope_does_not_count(
    tmp_path: Path, source: str
) -> None:
    assert _tree_with(tmp_path, source).rows_without_a_test == ["N1"]


# --- the item a tag documents -----------------------------------------------------------------


_NOT_RUNNABLE = "the item is not a runnable test (it needs #[test] or #[rstest] and no #[ignore])"


@pytest.mark.parametrize(
    "holder",
    [
        ("    /*\n", "    */\n"),
        ("    /* /*\n", "    */ */\n"),
        ('    #[doc = r#"\n', '    "#]\n'),
        ('    #[doc = "\n', '    "]\n'),
    ],
    ids=["block-comment", "nested-block-comment", "raw-string", "string"],
)
def test_a_tag_inside_a_comment_or_string_is_not_a_tag(
    tmp_path: Path, holder: tuple[str, str]
) -> None:
    opening, closing = holder
    source = (
        f"mod conformance {{\n{opening}    /// Conformance: N1\n{closing}"
        "    #[test]\n    fn t() {}\n}\n"
    )
    assert _tree_with(tmp_path, source) == Problems(rows_without_a_test=["N1"])


@pytest.mark.parametrize(
    ("between", "why"),
    [
        ("    const LIMIT: u32 = 1;\n", f"2 <not a test function>: {rust_markers.NOT_A_TEST}"),
        ("\n", f"2 <not a test function>: {rust_markers.NOT_A_TEST}"),
        ("    fn helper() {}\n", f"3 helper: {_NOT_RUNNABLE}"),
    ],
    ids=["a-const", "a-blank-line", "a-helper"],
)
def test_a_tag_does_not_skip_to_a_later_test(tmp_path: Path, between: str, why: str) -> None:
    source = (
        "mod conformance {\n    /// Conformance: N1\n"
        f"{between}    #[test]\n    fn later() {{}}\n}}\n"
    )
    problems = _tree_with(tmp_path, source)
    assert problems.rows_without_a_test == ["N1"]
    assert problems.markers_that_do_not_count == [f"crates/demo/tests/demo.rs:{why}"]


@pytest.mark.parametrize(
    "above",
    ["    #[ignore]\n", '    #[cfg(target_os = "macos")]\n'],
    ids=["ignore", "another-os"],
)
def test_an_attribute_above_the_tag_counts(tmp_path: Path, above: str) -> None:
    source = f"mod conformance {{\n{above}    /// Conformance: N1\n    #[test]\n    fn t() {{}}\n}}\n"
    assert _tree_with(tmp_path, source).rows_without_a_test == ["N1"]


@pytest.mark.parametrize(
    "trivia",
    [
        "\n",
        "    // a comment\n",
        "\n    /// more docs\n\n",
        "    /* a block\n       comment */\n",
    ],
    ids=["a-blank-line", "a-comment", "doc-lines-and-blank-lines", "a-block-comment"],
)
def test_an_attribute_across_trivia_above_the_tag_counts(tmp_path: Path, trivia: str) -> None:
    # Rust attaches an outer attribute to the next item across blank lines and comments.
    source = (
        "mod conformance {\n    fn helper() {}\n    #[ignore]\n"
        f"{trivia}    #[test]\n    /// Conformance: N1\n    fn t() {{}}\n}}\n"
    )
    assert _tree_with(tmp_path, source).rows_without_a_test == ["N1"]


def test_an_attribute_of_an_earlier_item_does_not_count(tmp_path: Path) -> None:
    source = (
        "mod conformance {\n    #[ignore]\n    fn helper() {}\n\n"
        "    #[test]\n    /// Conformance: N1\n    fn t() {}\n}\n"
    )
    assert not _tree_with(tmp_path, source).any()


@pytest.mark.parametrize(
    "attr",
    [
        '    #[doc = "Unlike #[ignore], this test runs"]\n',
        '    #[allow(clippy::ignored_unit_patterns, reason = "see #[ignore]")]\n',
    ],
    ids=["doc-value", "reason-value"],
)
def test_an_attribute_name_inside_a_value_is_not_that_attribute(
    tmp_path: Path, attr: str
) -> None:
    assert not _one_test(f"{attr}    #[test]\n", tmp=tmp_path).any()


def test_a_test_name_inside_a_value_does_not_make_a_test(tmp_path: Path) -> None:
    attrs = '    #[doc = "run it like a #[test]"]\n'
    assert _one_test(attrs, tmp=tmp_path).rows_without_a_test == ["N1"]


def _above_the_tag(tmp: Path, above: str) -> Problems:
    source = f"mod conformance {{\n{above}    /// Conformance: N1\n    fn t() {{}}\n}}\n"
    return _tree_with(tmp, source)


@pytest.mark.parametrize(
    "above",
    [
        "    #[allow(dead_code)]\n    /* #[test] */\n",
        "    #[allow(dead_code)]\n    /* outer /* #[test] */ still a comment */\n",
        "    #[allow(dead_code)]\n    /*\n     #[test]\n    */\n",
        "    #[allow(dead_code)] // #[test]\n",
    ],
    ids=["block-comment", "nested-block-comment", "multi-line-block-comment", "line-comment"],
)
def test_a_test_attribute_inside_a_comment_does_not_make_a_test(
    tmp_path: Path, above: str
) -> None:
    assert _above_the_tag(tmp_path, above).rows_without_a_test == ["N1"]


@pytest.mark.parametrize(
    "above",
    [
        "    #[test]\n    /* #[ignore] */\n",
        "    #[test]\n    /* outer /* inner */ #[ignore] */\n",
        "    #[test] /* #[ignore] */\n",
        "    #[test] // #[ignore]\n",
        '    #[test]\n    #[doc = r#"an "open quote #[ignore]"#]\n',
    ],
    ids=[
        "block-comment",
        "nested-block-comment",
        "same-line-block-comment",
        "line-comment",
        "raw-string-with-a-quote",
    ],
)
def test_an_ignore_inside_a_comment_or_raw_string_does_not_ignore_the_test(
    tmp_path: Path, above: str
) -> None:
    assert not _above_the_tag(tmp_path, above).any()


@pytest.mark.parametrize("rest", ["N1, n2", "N1, N2x", "N1 N2", "N1,"])
def test_a_tag_with_an_id_that_is_not_a_row_id_does_not_count(
    tmp_path: Path, rest: str
) -> None:
    source = f"mod conformance {{\n    /// Conformance: {rest}\n    #[test]\n    fn t() {{}}\n}}\n"
    problems = check(_tree(tmp_path, ["N1", "N2"], source))
    assert problems.rows_without_a_test == ["N1", "N2"]
    assert problems.markers_that_do_not_count == [
        f"crates/demo/tests/demo.rs:4 t: {rust_markers.BAD_ID}"
    ]


# --- which files are test targets -------------------------------------------------------------

_ONE = "mod conformance {\n    /// Conformance: N1\n    #[test]\n    fn t() {}\n}\n"


def _target_tree(tmp: Path, files: dict[str, str]) -> Problems:
    root = _tree(tmp, ["N1"], "")
    for rel, text in files.items():
        path = root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
    return check(root)


def test_a_tag_in_a_subdirectory_of_tests_does_not_count(tmp_path: Path) -> None:
    problems = _target_tree(tmp_path, {"crates/demo/tests/sub/a.rs": _ONE})
    assert problems.rows_without_a_test == ["N1"]
    assert problems.markers_that_do_not_count == [
        f"crates/demo/tests/sub/a.rs:4 t: {rust_markers.NOT_A_TARGET}"
    ]


def test_a_tag_in_a_target_without_a_harness_does_not_count(tmp_path: Path) -> None:
    manifest = '[package]\nname = "demo"\n\n[[test]]\nname = "demo"\nharness = false\n'
    files = {"crates/demo/Cargo.toml": manifest, "crates/demo/tests/demo.rs": _ONE}
    problems = _target_tree(tmp_path, files)
    assert problems.rows_without_a_test == ["N1"]
    assert problems.markers_that_do_not_count == [
        f"crates/demo/tests/demo.rs:4 t: {rust_markers.NO_HARNESS}"
    ]


def test_a_tag_in_a_crate_without_test_discovery_does_not_count(tmp_path: Path) -> None:
    manifest = '[package]\nname = "demo"\nautotests = false\n'
    files = {"crates/demo/Cargo.toml": manifest, "crates/demo/tests/demo.rs": _ONE}
    assert _target_tree(tmp_path, files).rows_without_a_test == ["N1"]


def test_every_marker_in_the_repository_counts() -> None:
    assert check(REPO, ungated=UNGATED).markers_that_do_not_count == []


# --- the nextest inventory --------------------------------------------------------------------


def _unlisted(tmp: Path, listing: str) -> list[str]:
    root = _tree(tmp, ["N1", "N2", "N3"], _MARKED)
    return unlisted(markers(root), listing, root)


def test_a_marked_test_listed_under_its_own_binary_is_found(tmp_path: Path) -> None:
    listing = (
        "demo::demo conformance::first\n"
        "demo::demo conformance::second_and_third::case_1_a\n"
    )
    assert _unlisted(tmp_path, listing) == []


def test_a_marked_test_listed_only_under_another_binary_is_missing(tmp_path: Path) -> None:
    listing = (
        "demo::other conformance::first\n"
        "demo::demo conformance::second_and_third::case_1_a\n"
    )
    assert _unlisted(tmp_path, listing) == ["crates/demo/tests/demo.rs:4 first"]


def test_a_marked_test_missing_from_the_list_is_reported(tmp_path: Path) -> None:
    assert _unlisted(tmp_path, "demo::demo conformance::first\n") == [
        "crates/demo/tests/demo.rs:11 second_and_third"
    ]


# --- a table that did not parse ---------------------------------------------------------------


def test_a_table_with_no_rows_is_a_problem(tmp_path: Path) -> None:
    assert check(_tree(tmp_path, [], "")).any()


def test_a_table_with_no_gated_rows_is_a_problem(tmp_path: Path) -> None:
    assert check(_tree(tmp_path, ["Z1"], "")).any()


def test_an_ungated_row_needs_no_test(tmp_path: Path) -> None:
    root = _tree(tmp_path, ["N1", "N2", "N3", "V9"], _MARKED)
    assert check(root, ungated=()).rows_without_a_test == ["V9"]
    assert not check(root, ungated=(Ungated("V9", "not run yet", "TBD-V9"),)).any()


def test_an_ungated_row_with_a_marker_is_reported(tmp_path: Path) -> None:
    root = _tree(tmp_path, ["N1", "N2", "N3"], _MARKED)
    problems = check(root, ungated=(Ungated("N1", "not proven", "TBD-N1"),))
    assert problems.ungated_rows_with_a_marker == ["N1"]


@pytest.mark.parametrize(
    ("entry", "why"),
    [
        (Ungated("N9", "a reason", "TBD-N9"), "the table has no such row"),
        (Ungated("Z1", "a reason", "TBD-Z1"), "the row is outside the gated families"),
        (Ungated("N4", "", "TBD-N4"), "the reason must be one non-empty line"),
        (Ungated("N4", "two\nlines", "TBD-N4"), "the reason must be one non-empty line"),
        (Ungated("N4", "a reason", "soon"), "`soon` is not a bead id"),
    ],
    ids=["unknown-row", "ungated-family", "no-reason", "two-lines", "no-bead"],
)
def test_a_bad_ungated_entry_is_reported(tmp_path: Path, entry: Ungated, why: str) -> None:
    root = _tree(tmp_path, ["N1", "N2", "N3", "N4", "Z1"], _MARKED)
    assert check(root, ungated=(entry,)).bad_ungated_entries == [f"{entry.row}: {why}"]


def test_a_row_listed_twice_as_ungated_is_reported(tmp_path: Path) -> None:
    root = _tree(tmp_path, ["N1", "N2", "N3", "N4"], _MARKED)
    entry = Ungated("N4", "a reason", "slopvac-8l4.13.94")
    assert check(root, ungated=(entry, entry)).bad_ungated_entries == [
        "N4: the row is listed twice"
    ]


def test_the_repository_ungated_list_is_valid_and_unmarked() -> None:
    problems = check(REPO, ungated=UNGATED)
    assert problems.bad_ungated_entries == []
    assert problems.ungated_rows_with_a_marker == []
