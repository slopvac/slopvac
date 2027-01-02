# Git hooks

Slopvac ships hooks for pre-commit and prek. The same command works in lefthook and hk. All four runners run the `slopvac` binary on staged prose files, so each needs the binary on `PATH`. The pre-commit and prek hook definitions use `language: system`, so those runners create no Python environment and run no build step.

## Install the binary

Put `slopvac` on `PATH` before the first commit. Any install method works:

```sh
brew install slopvac/tap/slopvac
uv tool install slopvac
mise use pipx:slopvac
```

`pip install slopvac` and the release archives attached to each GitHub release also work.

Linting `.rst` files also needs a trusted Python interpreter that can import docutils 0.21 or later. Without it, the check is incomplete (see [Formats](guides/formats.md)). Slopvac searches `PATH` for `python3`, then `python`. It skips a relative entry and any directory inside the project being linted, so it never uses the Python of an activated project virtual environment. On Linux and macOS it also skips a world-writable directory; Windows has no such check. It also skips an interpreter whose real path, after symbolic links, is inside the project. Install `docutils>=0.21` into a Python interpreter outside the project and put its directory on `PATH`, or set `SLOPVAC_RST_CONVERTER` to that interpreter's absolute path. The path that `SLOPVAC_RST_CONVERTER` names must resolve, after symbolic links, outside the project, or slopvac refuses it.

## pre-commit and prek

```yaml
repos:
  - repo: https://github.com/slopvac/slopvac
    rev: <release tag> # gh release view -R slopvac/slopvac --json tagName -q .tagName
    hooks:
      - id: slopvac
```

prek reads the same file, so `prek run` and `pre-commit run` behave the same.

| Hook id | Command |
| --- | --- |
| `slopvac` | `slopvac lint <files>` |

The hook has no pinned tool version. The `rev` selects the hook definition, and the binary on `PATH` selects the rules. Pin the binary version in your tool manager, for example with `mise`.

`--profile` is removed in 3.0, and the CLI has no per-command style option. The `slopvac-strict` hook is removed with it. To keep the 2.x strict thresholds and the 2.x level of every rule but one, add both keys to `slopvac.toml`. `profile = "strict"` sets the thresholds (density 1.5, minimum score 85), and `styles = ["core:legacy-strict"]` sets the 2.x category and rule levels. The exception: `core:legacy-strict` and `core:legacy-normal` report `ai-tells-content-shape.superficial-ing-analysis` as a `warning` rather than an `error`, so a run that 2.x failed for that rule can pass. The reason is in [profiles.md](contract/profiles.md), section 1.

The two keys keep levels and thresholds, not the 2.x verdicts. Rules that read part-of-speech tags in 3.x, such as `ste-verbs.passive-voice`, report findings that 2.x missed. Under `strict`, `The tree was struck.` gets a `passive-voice` error and exits 1, so a run that 2.x passed can fail. The [migration guide](migrate-2-to-3.md) names these rules.

The style alone leaves the `normal` thresholds (density 3.0, minimum score 70). `slopvac migrate --preserve-behavior` writes both keys from the profile in your 2.x config, which is `normal` when the config sets none.

`profile` and `styles` at the top level apply to the files that the config covers, and `[[overrides]]` can set `profile` for some paths (see [Configure slopvac](guides/configuration.md#change-settings-for-some-paths)). To gate only reference material with the style too, keep a second config file with both keys and pass it to the `slopvac` hook with `args` and `files`:

```toml
schema_version = 3
profile = "strict"
styles = ["core:legacy-strict"]
```

```yaml
- id: slopvac
  files: ^docs/reference/
  args: [--config, slopvac-strict.toml]
```

## lefthook

```yaml
pre-commit:
  commands:
    slopvac:
      glob: "*.{md,rst,txt,html}"
      run: slopvac lint {staged_files}
```

## hk

```pkl
// <hk tag>: gh release view -R jdx/hk --json tagName -q .tagName
// <hk version>: gh release view -R jdx/hk --json tagName -q '.tagName[1:]'
amends "package://github.com/jdx/hk/releases/download/<hk tag>/hk@<hk version>#/Config.pkl"

steps {
  ["slopvac"] {
    glob = List("*.md", "*.rst", "*.txt", "*.html")
    check = "slopvac lint {{files}}"
  }
}
```

## Exit codes

Exit 0 passes, 1 fails, and 2 means the check was incomplete. Each runner treats a nonzero exit as a failed hook, so an incomplete check blocks the commit.
