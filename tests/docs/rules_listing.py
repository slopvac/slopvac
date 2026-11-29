"""A small ``slopvac rules --format json`` document for tests of the page generator.

The shape follows ``schemas/v3/rules-output.schema.json``. Only the fields the generator
reads are filled. Tests that need the real catalogue run the built binary instead.
"""

from __future__ import annotations

from typing import Any


def rule(
    category: str,
    slug: str,
    *,
    plugin: str = "core",
    local: str | None = None,
    **fields: Any,
) -> dict[str, Any]:
    """One entry of the ``rules`` list. ``local`` defaults to ``<category>.<slug>``."""
    local = local if local is not None else f"{category}.{slug}"
    name = local.removeprefix(f"{category}.")
    entry: dict[str, Any] = {
        "id": f"{plugin}:{local}",
        "category": category,
        "plugin": plugin,
        "name": f"Rule {slug}",
        "message": "A message.",
        "kind": "pattern",
        "severity": "warning",
        "scope": "prose",
        "text_type": "any",
        "citation": {"source": "A source."},
        "url": f"https://example.test/v3/rules/{category}/{name}/",
    }
    entry.update(fields)
    return entry


def category(
    category_id: str, *, plugin: str = "core", **fields: Any
) -> dict[str, Any]:
    entry: dict[str, Any] = {
        "id": category_id,
        "plugin": plugin,
        "title": category_id.title(),
        "description": "A category.",
        "weight": 1.0,
        "recommended_for": [],
    }
    entry.update(fields)
    return entry


def listing(
    categories: list[dict[str, Any]], rules: list[dict[str, Any]]
) -> dict[str, Any]:
    return {
        "schema_version": 3,
        "plugin": "core",
        "plugins": ["core"],
        "categories": categories,
        "rules": rules,
    }


DEMO = listing(
    [
        category(
            "demo",
            title="Demo <category>",
            description="A demo.",
            recommended_for=["consumer", "internal"],
        )
    ],
    [
        rule(
            "demo",
            "no-foo",
            name="Avoid foo",
            severity="error",
            message="foo found: {match} -- use {replacement}",
            fix="Delete foo.",
            examples=[
                {"bad": "Use foo here.", "good": "Use bar here."},
                {
                    "bad": "Choose SHA-256, not MD5.",
                    "note": "preserve: instruction naming a real alternative",
                },
                {"bad": "Remove this.", "good": "", "note": "The ending is dropped."},
            ],
            exceptions=[
                {"name": "quotation", "detector": "quotation"},
                {"name": "figure-caption", "description": "A caption names its figure."},
            ],
            citation={
                "source": "Hand written \u2014 draft",
                "url": "https://example.test/foo",
                "note": "Checked <by> hand.",
                "ste_ref": "9:1.2",
                "orwell_ref": "Rule 3",
            },
        )
    ],
)
