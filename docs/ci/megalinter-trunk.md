# MegaLinter and Trunk

Slopvac ships a MegaLinter plugin descriptor and a Trunk linter definition. Both install the slopvac wheel from PyPI and run `slopvac lint` on prose files. Exit 1 means the check found problems, and exit 2 means it was incomplete. The files live in `integrations/` in this repository.

Both definitions target the 3.0 command line, and each release pins its own version in them. Neither has run end to end.

Linting `.rst` files needs a trusted Python interpreter that can import docutils 0.21 or later, and neither definition installs one. Without it, a run over a `.rst` file is incomplete and exits 2. An interpreter inside the linted repository, such as its `.venv`, does not count. Install docutils in an interpreter in your home directory or a system directory, and put it on `PATH` or name it in `SLOPVAC_RST_CONVERTER`, as [Read reStructuredText](../guides/formats.md#read-restructuredtext) shows.

The descriptor tests in `tests/test_integration_descriptors.py` are not integration acceptance. They validate the descriptor structure, check the MegaLinter descriptor against the upstream schema, and keep the version pins in step. `test_descriptor_command_is_accepted_by_the_cli` runs the built slopvac CLI once per descriptor with the arguments that descriptor builds, and expects exit 0 or 1 and a SARIF report.

No test runs MegaLinter or Trunk, installs the wheel, or checks how either tool reads the exit code or the SARIF report.

## Windows

Slopvac 3.0 has no native Windows build. On Windows, run MegaLinter and Trunk inside WSL, where both integrations use the Linux build. The Trunk definition lists `supported_platforms: [linux, macos]` ([definitions](https://docs.trunk.io/code-quality/overview/getting-started/configuration/lint/definitions)), so Trunk on native Windows skips the linter.

## Exit codes

| Exit | Meaning | MegaLinter | Trunk |
| --- | --- | --- | --- |
| 0 | The files pass. | Success. | Success. |
| 1 | The check found problems. | Error. | Findings from the SARIF report. |
| 2 | The check was incomplete. | Error. | Tool failure. |

MegaLinter counts any nonzero exit as an error. Trunk accepts only the exit codes in `success_codes`. The definition lists 0 and 1. In MegaLinter, leave `DISABLE_ERRORS` and `DISABLE_ERRORS_IF_LESS_THAN` unset for this linter, including the `PROSE_SLOPVAC_` prefixed forms, because they turn a failed or incomplete check into a pass.

## MegaLinter

The descriptor is `integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml`. MegaLinter loads plugins from a URL in the `PLUGINS` list of `.mega-linter.yml`. The URL must contain `/mega-linter-plugin-` and the file name must end in `.megalinter-descriptor.yml` ([MegaLinter plugins](https://megalinter.io/latest/plugins/)). Pin the URL to a release tag:

```yaml
PLUGINS:
  # <release tag>: gh release view -R slopvac/slopvac --json tagName -q .tagName
  - https://raw.githubusercontent.com/slopvac/slopvac/<release tag>/integrations/megalinter/mega-linter-plugin-slopvac/slopvac.megalinter-descriptor.yml
```

The linter is `PROSE_SLOPVAC`. It runs `slopvac lint` on `.md`, `.markdown`, `.rst`, `.txt` and `.html` files, and passes `slopvac.toml` as `--config` when the repository has one. When MegaLinter's SARIF reporter is on, it adds `--format sarif --out <file>` and counts findings from the report.

MegaLinter plugins can install only through `RUN` instructions in `install.dockerfile` ([plugin limitations](https://megalinter.io/latest/plugins/#limitations)). The descriptor creates a virtual environment, installs the pinned `slopvac` release from a binary wheel, and links the executable into `/usr/local/bin`. The `--only-binary` option stops pip from building from source. The musllinux x86_64 wheel from `wheels.yml` serves the Alpine-based image, so the descriptor supports `linux/amd64` only.

## Trunk

The definition is `integrations/trunk/linters/slopvac/plugin.yaml`. It uses the layout of [trunk-io/plugins](https://github.com/trunk-io/plugins), `linters/<name>/plugin.yaml`. Trunk installs the `slopvac` package with its managed Python runtime ([linter dependencies](https://docs.trunk.io/code-quality/overview/getting-started/configuration/lint/dependencies)) and parses the SARIF report that `--out` writes ([output types](https://docs.trunk.io/code-quality/overview/getting-started/configuration/lint/output)). Trunk recommends SARIF over other output types.

The definition declares its own file type, `slopvac-prose`, for `md`, `markdown`, `rst`, `txt` and `html`, so it does not depend on Trunk's built-in file type names.

A Trunk plugin source needs a root `plugin.yaml`, which this repository does not have. The definition is not in `trunk-io/plugins`, so copy the `tools` and `lint` sections into your `.trunk/trunk.yaml` or into your own plugin repository. Copy them from the file at the release tag, `https://raw.githubusercontent.com/slopvac/slopvac/<release tag>/integrations/trunk/linters/slopvac/plugin.yaml`, not from the default branch, and check that both `known_good_version` fields equal `<version>`. Then enable the linter:

```yaml
lint:
  enabled:
    # <version>: gh release view -R slopvac/slopvac --json tagName -q '.tagName[1:]'
    - slopvac@<version>
```

The definition turns result caching off. Trunk would invalidate a cached result only for the files it is told about, and a lint also reads nested and extended configs, terms files, the plugin lockfile and plugin files.

## Update the pin

Three version strings carry the release: `slopvac==` in the MegaLinter descriptor and the two `known_good_version` fields in the Trunk definition. release-please rewrites all three on each release, through `extra-files` entries of type `generic` in `release-please-config.json`. The Trunk fields carry an `x-release-please-version` marker. The MegaLinter pin sits between `x-release-please-start-version` and `x-release-please-end` comments, because a marker after the pin would sit inside the Dockerfile command. A test fails when the three disagree or when one stops being an `extra-files` entry.
