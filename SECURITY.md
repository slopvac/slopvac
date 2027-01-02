# Security policy

## Supported versions

The CLI, the Python plugin SDK, the first-party plugins and the first-party plugin index follow the same rule: security fixes go to the latest minor release of each. Older minor releases do not receive backported fixes. The 2.x line of the CLI is frozen at the `v2.18.1` tag and gets no fixes.

The TypeScript plugin SDK on npm follows the same rule: security fixes go to the latest minor release of `@slopvac/plugin`, and earlier minor releases do not receive backported fixes.

## Report a vulnerability

Use [GitHub's private reporting feature](https://github.com/slopvac/slopvac/security/advisories/new) to report vulnerabilities. Do not report them in public issues.

Include these details in your report:

- Affected Slopvac version and component
- Operating system, architecture and install channel
- Steps to reproduce
- Expected behavior and observed behavior
- Impact
- A minimal proof of concept, when available

Remove secrets and private or proprietary text. Do not attach sensitive sample data.

The maintainer aims to acknowledge reports within seven days and assess them within 14 days. The maintainer shares material status changes when possible. For this single-maintainer project, these are best-effort targets. Report complexity and maintainer availability affect timing.

## Scope

This policy covers:

- The Slopvac CLI binary, including its plugin host and updater
- The [published package on PyPI](https://pypi.org/project/slopvac/) and the release archives
- The TypeScript plugin SDK: the [`@slopvac/plugin` package on npm](https://www.npmjs.com/package/@slopvac/plugin), its four platform packages and its Node-API addon
- The GitHub Action in [`action.yml`](action.yml)
- The pre-commit hooks in [`.pre-commit-hooks.yaml`](.pre-commit-hooks.yaml)
- The Python plugin SDK, [`slopvac-plugin` on PyPI](https://pypi.org/project/slopvac-plugin/)
- The first-party plugins under `ghcr.io/slopvac/plugins/`
- The first-party plugin index, `ghcr.io/slopvac/plugin-index`

The TypeScript SDK is not published, so it is out of scope until it is.

See the [threat model](THREAT_MODEL.md) for the project's security objectives, trust boundaries, and what is out of scope. The [threat register](docs/contract/threat-model.md) holds the controls and residual risks.
