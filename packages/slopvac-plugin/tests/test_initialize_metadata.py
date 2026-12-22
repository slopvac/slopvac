"""The plugin metadata the SDK sends in its `initialize` reply, against what the host accepts.

The host's acceptance corpus (`crates/slopvac-plugins/tests/fixtures/protocol-acceptance`) records
which `initialize` replies the host refuses. A `Plugin` must refuse at construction the name,
version and feature lists of every reply the host refuses, so the SDK never sends one.
"""

import json
from pathlib import Path

import pytest
from slopvac_plugin import Plugin

CORPUS = (
    Path(__file__).parents[3]
    / "crates"
    / "slopvac-plugins"
    / "tests"
    / "fixtures"
    / "protocol-acceptance"
)


def _without_metadata(reply: dict) -> dict:
    """The reply with its plugin name, version and feature lists blanked out."""
    rest = json.loads(json.dumps(reply))
    rest["pluginInfo"] = None
    rest["capabilities"]["features"] = None
    return rest


def _buildable(reply: dict) -> bool:
    """Whether the reply's metadata has the types the `Plugin` arguments take."""
    info = reply.get("pluginInfo")
    features = reply.get("capabilities", {}).get("features")
    if not (isinstance(info, dict) and isinstance(features, dict)):
        return False
    lists = [features.get("required"), features.get("optional")]
    return all(isinstance(info.get(k), str) for k in ("name", "version")) and all(
        isinstance(names, list) and all(isinstance(n, str) for n in names)
        for names in lists
    )


def metadata_cases() -> list[tuple[str, dict, bool]]:
    """Each corpus reply that differs from the minimal reply only in well-typed metadata."""
    minimal = json.loads((CORPUS / "initialize-result-minimal.bin").read_bytes())
    cases = []
    for sidecar in sorted(CORPUS.glob("initialize-result-*.json")):
        meta = json.loads(sidecar.read_text(encoding="utf-8"))
        if meta["kind"] != "reply:initialize":
            continue
        try:
            reply = json.loads(sidecar.with_suffix(".bin").read_bytes())
            same = _without_metadata(reply) == _without_metadata(minimal)
        except (ValueError, TypeError, KeyError):
            continue
        if same and _buildable(reply):
            if meta["expect"] == "refuse" and meta.get("code") != "plugin-output-invalid":
                # Refused for what the host grants, not for the reply's shape.
                continue
            cases.append((sidecar.stem, reply, meta["expect"] == "accept"))
    return cases


CASES = metadata_cases()


def test_the_corpus_has_metadata_cases_the_host_accepts_and_refuses() -> None:
    names = {name for name, _, _ in CASES}
    assert {
        "initialize-result-minimal",
        "initialize-result-features",
        "initialize-result-plugin-name-empty",
        "initialize-result-plugin-version-empty",
        "initialize-result-feature-names-duplicate",
        "initialize-result-feature-name-uppercase",
    } <= names


@pytest.mark.parametrize(
    ("reply", "accepted"),
    [pytest.param(reply, ok, id=name) for name, reply, ok in CASES],
)
def test_the_sdk_refuses_the_metadata_the_host_refuses(
    reply: dict, accepted: bool
) -> None:
    info, features = reply["pluginInfo"], reply["capabilities"]["features"]

    def build() -> Plugin:
        return Plugin(
            info["name"],
            info["version"],
            required_features=tuple(features["required"]),
            optional_features=tuple(features["optional"]),
        )

    if accepted:
        build()
    else:
        with pytest.raises(ValueError):
            build()


@pytest.mark.parametrize(
    ("name", "version", "required", "optional"),
    [
        pytest.param("", "1", (), (), id="empty-name"),
        pytest.param("p", "", (), (), id="empty-version"),
        pytest.param("p", "1", ("document-path", "document-path"), (), id="dup-required"),
        pytest.param("p", "1", (), ("x-a", "x-a"), id="dup-optional"),
    ],
)
def test_an_empty_name_or_version_or_a_repeated_feature_is_refused(
    name: str, version: str, required: tuple, optional: tuple
) -> None:
    # The SDK's ValueError text is exempt from the message registry
    # (docs/engineering.md), so the test asserts only the exception type.
    with pytest.raises(ValueError):
        Plugin(name, version, required_features=required, optional_features=optional)


def test_a_feature_may_be_both_required_and_optional() -> None:
    # The host checks each list on its own (`FeatureSet`, protocol.rs), so the SDK does too.
    Plugin("p", "1", required_features=("x-a",), optional_features=("x-a",))
