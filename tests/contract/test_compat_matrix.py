"""The committed 2.x compatibility matrix matches its generator and is complete."""

from __future__ import annotations

import importlib.util
import re
import sys
from pathlib import Path
from types import ModuleType

import pytest

ROOT = Path(__file__).resolve().parents[2]


def _load(name: str) -> ModuleType:
    """Load `scripts/contract/<name>.py` once, under its own name (dataclasses need that)."""
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / "contract" / f"{name}.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


rust_markers = _load("rust_markers")
compat = _load("compat_matrix")

OWNER = re.compile(r"^slopvac-[a-z0-9]+(\.\d+)+$")


@pytest.fixture(scope="module")
def rows() -> list[dict]:
    return compat.build()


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
    tags = compat.collect_tags(ROOT)
    problems = compat.tag_problems(rows, tags, compat.untagged_rust_tests(ROOT), compat.nested_rust_modules(ROOT))
    assert problems == []


def test_the_pending_rows_are_the_rows_of_pending_toml(rows):
    assert compat.pending_problems(rows, compat.load_pending()) == []


_PENDING_ROWS = [
    {"id": "opt:a", "disposition": "preserve", "owner": "slopvac-8l4.1", "test": "pending"},
    {"id": "opt:b", "disposition": "preserve", "owner": "slopvac-8l4.2", "test": ["x.rs::t"]},
    {"id": "opt:c", "disposition": "remove", "owner": "slopvac-8l4.3", "test": "n/a"},
]
_ENTRY_A = {"id": "opt:a", "owner": "slopvac-8l4.1"}


def test_a_pending_file_that_holds_only_its_header_is_an_empty_list(tmp_path):
    path = tmp_path / "pending.toml"
    path.write_text("# Preserve rows with no tagged test yet.\n#\n# Delete an entry once its row has one.\n", encoding="utf-8")
    assert compat.load_pending(path) == []


@pytest.mark.parametrize(
    "data",
    [
        # Text-mode reading would turn the bare carriage return into a newline.
        b"row = []\r",
        b'[[row]]\nid = "opt:a"\n',
        b'[[row]]\nid = 7\nowner = "slopvac-8l4.1"\n',
        b"row = 1\n",
        b'[[row]]\nid = "\xff"\nowner = "x"\n',
        b"rows = []\n",
        b'[[rows]]\nid = "opt:a"\nowner = "slopvac-8l4.1"\n',
    ],
    ids=["bare-cr", "row-without-owner", "non-string-id", "row-not-a-table", "not-utf8", "rows-key", "rows-table"],
)
def test_a_pending_list_the_release_gate_refuses_is_refused_here_too(tmp_path, data):
    path = tmp_path / "pending.toml"
    path.write_bytes(data)
    with pytest.raises((TypeError, ValueError)):
        compat.load_pending(path)


def test_an_empty_pending_list_is_valid_when_no_row_is_pending():
    tagged = [r for r in _PENDING_ROWS if r["test"] != "pending"]
    assert compat.pending_problems(tagged, []) == []


@pytest.mark.parametrize(
    ("entries", "problems"),
    [
        ([], ["opt:a is pending but not listed in pending.toml"]),
        (
            [_ENTRY_A, {"id": "opt:b", "owner": "slopvac-8l4.2"}],
            ["opt:b is listed in pending.toml but is not pending"],
        ),
        (
            [{"id": "opt:a", "owner": "slopvac-8l4.9"}],
            ["opt:a: pending.toml owner slopvac-8l4.9 differs from the matrix owner slopvac-8l4.1"],
        ),
        ([_ENTRY_A, _ENTRY_A], ["opt:a is listed twice in pending.toml"]),
    ],
    ids=["missing", "stale", "owner", "duplicate"],
)
def test_a_pending_list_that_differs_from_the_matrix_is_reported(entries, problems):
    assert compat.pending_problems(_PENDING_ROWS, entries) == problems


def test_a_pending_list_out_of_order_is_reported():
    rows = [
        {"id": "opt:a", "disposition": "preserve", "owner": "slopvac-8l4.1", "test": "pending"},
        {"id": "opt:d", "disposition": "preserve", "owner": "slopvac-8l4.4", "test": "pending"},
    ]
    entries = [{"id": "opt:d", "owner": "slopvac-8l4.4"}, _ENTRY_A]
    assert compat.pending_problems(rows, entries) == ["pending.toml is not sorted by id"]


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


def _write(root: Path, files: dict[str, str]) -> None:
    for name, text in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")


def _rust(tmp_path: Path, source: str, spec=COMPAT):
    _write(tmp_path, {"crates/demo/tests/demo.rs": source})
    return rust_markers.markers(tmp_path, spec)


def _preserve(body: str) -> str:
    """`body`, given at column 0, placed inside `mod compat { mod preserve { ... } }`."""
    inner = "".join(f"        {line}\n" if line else "\n" for line in body.splitlines())
    return f"mod compat {{\n    mod preserve {{\n{inner}    }}\n}}\n"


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


# --- which item a tag documents ---------------------------------------------------------------

_NOT_A_TEST = "the tag is not on a test function"


@pytest.mark.parametrize(
    "body",
    [
        "/// Compat: opt:a\nconst LIMIT: u32 = 1;\n\n#[test]\nfn t() {}",
        "/// Compat: opt:a\nstruct Fixture;\n\n#[test]\nfn t() {}",
        "/// Compat: opt:a\n\n#[test]\nfn t() {}",
    ],
    ids=["const", "struct", "blank-line"],
)
def test_a_tag_that_is_not_on_a_test_function_is_an_error_not_a_skip(tmp_path, body):
    found = _rust(tmp_path, _preserve(body))
    assert [(m.counts, m.why) for m in found] == [(False, _NOT_A_TEST)]


@pytest.mark.parametrize(
    "body",
    [
        "#[ignore]\n/// Compat: opt:a\n#[test]\nfn t() {}",
        '#[cfg(target_os = "macos")]\n/// Compat: opt:a\n#[test]\nfn t() {}',
    ],
    ids=["ignore-above-the-tag", "cfg-above-the-tag"],
)
def test_an_attribute_above_the_tag_still_applies_to_the_test(tmp_path, body):
    assert [m.counts for m in _rust(tmp_path, _preserve(body))] == [False]


@pytest.mark.parametrize(
    "body",
    [
        "/// Compat: opt:a\n/// More about the test.\n#[test]\nfn t() {}",
        "/// Compat: opt:a\n#[rstest]\n#[case::a(\n    1\n)]\nfn t(#[case] n: u32) {}",
        "#[test]\n/// Compat: opt:a\nfn t() {}",
        "/// Compat: opt:a\n// a plain comment\n#[test]\nfn t() {}",
    ],
    ids=["second-doc-line", "multi-line-attribute", "attribute-above-the-tag", "plain-comment"],
)
def test_a_tag_in_a_block_of_docs_and_attributes_counts(tmp_path, body):
    assert [m.counts for m in _rust(tmp_path, _preserve(body))] == [True]


@pytest.mark.parametrize("tag", ["/// Compat:", "/// Compat: , ,"], ids=["empty", "commas"])
def test_a_tag_with_no_row_id_is_reported_at_its_line(tmp_path, tag):
    _write(tmp_path, {"crates/demo/tests/demo.rs": _preserve(f"{tag}\n#[test]\nfn t() {{}}")})
    problems = compat.tag_problems(_ROWS, compat.rust_tags(tmp_path))
    assert problems == ["crates/demo/tests/demo.rs:3: the tag names no row id"]


def test_a_tag_that_cannot_count_is_reported_at_its_file_and_line(tmp_path):
    source = _preserve("/// Compat: opt:a\nconst LIMIT: u32 = 1;")
    _write(tmp_path, {"crates/demo/tests/demo.rs": source})
    assert compat.tag_problems(_ROWS, compat.rust_tags(tmp_path)) == [
        "crates/demo/tests/demo.rs:3: tag for opt:a does not count: the tag is not on a test function"
    ]


# --- which files are test targets -------------------------------------------------------------

_SUBDIR = (
    "the file is neither the root of a crates/<crate>/tests test target nor a module its root declares"
)
_NO_HARNESS = "the test target has no harness, so nextest cannot select its tests by name"


def test_a_tag_in_a_subdirectory_of_tests_does_not_count(tmp_path):
    _write(tmp_path, {"crates/demo/tests/sub/a.rs": _NESTED})
    found = rust_markers.markers(tmp_path, COMPAT)
    assert [(m.counts, m.why) for m in found] == [(False, _SUBDIR)]


def test_a_tag_in_a_target_without_a_harness_does_not_count(tmp_path):
    manifest = '[package]\nname = "demo"\n\n[[test]]\nname = "demo"\nharness = false\n'
    _write(tmp_path, {"crates/demo/Cargo.toml": manifest, "crates/demo/tests/demo.rs": _NESTED})
    found = rust_markers.markers(tmp_path, COMPAT)
    assert [(m.counts, m.why) for m in found] == [(False, _NO_HARNESS)]


def test_a_harness_free_target_does_not_affect_another_target(tmp_path):
    manifest = '[package]\nname = "demo"\n\n[[test]]\nname = "other"\nharness = false\n'
    _write(tmp_path, {"crates/demo/Cargo.toml": manifest, "crates/demo/tests/demo.rs": _NESTED})
    assert [m.counts for m in rust_markers.markers(tmp_path, COMPAT)] == [True]


def test_a_conformance_marker_in_a_subdirectory_does_not_count(tmp_path):
    source = "mod conformance {\n    /// Conformance: N1\n    #[test]\n    fn t() {}\n}\n"
    _write(tmp_path, {"crates/demo/tests/sub/a.rs": source})
    found = rust_markers.markers(tmp_path, rust_markers.CONFORMANCE)
    assert [(m.counts, m.why) for m in found] == [(False, _SUBDIR)]


_IT_MANIFEST = '[package]\nname = "demo"\nautotests = false\n\n[[test]]\nname = "it"\npath = "tests/it/main.rs"\n'


def _it_tree(tmp_path, main: str, files: dict[str, str]) -> None:
    files = {f"crates/demo/tests/it/{rel}": text for rel, text in files.items()}
    _write(tmp_path, {"crates/demo/Cargo.toml": _IT_MANIFEST, "crates/demo/tests/it/main.rs": main, **files})


def test_a_module_an_explicit_target_declares_counts_and_an_undeclared_sibling_does_not(tmp_path):
    main = "mod a;\nmod b;\nmacro_rules! later {\n    () => {\nmod c;\n    };\n}\nmacro_rules! paren (\n() => (\nmod d;\n)\n);\n"
    files = {"a.rs": _NESTED, "b/mod.rs": _NESTED, "c.rs": _NESTED, "d.rs": _NESTED, "e.rs": _NESTED}
    _it_tree(tmp_path, main, files)
    found = {m.path.relative_to(tmp_path).as_posix(): (m.counts, m.why) for m in rust_markers.markers(tmp_path, COMPAT)}
    assert found == {
        "crates/demo/tests/it/a.rs": (True, ""),
        "crates/demo/tests/it/b/mod.rs": (True, ""),
        "crates/demo/tests/it/c.rs": (False, _SUBDIR),
        "crates/demo/tests/it/d.rs": (False, _SUBDIR),
        "crates/demo/tests/it/e.rs": (False, _SUBDIR),
    }


def test_the_root_of_an_explicit_target_counts(tmp_path):
    _it_tree(tmp_path, _NESTED, {})
    assert [m.counts for m in rust_markers.markers(tmp_path, COMPAT)] == [True]


@pytest.mark.parametrize(
    "main",
    [
        '#[path = "c.rs"]\nmod a;\n',
        '#[cfg(windows)]\nmod a;\n',
        "// mod a;\n",
        "mod outer {\n    mod a;\n}\n",
    ],
    ids=["path-attribute", "cfg-not-linux", "commented-out", "nested-declaration"],
)
def test_a_module_declared_out_of_reach_does_not_count(tmp_path, main):
    _it_tree(tmp_path, main, {"a.rs": _NESTED})
    found = rust_markers.markers(tmp_path, COMPAT)
    assert [(m.counts, m.why) for m in found] == [(False, _SUBDIR)]


def test_a_module_of_a_target_without_a_harness_does_not_count(tmp_path):
    manifest = _IT_MANIFEST + "harness = false\n"
    _write(
        tmp_path,
        {
            "crates/demo/Cargo.toml": manifest,
            "crates/demo/tests/it/main.rs": "mod a;\n",
            "crates/demo/tests/it/a.rs": _NESTED,
        },
    )
    found = rust_markers.markers(tmp_path, COMPAT)
    assert [(m.counts, m.why) for m in found] == [(False, _SUBDIR)]


def test_an_unlisted_top_level_file_does_not_count_when_the_crate_turns_off_discovery(tmp_path):
    _it_tree(tmp_path, "mod a;\n", {})
    _write(tmp_path, {"crates/demo/tests/loose.rs": _NESTED})
    found = rust_markers.markers(tmp_path, COMPAT)
    assert [(m.counts, m.why) for m in found] == [(False, _NO_DISCOVERY)]


# --- a test without a tag ---------------------------------------------------------------------


def _untagged_source() -> str:
    body = (
        "/// Compat: opt:a\n#[test]\nfn tagged() {}\n\n"
        "#[test]\nfn untagged() {}\n\n"
        "#[test]\n#[ignore]\nfn skipped() {}\n\n"
        "fn helper() {}"
    )
    return _preserve(body) + "\n#[test]\nfn outside() {}\n"


def test_a_runnable_test_in_the_module_with_no_tag_is_listed(tmp_path):
    _write(tmp_path, {"crates/demo/tests/demo.rs": _untagged_source()})
    assert compat.untagged_rust_tests(tmp_path) == ["crates/demo/tests/demo.rs:8 untagged"]


def test_an_untagged_test_is_a_problem():
    problems = compat.tag_problems(_ROWS, [], ["crates/demo/tests/demo.rs:8 untagged"])
    assert problems == ["crates/demo/tests/demo.rs:8 untagged: the test has no `/// Compat:` tag"]


# --- the Python tag reader --------------------------------------------------------------------


_PYPROJECT = '[tool.pytest.ini_options]\ntestpaths = ["tests"]\n'


def _python(tmp_path: Path, source: str, name: str = "test_demo.py"):
    _write(tmp_path, {"pyproject.toml": _PYPROJECT, f"tests/{name}": source})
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


_SKIPS = {
    "skip": "@pytest.mark.skip",
    "skip-reason": '@pytest.mark.skip(reason="later")',
    "skipif": '@pytest.mark.skipif(sys.platform == "win32", reason="posix")',
    "xfail": "@pytest.mark.xfail",
}


@pytest.mark.parametrize("skip", _SKIPS.values(), ids=_SKIPS)
def test_a_skipped_python_test_does_not_count(tmp_path, skip):
    source = f"import sys\nimport pytest\n\n{_MARK}\n{skip}\ndef test_a():\n    pass\n"
    tags = _python(tmp_path, source)
    assert [(t.row, t.counts) for t in tags] == [("hook:slopvac", False)]
    assert tags[0].reason and tags[0].where == "tests/test_demo.py:4"


@pytest.mark.parametrize("skip", _SKIPS.values(), ids=_SKIPS)
def test_a_python_test_in_a_skipped_class_does_not_count(tmp_path, skip):
    source = (
        f"import sys\nimport pytest\n\n{skip}\nclass TestX:\n"
        f"    {_MARK}\n    def test_m(self):\n        pass\n"
    )
    assert [t.counts for t in _python(tmp_path, source)] == [False]


@pytest.mark.parametrize(
    "mark",
    ["pytest.mark.skip", "[pytest.mark.skip(reason='x')]", "pytest.mark.skipif(True, reason='x')"],
)
def test_a_python_test_in_a_module_with_a_skipping_pytestmark_does_not_count(tmp_path, mark):
    source = f"import pytest\n\npytestmark = {mark}\n\n{_MARK}\ndef test_a():\n    pass\n"
    assert [t.counts for t in _python(tmp_path, source)] == [False]


def test_a_later_pytestmark_assignment_that_clears_the_skip_lets_the_test_count(tmp_path):
    source = (
        "import pytest\n\npytestmark = pytest.mark.skip\npytestmark = []\n\n"
        f"{_MARK}\ndef test_a():\n    pass\n"
    )
    assert [t.counts for t in _python(tmp_path, source)] == [True]


def test_a_later_skipping_pytestmark_assignment_still_stops_the_test_counting(tmp_path):
    source = (
        "import pytest\n\npytestmark = []\npytestmark = pytest.mark.skip\n\n"
        f"{_MARK}\ndef test_a():\n    pass\n"
    )
    assert [t.counts for t in _python(tmp_path, source)] == [False]


@pytest.mark.parametrize(
    "mark",
    ["pytest.mark.skip", "[pytest.mark.skip(reason='x')]", "pytest.mark.xfail"],
)
def test_a_python_test_in_a_class_with_a_skipping_pytestmark_does_not_count(tmp_path, mark):
    source = (
        f"import pytest\n\nclass TestX:\n    pytestmark = {mark}\n\n"
        f"    {_MARK}\n    def test_m(self):\n        pass\n"
    )
    tags = _python(tmp_path, source)
    assert [t.counts for t in tags] == [False]
    assert tags[0].reason


def test_a_python_test_in_a_module_with_an_annotated_skipping_pytestmark_does_not_count(tmp_path):
    source = (
        "import pytest\n\npytestmark: pytest.MarkDecorator = pytest.mark.skip\n\n"
        f"{_MARK}\ndef test_a():\n    pass\n"
    )
    assert [t.counts for t in _python(tmp_path, source)] == [False]


def test_a_python_test_in_a_class_with_an_annotated_skipping_pytestmark_does_not_count(tmp_path):
    source = (
        "import pytest\n\nclass TestX:\n    pytestmark: pytest.MarkDecorator = pytest.mark.skip\n\n"
        f"    {_MARK}\n    def test_m(self):\n        pass\n"
    )
    assert [t.counts for t in _python(tmp_path, source)] == [False]


def test_a_python_test_that_calls_pytest_importorskip_still_counts(tmp_path):
    source = f'import pytest\n\n{_MARK}\ndef test_a():\n    pytest.importorskip("sys")\n'
    assert [t.counts for t in _python(tmp_path, source)] == [True]


def test_a_python_test_that_calls_pytest_skip_does_not_count(tmp_path):
    source = f'import pytest\n\n{_MARK}\ndef test_a():\n    pytest.skip("later")\n'
    assert [t.counts for t in _python(tmp_path, source)] == [False]


def test_a_python_test_with_an_unrelated_mark_still_counts(tmp_path):
    source = f"import pytest\n\n{_MARK}\n@pytest.mark.slow\ndef test_a():\n    pass\n"
    assert [t.counts for t in _python(tmp_path, source)] == [True]


@pytest.mark.parametrize(
    "param",
    [
        "pytest.param(1, marks=pytest.mark.skip)",
        "pytest.param(1, marks=[pytest.mark.xfail])",
        "pytest.param(1, marks=pytest.mark.skipif(True, reason='x'))",
    ],
)
def test_a_python_test_with_a_skipped_parameter_does_not_count(tmp_path, param):
    source = (
        f"import pytest\n\n{_MARK}\n@pytest.mark.parametrize('x', [0, {param}])\n"
        "def test_a(x):\n    pass\n"
    )
    assert [t.counts for t in _python(tmp_path, source)] == [False]


def test_a_skipped_parameter_in_an_unrelated_marker_does_not_skip_the_test(tmp_path):
    source = (
        f"import pytest\n\n{_MARK}\n"
        "@pytest.mark.other(pytest.param(1, marks=pytest.mark.skip))\n"
        "def test_a():\n    pass\n"
    )
    assert [t.counts for t in _python(tmp_path, source)] == [True]


def test_a_python_test_with_an_unskipped_parameter_still_counts(tmp_path):
    source = (
        f"import pytest\n\n{_MARK}\n"
        "@pytest.mark.parametrize('x', [pytest.param(1, marks=pytest.mark.slow), 2])\n"
        "def test_a(x):\n    pass\n"
    )
    assert [t.counts for t in _python(tmp_path, source)] == [True]


@pytest.mark.parametrize(
    "base",
    [
        "@pytest.mark.skip\nclass Base:\n    pass\n",
        "class Base:\n    pytestmark = pytest.mark.skip\n",
        "@pytest.mark.skip\nclass Root:\n    pass\n\nclass Base(Root):\n    pass\n",
    ],
    ids=["decorator", "pytestmark", "grandparent"],
)
def test_a_python_test_in_a_class_that_inherits_a_skip_does_not_count(tmp_path, base):
    source = (
        f"import pytest\n\n{base}\nclass TestX(Base):\n"
        f"    {_MARK}\n    def test_m(self):\n        pass\n"
    )
    assert [t.counts for t in _python(tmp_path, source)] == [False]


def test_a_nested_skipped_class_is_not_the_imported_base_of_a_test_class(tmp_path):
    source = (
        "import pytest\nfrom helpers import Base\n\nclass Helpers:\n"
        "    @pytest.mark.skip\n    class Base:\n        pass\n\n"
        f"class TestX(Base):\n    {_MARK}\n    def test_m(self):\n        pass\n"
    )
    assert [t.counts for t in _python(tmp_path, source)] == [True]


def test_a_later_redefinition_of_a_skipped_base_does_not_hide_the_skip(tmp_path):
    source = (
        "import pytest\n\n@pytest.mark.skip\nclass Base:\n    pass\n\n"
        f"class TestX(Base):\n    {_MARK}\n    def test_m(self):\n        pass\n\n"
        "class Base:\n    pass\n"
    )
    assert [t.counts for t in _python(tmp_path, source)] == [False]


def test_a_python_test_in_a_class_with_an_unskipped_base_still_counts(tmp_path):
    source = (
        f"import pytest\n\nclass Base:\n    pass\n\nclass TestX(Base):\n"
        f"    {_MARK}\n    def test_m(self):\n        pass\n"
    )
    assert [t.counts for t in _python(tmp_path, source)] == [True]


def test_a_skipped_python_tag_stops_the_build(tmp_path):
    rows = [{"id": "hook:slopvac", "disposition": "preserve", "source": "action.yml"}]
    source = f"import pytest\n\n{_MARK}\n@pytest.mark.skip\ndef test_a():\n    pass\n"
    problems = compat.tag_problems(rows, _python(tmp_path, source))
    assert len(problems) == 1
    assert "does not count" in problems[0] and "tests/test_demo.py:3" in problems[0]


def test_a_python_marker_that_is_not_on_a_function_is_an_error(tmp_path):
    source = 'import pytest\n\npytestmark = pytest.mark.compat("hook:slopvac")\n'
    with pytest.raises(ValueError, match="test_demo.py"):
        _python(tmp_path, source)


_MARK = '@pytest.mark.compat("hook:slopvac")'


@pytest.mark.parametrize(
    ("name", "source", "where"),
    [
        ("helper.py", f"import pytest\n\n{_MARK}\ndef test_a():\n    pass\n", r"tests/helper\.py:3"),
        ("test_demo.py", f"import pytest\n\n{_MARK}\ndef check_it():\n    pass\n", r"tests/test_demo\.py:3"),
        (
            "test_demo.py",
            f"import pytest\n\nclass Helper:\n    {_MARK}\n    def test_m(self):\n        pass\n",
            r"tests/test_demo\.py:4",
        ),
        (
            "test_demo.py",
            f"import pytest\n\nclass TestX:\n    {_MARK}\n    def helper(self):\n        pass\n",
            r"tests/test_demo\.py:4",
        ),
    ],
    ids=["file-name", "function-name", "class-name", "method-name"],
)
def test_a_mark_that_pytest_would_not_collect_is_an_error(tmp_path, name, source, where):
    with pytest.raises(ValueError, match=where):
        _python(tmp_path, source, name)


def test_a_file_that_ends_in_test_py_is_collected(tmp_path):
    source = f"import pytest\n\n{_MARK}\ndef test_a():\n    pass\n"
    assert [t.test for t in _python(tmp_path, source, "demo_test.py")] == ["tests/demo_test.py::test_a"]


def test_only_the_testpaths_of_pyproject_are_read(tmp_path):
    source = f"import pytest\n\n{_MARK}\ndef test_a():\n    pass\n"
    _write(
        tmp_path,
        {
            "pyproject.toml": '[tool.pytest.ini_options]\ntestpaths = ["packages/a/tests"]\n',
            "packages/a/tests/test_in.py": source,
            "packages/b/tests/test_out.py": source,
            "tests/test_out.py": source,
        },
    )
    assert [t.test for t in compat.python_tags(tmp_path)] == ["packages/a/tests/test_in.py::test_a"]


# --- build, from files ------------------------------------------------------------------------


def _tree_with_tags(tmp_path: Path) -> None:
    mark = '@pytest.mark.compat("action:input:min-score")'
    _write(
        tmp_path,
        {
            "pyproject.toml": _PYPROJECT,
            "crates/demo/tests/preserve.rs": _preserve("/// Compat: opt:lint:--category\n#[test]\nfn one() {}"),
            "tests/test_action.py": f"import pytest\n\n{mark}\ndef test_min_score():\n    pass\n",
        },
    )


def test_build_reads_the_rust_and_python_tags_of_a_tree(tmp_path):
    _tree_with_tags(tmp_path)
    built = {r["id"]: r["test"] for r in compat.build(root=tmp_path)}
    assert built["opt:lint:--category"] == ["crates/demo/tests/preserve.rs::compat::preserve::one"]
    assert built["action:input:min-score"] == ["tests/test_action.py::test_min_score"]
    assert built["opt:lint:--format"] == "pending"


def test_build_stops_on_a_test_that_has_no_tag(tmp_path):
    _tree_with_tags(tmp_path)
    _write(tmp_path, {"crates/demo/tests/more.rs": _preserve("#[test]\nfn bare() {}")})
    with pytest.raises(ValueError, match=r"crates/demo/tests/more\.rs:4 bare"):
        compat.build(root=tmp_path)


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


# --- the second review round ------------------------------------------------------------------

_NO_DISCOVERY = "the crate sets autotests = false and no [[test]] entry builds the file"

_BOTH = (
    "mod conformance {\n    /// Conformance: N1\n\n    #[test]\n    fn t() {}\n}\n\n"
    "mod compat {\n    mod preserve {\n        /// Compat: opt:a\n\n        #[test]\n        fn t() {}\n    }\n}\n"
)


def test_a_blank_line_after_a_tag_counts_for_neither_tag(tmp_path):
    _write(tmp_path, {"crates/demo/tests/demo.rs": _BOTH})
    conformance = rust_markers.markers(tmp_path, rust_markers.CONFORMANCE)
    preserve = rust_markers.markers(tmp_path, COMPAT)
    assert ([m.counts for m in conformance], [m.counts for m in preserve]) == ([False], [False])


def test_a_crate_that_turns_off_test_discovery_refuses_its_tags(tmp_path):
    manifest = '[package]\nname = "demo"\nautotests = false\n'
    _write(tmp_path, {"crates/demo/Cargo.toml": manifest, "crates/demo/tests/demo.rs": _NESTED})
    found = rust_markers.markers(tmp_path, COMPAT)
    assert [(m.counts, m.why) for m in found] == [(False, _NO_DISCOVERY)]


def test_a_mark_in_a_test_class_with_an_init_is_an_error(tmp_path):
    source = (
        "import pytest\n\nclass TestX:\n    def __init__(self):\n        pass\n\n"
        f"    {_MARK}\n    def test_m(self):\n        pass\n"
    )
    with pytest.raises(ValueError, match=r"tests/test_demo\.py:7"):
        _python(tmp_path, source)


def test_a_module_inside_preserve_is_listed(tmp_path):
    _write(tmp_path, {"crates/demo/tests/demo.rs": _preserve("mod inner {\n    #[test]\n    fn x() {}\n}")})
    assert compat.nested_rust_modules(tmp_path) == ["crates/demo/tests/demo.rs:3 inner"]


def test_a_nested_module_is_a_problem():
    problems = compat.tag_problems(_ROWS, [], [], ["crates/demo/tests/demo.rs:3 inner"])
    assert problems == [
        "crates/demo/tests/demo.rs:3 inner: a module inside mod compat { mod preserve { … } } "
        "hides its tests from the tag check"
    ]


def test_build_stops_on_a_module_inside_preserve(tmp_path):
    _tree_with_tags(tmp_path)
    _write(tmp_path, {"crates/demo/tests/more.rs": _preserve("mod inner {\n    #[test]\n    fn x() {}\n}")})
    with pytest.raises(ValueError, match=r"crates/demo/tests/more\.rs:3 inner"):
        compat.build(root=tmp_path)


@pytest.mark.parametrize(
    "case",
    ['#[case("[")]', "#[case('[')]", '#[case("a\\"[")]'],
    ids=["string", "char", "escaped-quote"],
)
def test_a_bracket_inside_a_literal_does_not_end_the_attribute_block(tmp_path, case):
    body = f"/// Compat: opt:a\n#[rstest]\n{case}\nfn t(#[case] s: &str) {{}}"
    assert [m.counts for m in _rust(tmp_path, _preserve(body))] == [True]


@pytest.mark.parametrize("entry", ["packages/*/tests", "tests?", "tests[0]", "missing"])
def test_a_testpaths_entry_that_is_not_a_plain_directory_is_an_error(tmp_path, entry):
    pyproject = f'[tool.pytest.ini_options]\ntestpaths = ["{entry}"]\n'
    _write(tmp_path, {"pyproject.toml": pyproject, "tests/test_demo.py": "def test_a():\n    pass\n"})
    with pytest.raises(ValueError, match="testpaths"):
        compat.python_tags(tmp_path)
