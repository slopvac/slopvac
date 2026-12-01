"""The generated Pydantic models of the SDK (`slopvac_plugin.models`).

The committed `_models.py` must equal what the pinned generator writes for the current schema.
CI installs the generator, so there the drift check fails instead of skipping when it is missing.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tomllib
from pathlib import Path

import pytest

ROOT = Path(__file__).parents[3]
sys.path.insert(0, str(ROOT / "scripts"))

import gen_sdk_models

SCHEMAS = ROOT / "schemas" / "v3"
VALID = SCHEMAS / "conformance" / "plugin-protocol" / "valid"
IN_CI = bool(os.environ.get("CI"))


def schema() -> dict:
    return json.loads(
        (SCHEMAS / "plugin-protocol.schema.json").read_text(encoding="utf-8")
    )


def generator_or_skip() -> None:
    found = gen_sdk_models.installed_version()
    if found == gen_sdk_models.GENERATOR_VERSION:
        return
    reason = (
        f"datamodel-code-generator=={gen_sdk_models.GENERATOR_VERSION} is not installed "
        f"(found {found}); install the root dev extra"
    )
    if IN_CI:
        pytest.fail(reason)
    pytest.skip(reason)


def models():
    """The models module. CI installs Pydantic, so there an import failure fails the test."""
    if IN_CI:
        import slopvac_plugin.models

        return slopvac_plugin.models
    return pytest.importorskip("slopvac_plugin.models")


def test_the_committed_models_match_the_generated_ones() -> None:
    generator_or_skip()
    assert gen_sdk_models.main(["--check"]) == 0


def test_the_generator_pin_matches_the_dev_extra_and_ci() -> None:
    root = tomllib.loads((ROOT / "pyproject.toml").read_text(encoding="utf-8"))
    pin = f"datamodel-code-generator=={gen_sdk_models.GENERATOR_VERSION}"
    assert pin in root["project"]["optional-dependencies"]["dev"]
    workflow = (ROOT / ".github" / "workflows" / "test.yml").read_text(encoding="utf-8")
    assert f'"{pin}"' in workflow


def test_the_models_extra_requires_pydantic_v2() -> None:
    sdk = tomllib.loads(
        (ROOT / "packages" / "slopvac-plugin" / "pyproject.toml").read_text(
            encoding="utf-8"
        )
    )
    assert sdk["project"]["optional-dependencies"]["models"] == ["pydantic>=2,<3"]
    assert sdk["project"]["dependencies"] == []


def test_every_definition_of_the_schema_has_a_model() -> None:
    loaded = models()
    missing = [name for name in schema()["$defs"] if not hasattr(loaded, name)]
    assert missing == []


def corpus() -> list[tuple[str, str, object]]:
    """Each valid corpus document with the definition it must meet and the value to check.

    A file named `<Def>--<case>.json` is an instance of `<Def>`. A request or notification is
    checked through the params definition that the schema's `Call` names for its method.
    """
    params = {}
    for case in schema()["$defs"]["Call"]["allOf"]:
        ref = case["then"].get("properties", {}).get("params", {}).get("$ref")
        if ref:
            params[case["if"]["properties"]["method"]["const"]] = ref.rsplit("/", 1)[1]
    cases = []
    for path in sorted(VALID.glob("*.json")):
        data = json.loads(path.read_text(encoding="utf-8"))
        if "--" in path.name:
            cases.append((path.name, path.name.split("--", 1)[0], data))
        elif isinstance(data, dict) and data.get("method") in params:
            cases.append((path.name, params[data["method"]], data["params"]))
    return cases


CORPUS = corpus()


def test_the_corpus_covers_results_and_params() -> None:
    names = {name for _, name, _ in CORPUS}
    assert {
        "TagResult",
        "InitializeResult",
        "TagParams",
        "BinaryExtractParams",
    } <= names


@pytest.mark.parametrize(("file", "name", "value"), CORPUS, ids=[c[0] for c in CORPUS])
def test_each_valid_corpus_document_meets_its_model(
    file: str, name: str, value: object
) -> None:
    loaded = models()
    getattr(loaded, name).model_validate(value)


def test_without_pydantic_the_import_names_the_extra(tmp_path: Path) -> None:
    # A `pydantic` package that fails to import stands in for one that is not installed.
    blocker = tmp_path / "pydantic"
    blocker.mkdir()
    (blocker / "__init__.py").write_text(
        "raise ImportError('no pydantic')\n", encoding="utf-8"
    )
    src = ROOT / "packages" / "slopvac-plugin" / "src"
    env = {**os.environ, "PYTHONPATH": os.pathsep.join([str(tmp_path), str(src)])}
    done = subprocess.run(
        [sys.executable, "-c", "import slopvac_plugin.models"],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    assert done.returncode == 1
    last = done.stderr.strip().splitlines()[-1]
    assert last == (
        "ImportError: slopvac_plugin.models needs Pydantic v2; install the `models` extra: "
        'pip install "slopvac-plugin[models]"'
    )


def test_the_core_sdk_imports_without_pydantic(tmp_path: Path) -> None:
    blocker = tmp_path / "pydantic"
    blocker.mkdir()
    (blocker / "__init__.py").write_text(
        "raise ImportError('no pydantic')\n", encoding="utf-8"
    )
    src = ROOT / "packages" / "slopvac-plugin" / "src"
    env = {**os.environ, "PYTHONPATH": os.pathsep.join([str(tmp_path), str(src)])}
    done = subprocess.run(
        [sys.executable, "-c", "import slopvac_plugin, slopvac_plugin.plugin"],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    assert done.returncode == 0, done.stderr
