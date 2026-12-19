"""The credited compat tests match what nextest lists and what pytest collects.

`scripts/contract/compat_matrix.py` reads the `/// Compat:` doc lines and the `compat` marks from
source. The release gate runs `cargo nextest run -E 'test(/^compat::preserve/)'` and
`python3 -m pytest -m compat`. Source reading cannot know every shape those tools select, so this
check asks them. A credited test the inventory does not show fails, and so does a selected test
that carries no tag.

The Rust side builds the workspace, so it runs in CI (`SLOPVAC_REQUIRE_NEXTEST`, set in the pytest
job) and skips elsewhere, unless `SLOPVAC_COMPAT_LIST` names a saved listing. The Python side
always runs.
"""

from __future__ import annotations

import importlib.util
import os
import subprocess
import sys
from collections.abc import Callable, Mapping
from pathlib import Path
from types import ModuleType, SimpleNamespace
from typing import Any

import pytest

ROOT = Path(__file__).resolve().parents[2]
FILTER = "test(/^compat::preserve/)"


def _load(name: str) -> ModuleType:
    if name in sys.modules:
        return sys.modules[name]
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / "contract" / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


compat = _load("compat_matrix")
Tagged = compat.Tagged

# --- the inventories --------------------------------------------------------------------------


def _nextest_listing(env: Mapping[str, str] = os.environ, run: Callable[..., Any] = subprocess.run) -> str:
    """The nextest listing of the gate filter, a skip off CI, or a failure on CI.

    `SLOPVAC_REQUIRE_NEXTEST` makes the check run nextest, and a missing nextest or a failed list
    then fails. Without it, `SLOPVAC_COMPAT_LIST` names a saved listing, and with neither the
    check skips.
    """
    saved = env.get("SLOPVAC_COMPAT_LIST")
    required = bool(env.get("SLOPVAC_REQUIRE_NEXTEST"))
    if saved and not required:
        return Path(saved).read_text(encoding="utf-8")
    if not required:
        pytest.skip("set SLOPVAC_REQUIRE_NEXTEST, or SLOPVAC_COMPAT_LIST to a saved listing")
    try:
        done = run(
            ["cargo", "nextest", "list", "--locked", "--workspace", "-E", FILTER, "--message-format", "oneline"],
            cwd=ROOT, capture_output=True, text=True, check=True, timeout=1500,
        )
    except (OSError, subprocess.SubprocessError) as error:
        pytest.fail(f"the nextest listing of the gate filter failed: {type(error).__name__}")
    return done.stdout


def _pytest_collection(run: Callable[..., Any] = subprocess.run) -> str:
    """The `pytest --collect-only -q -m compat` listing, as the gate selects it."""
    done = run(
        [sys.executable, "-m", "pytest", "--collect-only", "-q", "-m", "compat", "-p", "no:cacheprovider"],
        cwd=ROOT, capture_output=True, text=True, timeout=600,
    )
    # Exit 5 means the selection matched no test, which is a valid inventory.
    if done.returncode not in (0, 5):
        pytest.fail(f"pytest --collect-only exited {done.returncode}:\n{done.stdout[-2000:]}")
    return done.stdout


def test_every_credited_rust_test_is_in_the_nextest_list_and_every_listed_test_is_tagged() -> None:
    problems = compat.rust_inventory_problems(compat.rust_tags(ROOT), _nextest_listing(), ROOT)
    assert problems == []


def test_every_credited_python_test_is_collected_and_every_collected_test_is_tagged() -> None:
    problems = compat.python_inventory_problems(compat.python_tags(ROOT), _pytest_collection())
    assert problems == []


# --- the runners ------------------------------------------------------------------------------


def _no_nextest(argv: list[str], **_: Any) -> Any:
    raise FileNotFoundError(argv[0])


def test_required_mode_fails_without_nextest_even_when_a_saved_listing_exists(tmp_path: Path) -> None:
    saved = tmp_path / "list.txt"
    saved.write_text("demo::demo compat::preserve::first\n", encoding="utf-8")
    env = {"SLOPVAC_REQUIRE_NEXTEST": "1", "SLOPVAC_COMPAT_LIST": str(saved)}
    with pytest.raises(pytest.fail.Exception):
        _nextest_listing(env, _no_nextest)


def test_a_saved_listing_is_read_when_nextest_is_not_required(tmp_path: Path) -> None:
    saved = tmp_path / "list.txt"
    saved.write_text("demo::demo compat::preserve::first\n", encoding="utf-8")
    assert _nextest_listing({"SLOPVAC_COMPAT_LIST": str(saved)}, _no_nextest).startswith("demo::demo")


def test_the_listing_uses_the_gate_filter_and_the_lock_file() -> None:
    calls: list[list[str]] = []

    def run(argv: list[str], **_: Any) -> Any:
        calls.append(argv)
        return SimpleNamespace(stdout="")

    _nextest_listing({"SLOPVAC_REQUIRE_NEXTEST": "1"}, run)
    assert "--locked" in calls[0]
    assert calls[0][calls[0].index("-E") + 1] == FILTER


def test_the_gate_filter_is_the_one_the_release_gate_runs() -> None:
    spec = importlib.util.spec_from_file_location("release_gate_for_compat", ROOT / "scripts" / "release_gate.py")
    gate = importlib.util.module_from_spec(spec)
    sys.modules["release_gate_for_compat"] = gate
    spec.loader.exec_module(gate)
    assert gate.TRUSTED_COMMANDS["compat-preserve"][-1] == FILTER


def test_a_pytest_collection_that_errors_fails() -> None:
    def run(argv: list[str], **_: Any) -> Any:
        return SimpleNamespace(returncode=2, stdout="ERROR collecting tests/x.py\n")

    with pytest.raises(pytest.fail.Exception):
        _pytest_collection(run)


def test_a_pytest_collection_that_selects_nothing_is_an_empty_inventory() -> None:
    def run(argv: list[str], **_: Any) -> Any:
        return SimpleNamespace(returncode=5, stdout="")

    assert _pytest_collection(run) == ""


# --- the Rust cross-check, on trees built here -----------------------------------------------


def _write(root: Path, files: dict[str, str]) -> None:
    for name, text in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")


def _manifest(package: str = "demo", extra: str = "") -> str:
    return f'[package]\nname = "{package}"\nversion = "0.0.0"\n{extra}'


def _rust(name: str, counts: bool = True) -> Tagged:
    return Tagged("opt:lint:--category", "rust", f"crates/demo/tests/preserve.rs::compat::preserve::{name}", counts)


def _rust_problems(root: Path, tags: list[Tagged], listing: str) -> list[str]:
    return compat.rust_inventory_problems(tags, listing, root)


def test_a_credited_test_in_the_listing_is_clean(tmp_path: Path) -> None:
    _write(tmp_path, {"crates/demo/Cargo.toml": _manifest()})
    assert _rust_problems(tmp_path, [_rust("one")], "demo::preserve compat::preserve::one\n") == []


def test_a_credited_test_missing_from_the_listing_is_reported(tmp_path: Path) -> None:
    _write(tmp_path, {"crates/demo/Cargo.toml": _manifest()})
    problems = _rust_problems(tmp_path, [_rust("one")], "")
    assert len(problems) == 1 and "one" in problems[0] and "not in the nextest list" in problems[0]


def test_a_test_listed_under_another_binary_does_not_credit(tmp_path: Path) -> None:
    _write(tmp_path, {"crates/demo/Cargo.toml": _manifest()})
    problems = _rust_problems(tmp_path, [_rust("one")], "demo::other compat::preserve::one\n")
    assert any("not in the nextest list" in p for p in problems)


def test_a_required_features_target_is_not_in_the_listing(tmp_path: Path) -> None:
    # nextest lists without the feature, so the gate never runs the test. Source reading credits it.
    manifest = _manifest(extra='[[test]]\nname = "preserve"\nrequired-features = ["x"]\n[features]\nx = []\n')
    _write(tmp_path, {"crates/demo/Cargo.toml": manifest})
    assert _rust_problems(tmp_path, [_rust("one")], "")


def test_a_renamed_test_target_is_listed_under_its_target_name(tmp_path: Path) -> None:
    manifest = _manifest(extra='[[test]]\nname = "renamed"\npath = "tests/preserve.rs"\n')
    _write(tmp_path, {"crates/demo/Cargo.toml": manifest})
    assert _rust_problems(tmp_path, [_rust("one")], "demo::renamed compat::preserve::one\n") == []


def test_the_binary_uses_the_package_name_not_the_directory(tmp_path: Path) -> None:
    _write(tmp_path, {"crates/demo/Cargo.toml": _manifest("demo-pkg")})
    assert _rust_problems(tmp_path, [_rust("one")], "demo-pkg::preserve compat::preserve::one\n") == []


def test_a_parametrised_case_matches_its_test(tmp_path: Path) -> None:
    _write(tmp_path, {"crates/demo/Cargo.toml": _manifest()})
    listing = "demo::preserve compat::preserve::one::case_1_a\ndemo::preserve compat::preserve::one::case_2_b\n"
    assert _rust_problems(tmp_path, [_rust("one")], listing) == []


def test_a_listed_test_without_a_tag_is_reported(tmp_path: Path) -> None:
    _write(tmp_path, {"crates/demo/Cargo.toml": _manifest()})
    listing = "demo::preserve compat::preserve::one\ndemo::preserve compat::preserve::two\n"
    problems = _rust_problems(tmp_path, [_rust("one")], listing)
    assert len(problems) == 1 and "two" in problems[0] and "no `/// Compat:` tag" in problems[0]


def test_a_listed_test_in_a_nested_module_without_a_tag_is_reported(tmp_path: Path) -> None:
    _write(tmp_path, {"crates/demo/Cargo.toml": _manifest()})
    problems = _rust_problems(tmp_path, [], "demo::preserve compat::preserve::inner::deep\n")
    assert any("inner::deep" in p for p in problems)


def test_a_listed_test_in_a_library_binary_without_a_tag_is_reported(tmp_path: Path) -> None:
    problems = _rust_problems(tmp_path, [], "demo compat::preserve::lib_test\n")
    assert any("lib_test" in p for p in problems)


def test_a_tag_that_does_not_count_still_marks_its_listed_test_as_tagged(tmp_path: Path) -> None:
    # The tag problem is reported by `tag_problems`; the inventory only checks for a missing tag.
    _write(tmp_path, {"crates/demo/Cargo.toml": _manifest()})
    assert _rust_problems(tmp_path, [_rust("one", counts=False)], "demo::preserve compat::preserve::one\n") == []


def test_the_summary_lines_of_a_listing_are_not_tests(tmp_path: Path) -> None:
    _write(tmp_path, {"crates/demo/Cargo.toml": _manifest()})
    assert _rust_problems(tmp_path, [], "\n") == []


# --- the Python cross-check -------------------------------------------------------------------


def _py(test: str, counts: bool = True) -> Tagged:
    return Tagged("action:input:annotate", "python", test, counts)


def test_a_collected_credited_test_is_clean() -> None:
    tags = [_py("tests/test_a.py::test_one")]
    assert compat.python_inventory_problems(tags, "tests/test_a.py::test_one\n\n1/9 tests collected\n") == []


def test_a_credited_test_that_is_not_collected_is_reported() -> None:
    problems = compat.python_inventory_problems([_py("tests/test_a.py::test_one")], "")
    assert len(problems) == 1 and "not collected" in problems[0]


def test_a_collected_test_without_a_tag_is_reported() -> None:
    # A bare `@pytest.mark.compat` or a `pytestmark` selects the test and names no row.
    problems = compat.python_inventory_problems([], "tests/test_a.py::TestX::test_bare\n")
    assert len(problems) == 1 and "test_bare" in problems[0] and "no `compat` row" in problems[0]


def test_a_parametrised_case_matches_its_test_in_python() -> None:
    tags = [_py("tests/test_a.py::test_one")]
    assert compat.python_inventory_problems(tags, "tests/test_a.py::test_one[a]\ntests/test_a.py::test_one[b]\n") == []


def test_a_tag_that_does_not_count_still_marks_its_collected_test_as_tagged() -> None:
    tags = [_py("tests/test_a.py::test_one", counts=False)]
    assert compat.python_inventory_problems(tags, "tests/test_a.py::test_one\n") == []


def test_a_summary_and_warning_lines_are_not_tests() -> None:
    out = "\n=== warnings summary ===\nsome warning: here\n\nno tests collected (1 deselected) in 0.01s\n"
    assert compat.python_inventory_problems([], out) == []
