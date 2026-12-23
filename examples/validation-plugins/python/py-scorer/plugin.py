"""Validation plugin `py-scorer`: the scorer sentinel and its refusal on the Python SDK.

The hook `probe` scores every document 142.5: a score above 100 is valid. When the text holds
`vp-refuse`, it scores -1, which the SDK refuses before it answers (`internal-error`).
"""

from slopvac_plugin import Context, Document, DocumentInvalid, Finding, Plugin

plugin = Plugin("py-scorer", "1.0.0")


@plugin.scorer("probe")
def probe(doc: Document, findings: list[Finding], ctx: Context) -> float:
    if "\x00" in doc.text:
        raise DocumentInvalid("the document holds a NUL byte")
    return -1.0 if "vp-refuse" in doc.text else 142.5


if __name__ == "__main__":
    plugin.run()
