"""A plugin built on the Python SDK with one handler for each hook kind but the tagger.

The fence-tagger example in packages/slopvac-plugin/examples covers the tagger. The Rust host
test sdk_hooks.rs starts this file with the SDK's source tree on PYTHONPATH and calls every hook.
"""

from slopvac_plugin import (
    Completion,
    Context,
    Document,
    Edit,
    Finding,
    Item,
    Plugin,
    RecipeFile,
    Rendered,
    Segment,
)

plugin = Plugin("sdk-hooks", "0.1.0")


@plugin.extractor("lines")
def extract_lines(doc: Document, ctx: Context) -> list[Segment]:
    """One prose segment per line that is not blank, without its line ending."""
    segments: list[Segment] = []
    offset = 0
    for line in doc.text.splitlines(keepends=True):
        body = line.rstrip("\r\n")
        if body.strip():
            segments.append(Segment(doc.span(offset, offset + len(body)), "prose"))
        offset += len(line)
    return segments


@plugin.fixer("upper")
def fix_upper(doc: Document, findings: list[Finding], ctx: Context) -> list[Edit]:
    """Replace the text of each finding with its upper-case form."""
    return [
        Edit(index, finding.span, doc.slice(finding.span).upper())
        for index, finding in enumerate(findings)
    ]


@plugin.scorer("count")
def score_count(doc: Document, findings: list[Finding], ctx: Context) -> float:
    """Half a point per finding."""
    return 0.5 * len(findings)


@plugin.reporter("summary")
def render_summary(report: dict, options: dict, ctx: Context) -> Rendered:
    """The report's schema version and the width option, as text."""
    return Rendered(f"v{report['schema_version']} width={options.get('width')}")


@plugin.provider("echo")
def complete_echo(item: Item, task: str, model: str, ctx: Context) -> Completion:
    """The item text reversed, from a model named after the task."""
    return Completion(item.text[::-1], f"{model}:{task}")


@plugin.recipe("notes")
def plan_notes(harness: str, options: dict, ctx: Context) -> list[RecipeFile]:
    """Write one file for the harness, and remove an old one."""
    return [
        RecipeFile(f"{harness}/NOTES.md", "write", options.get("text", "")),
        RecipeFile(f"{harness}/OLD.md", "remove"),
    ]


if __name__ == "__main__":
    plugin.run()
