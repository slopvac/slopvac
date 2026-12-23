"""Fix the slop-lexicon findings that have a plain word to use instead.

For each finding it gets, the hook `plain` replaces the word with its plain form when the word
is in `PLAIN`, and proposes no edit for any other word. Each edit covers the finding's span, so
it stays inside its finding.
"""

from slopvac_plugin import Context, Document, DocumentInvalid, Edit, Finding, Plugin

plugin = Plugin("py-plain-words", "1.0.0")

PLAIN = {
    "leverage": "use",
    "leverages": "uses",
    "leveraged": "used",
    "leveraging": "using",
    "utilize": "use",
    "utilizes": "uses",
}


@plugin.fixer("plain")
def plain(doc: Document, findings: list[Finding], ctx: Context) -> list[Edit]:
    if "\x00" in doc.text:
        raise DocumentInvalid("the document holds a NUL byte")
    edits: list[Edit] = []
    for index, finding in enumerate(findings):
        word = doc.slice(finding.span)
        replacement = PLAIN.get(word.lower())
        if replacement is None:
            continue
        if word[:1].isupper():
            replacement = replacement.capitalize()
        edits.append(Edit(index, finding.span, replacement))
    return edits


if __name__ == "__main__":
    plugin.run()
