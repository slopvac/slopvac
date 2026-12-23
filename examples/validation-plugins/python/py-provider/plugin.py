"""Validation plugin `py-provider`: the provider sentinel and its refusal on the Python SDK.

The hook `probe` answers every item with the Completion `VP-REVIEW` under the requested model.
For the model `vp-malformed` the Completion names an empty model, which the SDK refuses before
it answers (`internal-error`). The SDK echoes each item id itself, so an item-id mismatch needs
the raw wire fixture `rs-provider-wire`.
"""

from slopvac_plugin import Completion, Context, Item, Plugin

plugin = Plugin("py-provider", "1.0.0")


@plugin.provider("probe")
def probe(item: Item, task: str, model: str, ctx: Context) -> Completion:
    return Completion("VP-REVIEW", "" if model == "vp-malformed" else model)


if __name__ == "__main__":
    plugin.run()
