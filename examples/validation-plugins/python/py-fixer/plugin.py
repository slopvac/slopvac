"""Validation plugin `py-fixer`: the fixer sentinel and its refusal on the Python SDK.

The hook `probe` replaces the first `robust` inside a finding with `vpfixed`. When the text
holds `vp-refuse`, the edit covers bytes 0 to 1 instead, outside the finding, which the host
refuses (`internal-error`) and leaves the file unchanged.
"""

from slopvac_plugin import Context, Document, DocumentInvalid, Edit, Finding, Plugin, Span

plugin = Plugin("py-fixer", "1.0.0")


@plugin.fixer("probe")
def probe(doc: Document, findings: list[Finding], ctx: Context) -> list[Edit]:
    if "\x00" in doc.text:
        raise DocumentInvalid("the document holds a NUL byte")
    refuse = "vp-refuse" in doc.text
    for index, finding in enumerate(findings):
        start, end = finding.span
        at = doc.data[start:end].find(b"robust")
        if at < 0:
            continue
        span = Span(0, 1) if refuse else Span(start + at, start + at + 6)
        return [Edit(index, span, "vpfixed")]
    return []


if __name__ == "__main__":
    plugin.run()
