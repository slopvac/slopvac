"""The committed 2.x compatibility matrix matches its generator and is complete."""

from __future__ import annotations

import importlib.util
import re
import sys
import tomllib
from pathlib import Path
from types import ModuleType

import pytest

ROOT = Path(__file__).resolve().parents[2]


def _load(name: str) -> ModuleType:
    """Load `scripts/contract/<name>.py` once, under its own name (dataclasses need that)."""
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / "contract" / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


rust_markers = _load("rust_markers")
compat = _load("compat_matrix")

OWNER = re.compile(r"^slopvac-8l4(\.\d+)+$")


@pytest.fixture(scope="module")
def rows() -> list[dict]:
    return compat.build()


def test_committed_files_equal_regenerated_output(rows):
    assert compat.MATRIX_JSON.read_text(encoding="utf-8") == compat.render_json(rows)
    assert compat.MATRIX_MD.read_text(encoding="utf-8") == compat.render_md(rows)


def test_every_row_has_disposition_and_owner(rows):
    bad = []
    for row in rows:
        if row["disposition"] not in compat.VALID_DISPOSITIONS:
            bad.append(f"{row['id']}: disposition {row['disposition']!r}")
        if not OWNER.match(row["owner"]):
            bad.append(f"{row['id']}: owner {row['owner']!r}")
        if not row["note"]:
            bad.append(f"{row['id']}: empty note")
    assert not bad, bad


def test_no_orphan_disposition_keys():
    source_ids = {r["id"] for r in compat.source_rows()}
    orphans = [
        key
        for key in compat.load_dispositions()
        if key not in source_ids and not key.startswith(compat.BEHAVIOR_PREFIX)
    ]
    assert not orphans


# --- the repository's tags and the pending list ----------------------------------------------


def test_non_preserve_rows_are_not_applicable(rows):
    assert all(r["test"] == "n/a" for r in rows if r["disposition"] != "preserve")


def test_every_tag_names_a_known_preserve_row_of_the_right_kind(rows):
    assert compat.tag_problems(rows, compat.collect_tags(ROOT)) == []


def test_the_pending_rows_are_the_rows_of_pending_toml(rows):
    pending = {r["id"]: r["owner"] for r in rows if r["test"] == "pending"}
    entries = tomllib.loads(compat.PENDING.read_text(encoding="utf-8"))["row"]
    listed = [e["id"] for e in entries]
    assert len(listed) == len(set(listed)), "pending.toml repeats a row"
    assert listed == sorted(listed), "pending.toml is not sorted by id"
    assert set(listed) == set(pending)
    assert {e["id"]: e["owner"] for e in entries} == pending


def test_a_tagged_row_lists_its_tests_and_an_untagged_row_reads_pending():
    tags = [
        compat.Tagged("opt:lint:--category", "rust", "crates/a/tests/b.rs::compat::preserve::t2", True),
        compat.Tagged("opt:lint:--category", "rust", "crates/a/tests/b.rs::compat::preserve::t1", True),
    ]
    built = {r["id"]: r["test"] for r in compat.build(tags)}
    assert built["opt:lint:--category"] == [
        "crates/a/tests/b.rs::compat::preserve::t1",
        "crates/a/tests/b.rs::compat::preserve::t2",
    ]
    assert built["opt:lint:--format"] == "pending"


def test_a_tag_that_does_not_count_stops_the_build():
    tags = [compat.Tagged("opt:lint:--format", "rust", "crates/a/tests/b.rs::compat::preserve::skipped", False)]
    with pytest.raises(ValueError, match="tag for opt:lint:--format does not count"):
        compat.build(tags)


def test_a_row_with_tests_renders_them_in_the_markdown_cell():
    rows = [
        {
            "id": "opt:a",
            "disposition": "preserve",
            "note": "n",
            "owner": "slopvac-8l4.1",
            "test": ["x.rs::t1", "y.py::t2"],
        }
    ]
    assert "| slopvac-8l4.1 | x.rs::t1, y.py::t2 |" in compat.render_md(rows)


# --- the Rust tag reader, on trees built here -------------------------------------------------

COMPAT = rust_markers.COMPAT


def _rust(tmp_path: Path, source: str):
    tests = tmp_path / "crates/demo/tests"
    tests.mkdir(parents=True)
    (tests / "demo.rs").write_text(source, encoding="utf-8")
    return rust_markers.markers(tmp_path, COMPAT)


def _summary(found) -> list[tuple]:
    return [(m.test, m.line, m.ids, m.counts) for m in found]


_NESTED = """\
mod compat {
    mod preserve {
        /// Compat: opt:lint:--category
        #[test]
        fn one() {}
    }
}
"""


def test_a_tag_in_the_nested_module_counts(tmp_path):
    assert _summary(_rust(tmp_path, _NESTED)) == [("one", 5, ("opt:lint:--category",), True)]


@pytest.mark.parametrize(
    "source",
    [
        "mod compat {\n    /// Compat: opt:a\n    #[test]\n    fn t() {}\n}\n",
        "mod preserve {\n    /// Compat: opt:a\n    #[test]\n    fn t() {}\n}\n",
        "mod conformance {\n    /// Compat: opt:a\n    #[test]\n    fn t() {}\n}\n",
        "mod compat {\n    mod other {\n        /// Compat: opt:a\n        #[test]\n        fn t() {}\n    }\n}\n",
        "/// Compat: opt:a\n#[test]\nfn t() {}\n",
    ],
    ids=["outer-only", "inner-only", "conformance", "sibling", "none"],
)
def test_a_tag_outside_mod_compat_mod_preserve_does_not_count(tmp_path, source):
    assert [m.counts for m in _rust(tmp_path, source)] == [False]


def test_an_ignored_test_does_not_count(tmp_path):
    source = _NESTED.replace("        #[test]\n", "        #[test]\n        #[ignore]\n")
    assert [m.counts for m in _rust(tmp_path, source)] == [False]


@pytest.mark.parametrize(
    "source",
    [
        _NESTED.replace("        #[test]\n", '        #[cfg(target_os = "macos")]\n        #[test]\n'),
        _NESTED.replace("    mod preserve {", '    #[cfg(not(target_os = "linux"))]\n    mod preserve {'),
        "#[cfg(windows)]\n" + _NESTED,
    ],
    ids=["on-the-test", "on-the-inner-module", "on-the-outer-module"],
)
def test_a_cfg_that_excludes_linux_does_not_count(tmp_path, source):
    assert [m.counts for m in _rust(tmp_path, source)] == [False]


def test_a_cfg_for_linux_counts(tmp_path):
    source = _NESTED.replace("        #[test]\n", '        #[cfg(target_os = "linux")]\n        #[test]\n')
    assert [m.counts for m in _rust(tmp_path, source)] == [True]


def test_one_line_can_name_two_rows_and_a_row_can_hold_a_space(tmp_path):
    source = _NESTED.replace("opt:lint:--category", "behavior:setup-root,  cmd:rules list ")
    assert [m.ids for m in _rust(tmp_path, source)] == [("behavior:setup-root", "cmd:rules list")]


# --- the Python tag reader --------------------------------------------------------------------


def _python(tmp_path: Path, source: str):
    tests = tmp_path / "tests"
    tests.mkdir()
    (tests / "test_demo.py").write_text(source, encoding="utf-8")
    return compat.python_tags(tmp_path)


def test_a_python_marker_with_several_ids_tags_each_row(tmp_path):
    source = (
        "import pytest\n\n"
        '@pytest.mark.compat("action:input:config", "hook:slopvac")\n'
        "def test_a():\n    pass\n\n"
        "def test_unmarked():\n    pass\n"
    )
    assert sorted((t.row, t.kind, t.test, t.counts) for t in _python(tmp_path, source)) == [
        ("action:input:config", "python", "tests/test_demo.py::test_a", True),
        ("hook:slopvac", "python", "tests/test_demo.py::test_a", True),
    ]


def test_a_python_marker_on_a_method_names_its_class(tmp_path):
    source = (
        "import pytest\n\nclass TestX:\n"
        '    @pytest.mark.compat("hook:slopvac")\n    def test_m(self):\n        pass\n'
    )
    assert [t.test for t in _python(tmp_path, source)] == ["tests/test_demo.py::TestX::test_m"]


def test_a_python_marker_that_is_not_on_a_function_is_an_error(tmp_path):
    source = 'import pytest\n\npytestmark = pytest.mark.compat("hook:slopvac")\n'
    with pytest.raises(ValueError, match="test_demo.py"):
        _python(tmp_path, source)


# --- which tags fit which rows ----------------------------------------------------------------

_ROWS = [
    {"id": "opt:a", "source": "click", "disposition": "preserve"},
    {"id": "opt:b", "source": "click", "disposition": "migrate"},
    {"id": "action:input:x", "source": "action.yml", "disposition": "preserve"},
    {"id": "hook:h", "source": ".pre-commit-hooks.yaml", "disposition": "preserve"},
    {"id": "behavior:uvx-install", "source": "behavior", "disposition": "preserve"},
    {"id": "behavior:other", "source": "behavior", "disposition": "preserve"},
]


def _tag(row: str, kind: str, test: str = "t", counts: bool = True):
    return compat.Tagged(row, kind, test, counts)


def test_tags_of_the_right_kind_have_no_problems():
    tags = [
        _tag("opt:a", "rust"),
        _tag("action:input:x", "python"),
        _tag("hook:h", "python"),
        _tag("behavior:uvx-install", "python"),
        _tag("behavior:other", "rust"),
    ]
    assert compat.tag_problems(_ROWS, tags) == []


@pytest.mark.parametrize(
    ("tag", "message"),
    [
        (_tag("opt:zzz", "rust", "r.rs::t"), "r.rs::t: unknown row opt:zzz"),
        (_tag("opt:b", "rust", "r.rs::t"), "r.rs::t: opt:b is not a preserve row"),
        (_tag("opt:a", "python", "p.py::t"), "p.py::t: opt:a needs a rust tag"),
        (_tag("action:input:x", "rust", "r.rs::t"), "r.rs::t: action:input:x needs a python tag"),
        (_tag("hook:h", "rust", "r.rs::t"), "r.rs::t: hook:h needs a python tag"),
        (_tag("behavior:uvx-install", "rust", "r.rs::t"), "r.rs::t: behavior:uvx-install needs a python tag"),
        (_tag("behavior:other", "python", "p.py::t"), "p.py::t: behavior:other needs a rust tag"),
        (_tag("opt:a", "rust", "r.rs::t", counts=False), "r.rs::t: tag for opt:a does not count"),
    ],
)
def test_a_tag_that_does_not_fit_is_reported(tag, message):
    assert compat.tag_problems(_ROWS, [tag]) == [message]
