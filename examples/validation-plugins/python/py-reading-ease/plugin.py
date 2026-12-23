"""Score a document by its Flesch reading ease, rounded to one decimal.

`206.835 - 1.015 * words / sentences - 84.6 * syllables / words`, with the syllables counted by
vowel groups. Short plain sentences can score above 100, which is a valid score. A text too
hard to read would score below 0, which the protocol refuses, so the score stops at 0. A
document with no words scores 100.
"""

import re

from slopvac_plugin import Context, Document, DocumentInvalid, Finding, Plugin

plugin = Plugin("py-reading-ease", "1.0.0")

WORD = re.compile(r"[A-Za-z]+(?:'[A-Za-z]+)?")
SENTENCE_END = re.compile(r"[.!?]+(?:\s|$)")
VOWELS = re.compile(r"[aeiouy]+")


def syllables(word: str) -> int:
    word = word.lower()
    count = len(VOWELS.findall(word))
    if word.endswith("e") and not word.endswith("le") and count > 1:
        count -= 1
    return max(count, 1)


@plugin.scorer("flesch")
def flesch(doc: Document, findings: list[Finding], ctx: Context) -> float:
    if "\x00" in doc.text:
        raise DocumentInvalid("the document holds a NUL byte")
    words = WORD.findall(doc.text)
    if not words:
        return 100.0
    sentences = max(len(SENTENCE_END.findall(doc.text)), 1)
    total = sum(syllables(w) for w in words)
    score = 206.835 - 1.015 * len(words) / sentences - 84.6 * total / len(words)
    return max(round(score, 1), 0.0)


if __name__ == "__main__":
    plugin.run()
