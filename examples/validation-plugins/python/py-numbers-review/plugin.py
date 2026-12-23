"""An offline review provider that lists the numbers each item states.

For every item of a review it answers with the numbers in the item's text, digits and the
number words from zero to twenty, in order: `Numbers stated: ten, 12.`, or `No numbers
stated.` A rewrite that drops or changes a number shows as two items whose lists differ. It
calls no model, so it answers under the requested model name.
"""

import re

from slopvac_plugin import Completion, Context, Item, Plugin

plugin = Plugin("py-numbers-review", "1.0.0")

WORDS = (
    "zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen "
    "fifteen sixteen seventeen eighteen nineteen twenty"
).split()
NUMBER = re.compile(r"\b(?:\d+(?:[.,]\d+)*|" + "|".join(WORDS) + r")\b", re.IGNORECASE)


@plugin.provider("numbers")
def numbers(item: Item, task: str, model: str, ctx: Context) -> Completion:
    found = NUMBER.findall(item.text)
    text = f"Numbers stated: {', '.join(found)}." if found else "No numbers stated."
    return Completion(text, model)


if __name__ == "__main__":
    plugin.run()
