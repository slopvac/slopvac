"""Generate the 2.x compatibility matrix.

Rows come from the 2.x click tree (``slopvac.cli:main``),
``sources/action-2x.yml`` (a frozen copy of the 2.x Action) and
``sources/pre-commit-hooks-2x.yaml`` (a frozen copy of the 2.x hooks file). Behaviour
rows exist only in ``dispositions.toml``. The Action rows keep the label ``action.yml``.
The hand-written dispositions supply the disposition, note and owner per row.

    uv run python scripts/contract/compat_matrix.py          # rewrite the files
    uv run python scripts/contract/compat_matrix.py --check  # exit 1 when stale
"""

from __future__ import annotations

import argparse
import ast
import fnmatch
import importlib.util
import json
import sys
import tomllib
from collections.abc import Sequence
from pathlib import Path
from typing import NamedTuple

import click
import yaml

ROOT = Path(__file__).resolve().parents[2]
COMPAT = ROOT / "docs" / "contract" / "compat"
DISPOSITIONS = COMPAT / "dispositions.toml"
MATRIX_JSON = COMPAT / "matrix.json"
MATRIX_MD = COMPAT / "matrix.md"
PENDING = COMPAT / "pending.toml"

VALID_DISPOSITIONS = ("preserve", "migrate", "remove")
SOURCE_PREFIXES = ("cmd:", "opt:", "action:input:", "action:output:", "hook:")
BEHAVIOR_PREFIX = "behavior:"


def _param_row(command_path: str, param: click.Parameter) -> dict:
    is_arg = isinstance(param, click.Argument)
    key = param.name if is_arg else max(param.opts, key=len)
    detail = {"kind": "argument" if is_arg else "option"}
    if isinstance(param.type, click.Choice):
        detail["choices"] = list(param.type.choices)
    if not is_arg and getattr(param, "is_flag", False):
        detail["flag"] = True
    return {
        "id": f"opt:{command_path}:{key}",
        "source": "click",
        "summary": " ".join([*param.opts, *param.secondary_opts]) or str(param.name),
        "detail": detail,
    }


def click_rows() -> list[dict]:
    from slopvac.cli import main

    rows: list[dict] = []

    def walk(command: click.Command, path: str) -> None:
        rows.append(
            {
                "id": f"cmd:{path}",
                "source": "click",
                "summary": f"slopvac {path}".replace("slopvac root", "slopvac"),
                "detail": {},
            }
        )
        for param in command.params:
            rows.append(_param_row(path, param))
        if isinstance(command, click.Group):
            for name, sub in command.commands.items():
                walk(sub, name if path == "root" else f"{path} {name}")

    walk(main, "root")
    return rows


def action_rows() -> list[dict]:
    data = yaml.safe_load(
        (COMPAT / "sources" / "action-2x.yml").read_text(encoding="utf-8")
    )
    rows = []
    for name, spec in data.get("inputs", {}).items():
        rows.append(
            {
                "id": f"action:input:{name}",
                "source": "action.yml",
                "summary": name,
                "detail": {"default": spec.get("default")},
            }
        )
    for name in data.get("outputs", {}):
        rows.append(
            {
                "id": f"action:output:{name}",
                "source": "action.yml",
                "summary": name,
                "detail": {},
            }
        )
    return rows


def hook_rows() -> list[dict]:
    hooks = yaml.safe_load(
        (ROOT / "docs/contract/compat/sources/pre-commit-hooks-2x.yaml").read_text(
            encoding="utf-8"
        )
    )
    return [
        {
            "id": f"hook:{h['id']}",
            "source": ".pre-commit-hooks.yaml",
            "summary": h["entry"],
            "detail": {},
        }
        for h in hooks
    ]


def load_dispositions() -> dict[str, dict]:
    return tomllib.loads(DISPOSITIONS.read_text(encoding="utf-8"))


def source_rows() -> list[dict]:
    return click_rows() + action_rows() + hook_rows()


class Tagged(NamedTuple):
    """One tag on one test: the row it proves, the kind of test, and the test's name.

    `where` is the `path:line` of the tag and `reason` says why a tag does not count. Both are
    empty for a tag made by hand. A tag with no row id has an empty `row`.
    """

    row: str
    kind: str  # "rust" or "python"
    test: str
    counts: bool
    where: str = ""
    reason: str = ""


# Rows proven by a pytest test, not a Rust one: the Action and the hook have no Rust code, and
# the uvx install is a packaging behaviour.
PYTHON_SOURCES = ("action.yml", ".pre-commit-hooks.yaml")
PYTHON_ROWS = ("behavior:uvx-install",)
# pytest's default `python_files`; the repository config sets no override.
_PYTHON_FILES = ("test_*.py", "*_test.py")


def _load_rust_markers():
    if "rust_markers" in sys.modules:
        return sys.modules["rust_markers"]
    spec = importlib.util.spec_from_file_location(
        "rust_markers", Path(__file__).with_name("rust_markers.py")
    )
    module = importlib.util.module_from_spec(spec)
    sys.modules["rust_markers"] = module
    spec.loader.exec_module(module)
    return module


def _is_compat_mark(node: ast.AST) -> bool:
    """True for a call of `pytest.mark.compat(...)`."""
    func = node.func if isinstance(node, ast.Call) else None
    return (
        isinstance(func, ast.Attribute)
        and func.attr == "compat"
        and isinstance(func.value, ast.Attribute)
        and func.value.attr == "mark"
        and isinstance(func.value.value, ast.Name)
        and func.value.value.id == "pytest"
    )


_SKIP_MARKS = ("skip", "skipif", "xfail")


def _is_pytest_attr(node: ast.AST, *names: str) -> bool:
    """True for `pytest.<names...>` read as a dotted attribute chain."""
    for name in reversed(names):
        if not (isinstance(node, ast.Attribute) and node.attr == name):
            return False
        node = node.value
    return isinstance(node, ast.Name) and node.id == "pytest"


def _skip_mark(node: ast.AST) -> str:
    """The name of the skip mark in a decorator or `pytestmark` value, or an empty string."""
    nodes = node.elts if isinstance(node, (ast.List, ast.Tuple)) else [node]
    for item in nodes:
        item = item.func if isinstance(item, ast.Call) else item
        for mark in _SKIP_MARKS:
            if _is_pytest_attr(item, "mark", mark):
                return f"pytest.mark.{mark}"
    return ""


def _param_skip(decorators: list[ast.expr]) -> str:
    """The skip mark on a `pytest.param(..., marks=...)` in the argvalues of a `parametrize`."""
    for deco in decorators:
        if not (isinstance(deco, ast.Call) and _is_pytest_attr(deco.func, "mark", "parametrize")):
            continue
        argvalues = deco.args[1:2] + [kw.value for kw in deco.keywords if kw.arg == "argvalues"]
        for node in (n for value in argvalues for n in ast.walk(value)):
            if isinstance(node, ast.Call) and _is_pytest_attr(node.func, "param"):
                for kw in node.keywords:
                    if kw.arg == "marks" and (found := _skip_mark(kw.value)):
                        return f"{found} on a pytest.param"
    return ""


def _decorator_skip(decorators: list[ast.expr]) -> str:
    """The skip a decorator list leaves: a skip mark, or a skipping `pytest.param`."""
    return next(filter(None, map(_skip_mark, decorators)), "") or _param_skip(decorators)


def _skip_call(func: ast.AST) -> str:
    """The name of a `pytest.skip`-style call in a test body, or an empty string."""
    for node in ast.walk(func):
        if isinstance(node, ast.Call):
            for name in ("skip", "xfail"):
                if _is_pytest_attr(node.func, name):
                    return f"pytest.{name}()"
    return ""


def _body_skip(body: list[ast.stmt]) -> str:
    """The skip mark that the last `pytestmark` assignment in a module or class body leaves, or an empty string."""
    found = ""
    for node in body:
        if isinstance(node, ast.Assign):
            names, value = node.targets, node.value
        elif isinstance(node, ast.AnnAssign) and node.value is not None:
            names, value = [node.target], node.value
        else:
            continue
        if any(isinstance(t, ast.Name) and t.id == "pytestmark" for t in names):
            found = _skip_mark(value)
    return found


def _inherited_skip(cls: ast.ClassDef, class_skips: dict[str, str]) -> str:
    """The skip that a base of `cls` leaves, or an empty string.

    pytest reads `pytestmark` through the class's MRO, so a skipping base skips its subclasses.
    `class_skips` holds the module-level classes defined before `cls`, the latest definition of
    each name. A base imported from another module or defined in a nested scope is not followed.
    """
    return next(
        filter(None, (class_skips.get(b.id, "") for b in cls.bases if isinstance(b, ast.Name))), ""
    )


def _python_file_tags(path: Path, root: Path) -> list[Tagged]:
    """The tags of one file. A mark that pytest would not collect is an error at its line."""
    tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
    rel = path.relative_to(root).as_posix()
    file_reason = "" if any(fnmatch.fnmatch(path.name, p) for p in _PYTHON_FILES) else (
        "the file name must match test_*.py or *_test.py"
    )
    tags: list[Tagged] = []
    seen = 0
    class_skips: dict[str, str] = {}

    def visit(node: ast.AST, scope: tuple[str, ...], reason: str, skip: str) -> None:
        nonlocal seen
        for child in ast.iter_child_nodes(node):
            if isinstance(child, ast.ClassDef):
                own = reason
                if not own and not child.name.startswith("Test"):
                    own = "a class name must start with Test"
                if not own and any(
                    isinstance(n, ast.FunctionDef) and n.name in ("__init__", "__new__") for n in child.body
                ):
                    own = "pytest skips a class that defines __init__ or __new__"
                class_skip = (
                    _decorator_skip(child.decorator_list)
                    or _body_skip(child.body)
                    or _inherited_skip(child, class_skips)
                )
                own_skip = skip or class_skip
                if not scope:
                    class_skips[child.name] = class_skip
                visit(child, (*scope, child.name), own, own_skip)
            elif isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef)):
                for deco in child.decorator_list:
                    if not _is_compat_mark(deco):
                        continue
                    seen += 1
                    where = f"{rel}:{deco.lineno}"
                    why = reason or ("a function name must start with test" if not child.name.startswith("test") else "")
                    if why:
                        raise ValueError(f"{where}: pytest does not collect {child.name}: {why}")
                    rows = [
                        a.value
                        for a in deco.args
                        if isinstance(a, ast.Constant) and isinstance(a.value, str)
                    ]
                    if len(rows) != len(deco.args) or not rows or deco.keywords:
                        raise ValueError(f"{where}: compat takes row ids as string arguments")
                    test = "::".join([rel, *scope, child.name])
                    skipped = (
                        skip
                        or _decorator_skip(child.decorator_list)
                        or _skip_call(child)
                    )
                    note = f"the test can be skipped by {skipped}, and a skipped test proves nothing" if skipped else ""
                    tags.extend(Tagged(row, "python", test, not skipped, where, note) for row in rows)

    visit(tree, (), file_reason, _body_skip(tree.body))
    if seen != sum(1 for n in ast.walk(tree) if _is_compat_mark(n)):
        raise ValueError(f"{rel}: pytest.mark.compat must decorate a test function")
    return tags


def pytest_testpaths(root: Path = ROOT) -> list[str]:
    """The `testpaths` of the root pytest config: the directories pytest collects from."""
    data = tomllib.loads((root / "pyproject.toml").read_text(encoding="utf-8"))
    paths = data["tool"]["pytest"]["ini_options"]["testpaths"]
    for entry in paths:
        if any(c in entry for c in "*?[") or not (root / entry).is_dir():
            raise ValueError(f"pyproject.toml: testpaths entry {entry!r} must be a plain existing directory")
    return paths


def python_tags(root: Path = ROOT) -> list[Tagged]:
    """Every `@pytest.mark.compat("<row id>", ...)` under the pytest `testpaths`, read by AST."""
    paths = sorted({p for d in pytest_testpaths(root) for p in (root / d).rglob("*.py")})
    return [tag for path in paths for tag in _python_file_tags(path, root)]


def rust_tags(root: Path = ROOT) -> list[Tagged]:
    """Every `/// Compat:` doc line under `crates/*/tests`. A tag with no id has an empty row."""
    markers = _load_rust_markers()
    prefix = "::".join(markers.COMPAT.module)
    tags: list[Tagged] = []
    for m in markers.markers(root, markers.COMPAT):
        rel = m.path.relative_to(root).as_posix()
        test = f"{rel}::{prefix}::{m.test}"
        where = f"{rel}:{m.tag_line}"
        reason = "" if m.counts else m.why
        tags.extend(Tagged(row, "rust", test, m.counts, where, reason) for row in m.ids or ("",))
    return tags


def collect_tags(root: Path = ROOT) -> list[Tagged]:
    return rust_tags(root) + python_tags(root)


def untagged_rust_tests(root: Path = ROOT) -> list[str]:
    """`path:line name` of each runnable test in `mod compat { mod preserve { … } }` with no tag."""
    markers = _load_rust_markers()
    return [
        f"{path.relative_to(root).as_posix()}:{line} {name}"
        for path, line, name in markers.untagged_tests(root, markers.COMPAT)
    ]


def nested_rust_modules(root: Path = ROOT) -> list[str]:
    """`path:line name` of each module declared directly in `mod compat { mod preserve { … } }`."""
    markers = _load_rust_markers()
    return [
        f"{path.relative_to(root).as_posix()}:{line} {name}"
        for path, line, name in markers.nested_modules(root, markers.COMPAT)
    ]


def _load_release_gate():
    """`scripts/release_gate.py`, whose pending-list reader the matrix shares."""
    if "release_gate" in sys.modules:
        return sys.modules["release_gate"]
    spec = importlib.util.spec_from_file_location(
        "release_gate", ROOT / "scripts" / "release_gate.py"
    )
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules["release_gate"] = module
    spec.loader.exec_module(module)
    return module


def load_pending(path: Path = PENDING) -> list[dict]:
    """The entries of pending.toml. A file that holds only its comment header lists none.

    The release gate's reader parses the file, so a list the gate refuses fails here too.
    Raises ValueError or TypeError for a file the gate reports as unusable.
    """
    rows = _load_release_gate().pending_rows(path)
    return [{"id": row_id, "owner": owner} for row_id, owner in rows]


def pending_problems(rows: list[dict], entries: list[dict]) -> list[str]:
    """How pending.toml differs from the rows that the matrix marks pending."""
    pending = {r["id"]: r["owner"] for r in rows if r["test"] == "pending"}
    ids = [e["id"] for e in entries]
    problems = [f"{i} is listed twice in pending.toml" for i in sorted(set(ids)) if ids.count(i) > 1]
    problems += [f"{i} is pending but not listed in pending.toml" for i in sorted(set(pending) - set(ids))]
    problems += [f"{i} is listed in pending.toml but is not pending" for i in sorted(set(ids) - set(pending))]
    for entry in entries:
        owner = pending.get(entry["id"])
        if owner is not None and entry["owner"] != owner:
            problems.append(
                f"{entry['id']}: pending.toml owner {entry['owner']} differs from the matrix owner {owner}"
            )
    if ids != sorted(ids):
        problems.append("pending.toml is not sorted by id")
    return problems


def _kind_for(row: dict) -> str:
    python = row["source"] in PYTHON_SOURCES or row["id"] in PYTHON_ROWS
    return "python" if python else "rust"


def tag_problems(
    rows: list[dict], tags: list[Tagged], untagged: Sequence[str] = (), nested: Sequence[str] = ()
) -> list[str]:
    """Why a tag does not prove its row, and which runnable tests carry no tag at all."""
    by_id = {r["id"]: r for r in rows}
    problems: list[str] = []
    for tag in tags:
        label = tag.where or tag.test
        row = by_id.get(tag.row)
        if not tag.row:
            problems.append(f"{label}: {tag.reason}")
        elif row is None:
            problems.append(f"{label}: unknown row {tag.row}")
        elif row["disposition"] != "preserve":
            problems.append(f"{label}: {tag.row} is not a preserve row")
        elif tag.kind != _kind_for(row):
            problems.append(f"{label}: {tag.row} needs a {_kind_for(row)} tag")
        elif not tag.counts:
            why = f": {tag.reason}" if tag.reason else ""
            problems.append(f"{label}: tag for {tag.row} does not count{why}")
    problems += [f"{item}: the test has no `/// Compat:` tag" for item in untagged]
    problems += [
        f"{item}: a module inside mod compat {{ mod preserve {{ … }} }} hides its tests from the tag check"
        for item in nested
    ]
    return problems


def build(tags: list[Tagged] | None = None, root: Path = ROOT) -> list[dict]:
    """Merge source rows and behaviour rows with their dispositions and tagged tests.

    Without `tags`, the tags come from `root`, and a runnable test with no tag is an error.
    """
    untagged = untagged_rust_tests(root) if tags is None else []
    nested = nested_rust_modules(root) if tags is None else []
    tags = collect_tags(root) if tags is None else tags
    tests: dict[str, set[str]] = {}
    for tag in tags:
        if tag.counts:
            tests.setdefault(tag.row, set()).add(tag.test)
    table = load_dispositions()
    rows = source_rows()
    for key, entry in table.items():
        if key.startswith(BEHAVIOR_PREFIX):
            rows.append(
                {
                    "id": key,
                    "source": "behavior",
                    "summary": entry.get("summary", ""),
                    "detail": {},
                }
            )
    for row in rows:
        entry = table.get(row["id"], {})
        row["disposition"] = entry.get("disposition", "")
        row["note"] = entry.get("note", "")
        row["owner"] = entry.get("owner", "")
        if row["disposition"] != "preserve":
            row["test"] = "n/a"
        else:
            row["test"] = sorted(tests[row["id"]]) if row["id"] in tests else "pending"
    problems = tag_problems(rows, tags, untagged, nested)
    if problems:
        raise ValueError("bad compat tags:\n" + "\n".join(problems))
    return sorted(rows, key=lambda r: r["id"])


def render_json(rows: list[dict]) -> str:
    return (
        json.dumps(
            {"schema": "slopvac-compat-matrix/1", "rows": rows},
            indent=2,
            ensure_ascii=False,
        )
        + "\n"
    )


def _cell(text: str) -> str:
    return text.replace("|", "\\|").replace("\n", " ")


def _test_cell(test: str | list[str]) -> str:
    return _cell(test if isinstance(test, str) else ", ".join(test))


def render_md(rows: list[dict]) -> str:
    counts: dict[str, int] = {}
    for row in rows:
        counts[row["disposition"]] = counts.get(row["disposition"], 0) + 1
    lines = [
        "<!-- Generated by scripts/contract/compat_matrix.py. Do not edit. -->",
        "",
        "# 2.x compatibility matrix",
        "",
        "Totals: "
        + ", ".join(f"{k or 'unset'} {v}" for k, v in sorted(counts.items()))
        + f", {len(rows)} rows.",
        "",
        "| Row | Disposition | 3.0 note | Owner | Test |",
        "| --- | --- | --- | --- | --- |",
    ]
    for r in rows:
        lines.append(
            f"| `{_cell(r['id'])}` | {r['disposition']} | {_cell(r['note'])} | {r['owner']} | {_test_cell(r['test'])} |"
        )
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--check", action="store_true", help="fail when the committed files are stale"
    )
    args = parser.parse_args(argv)
    rows = build()
    outputs = {MATRIX_JSON: render_json(rows), MATRIX_MD: render_md(rows)}
    if args.check:
        stale = [
            p
            for p, text in outputs.items()
            if not p.exists() or p.read_text(encoding="utf-8") != text
        ]
        for p in stale:
            print(f"stale: {p.relative_to(ROOT)}", file=sys.stderr)
        return 1 if stale else 0
    for path, text in outputs.items():
        path.write_text(text, encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
