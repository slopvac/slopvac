# One markdown row per tool in `mise outdated --bump --json` whose bump differs
# from the version in use. `current` is null when the tool is not installed (the
# workflow passes install: false), so fall back to the pin in mise.toml.
to_entries[]
| (.value.current // .value.requested) as $pin
| select(.value.bump != null and .value.bump != $pin)
| "- \(.key): \($pin) -> \(.value.bump)"
