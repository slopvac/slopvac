---
section: concepts
order: 10
---

# Choosing models for review

A slopvac review involves two models: the author, which wrote the text, and the reviewer, which checks it. Pick a reviewer that is a different model from the author. A reviewer on the author's model tends to share the author's gaps, so it misses the same problems the author missed. When the two match in a review that uses a reviewer, slopvac still runs the review and adds a notice, so you can see the risk in the plan.

The sections that follow cover which steps of a review slopvac controls, where you set each model, and what slopvac checks. The commands they mention are all part of the `slopvac` binary: `slopvac setup`, `slopvac prime`, `slopvac review` and `slopvac claims`.

## What is deterministic

Some steps of a review give the same result every time they run on the same input. These steps are deterministic:

- `slopvac lint` finds rule violations.
- `slopvac claims` lists the claims that changed, were added or were dropped between two versions.
- `slopvac review --dry-run` picks the review type and prints the exact text that a provider would receive.

Other steps depend on a model, so they can give a different result on each run, and slopvac does not control them:

- The author agent is one of them. You pick its model in your harness.
- The reviewer is the other. It is a model in your harness, or a model behind a provider plugin.

Because slopvac does not run these models itself, it can compare their names only. It reads the names from the config, from flags and from what a provider reports. It cannot see which model a harness actually ran.

## Where each model is set

Each model is set in a different place, depending on how the review runs. The table lists the settings:

| Model | Where you set it |
| --- | --- |
| Author | The model of your harness session. Optionally `--author-model` on `slopvac review`, or `author_model` under `[review]` in the config. |
| Reviewer subagent | `slopvac setup <harness> --agent --reviewer-model <model>`. It writes the `model:` line of the reviewer agent file. |
| Reviewer through a provider plugin | `provider` under `[review]` in the config names a trusted provider plugin, and a review needs it: `--reviewer-model` alone selects no provider and stops with `review-provider-missing`. The model comes from `--reviewer-model` on `slopvac review`, or else from `model` under `[review]`. |

For the reviewer, the requested name comes from the flag, or else from the config, and a provider call sends it. When neither names a model, the plan shows the name that a provider declares, which is not a requested name. A `--dry-run` prints it, but a live review with something to send stops with `review-model-missing` and does not call the provider. For the author, the `--author-model` flag wins over `author_model` in the config. When no source names the author, slopvac treats the author as unknown.

## Harnesses

`slopvac setup` supports the harnesses `agents`, `codex`, `pi`, `omp`, `kiro`, `claude` and `opencode`. Only `claude` and `opencode` have a reviewer agent file, so only they accept `setup --agent`. On any other harness, `setup --agent` is a usage error. For those harnesses slopvac installs the steering and the skill, and the reviewer is whatever fresh-context reviewer your harness starts. You choose that reviewer's model in the harness's own settings.

### OpenCode

For OpenCode, `setup opencode --agent` writes the reviewer agent to `.opencode/agents/slopvac-reviewer.md`. OpenCode reads its `model:` line as follows:

- The `model:` value has the form `provider/model`, with an optional `#variant`, for example `anthropic/claude-sonnet-5-5#high`. Slopvac rejects any other value with the error code `setup-reviewer-model-format` and writes no file.
- A subagent with no `model:` line inherits the model of the parent session. When that session wrote the text, the reviewer runs on the author's model.
- OpenCode has no `inherit` value, so `setup` treats `--reviewer-model inherit` as no model.

These rules come from the OpenCode documentation: <https://opencode.ai/docs/agents>.

### Claude Code

For Claude Code, `setup claude --agent` writes the reviewer agent to `.claude/agents/slopvac-reviewer.md`. Claude Code reads its `model:` line as follows:

- The `model:` value is an alias (`sonnet`, `opus`, `haiku` or `fable`), a full model ID that starts with `claude-`, or `inherit`. Slopvac rejects any other value with the error code `setup-reviewer-model-format`, so setup refuses a misspelled value instead of writing it.
- `inherit` means the model of the main conversation.
- When several sources set a model, Claude Code uses the first one in this list:
  1. The `model` parameter that Claude passes when it starts the subagent.
  2. The `model` field in the agent file.
  3. The `CLAUDE_CODE_SUBAGENT_MODEL` environment variable.
  4. The model of the main conversation.
- With `CLAUDE_CODE_SUBAGENT_MODEL_FORCE=1`, Claude Code ignores the `model` field. A forced model can silently make the reviewer the author's model, so check your settings files for this variable.

These rules come from the Claude Code documentation: <https://code.claude.com/docs/en/sub-agents#choose-a-model>. The full page is <https://code.claude.com/docs/en/sub-agents>.

## The unset-model warning

If you run setup without `--reviewer-model`, or with `--reviewer-model inherit`, the reviewer agent has no model of its own, and the harness picks one:

- OpenCode uses the model of the parent session.
- Claude Code uses `CLAUDE_CODE_SUBAGENT_MODEL` when it is set, and the model of the main conversation otherwise.

In either case, the reviewer can end up on the author's model. Setup then warns you:

- It writes a commented line, `# model: <a model from a different family than the author's>`, into the agent file. The line has no effect until you replace it with a real `model:` line.
- It prints the warning `notice[setup-reviewer-model-unset]: ...` on standard output. The warning does not fail setup, which still exits 0.
- `slopvac setup <harness> --agent --check` reports the same warning, and it still counts the file as current.

## What slopvac checks

A review that uses a reviewer compares model names. A mechanical review calls no reviewer, so it compares nothing and adds no model notice. Slopvac compares the author name with the requested reviewer name, with the name that the provider declares and with the model that the provider reports for its answers. When the author and a reviewer name match, the review still runs, and the plan carries the warning `review-model-same`, and `reviewer_model_checked` is `true`. The comparison ignores the provider prefix and the `#variant` suffix, so `anthropic/claude-sonnet-5-5#high` matches `claude-sonnet-5-5`.

When the reported model differs from the requested one, the report adds `review-model-reported-mismatch`. A `--dry-run` stops before the provider call, so it can show only what the requested and declared names say.

When either name is unknown, slopvac cannot run the check. The plan then carries the notice `review-model-unchecked`, which names the missing side, and `reviewer_model_checked` stays `false`. To close the gap, pass `--author-model` and `--reviewer-model`, or set `author_model` and `model` under `[review]` in the config.

`slopvac prime review` asks the agent for a verdict block at the end of a review, and one line of that block covers the models:

```text
Reviewer: <model the harness used, or unknown>; author <model or unknown>; different: yes | no | not checked
```

In that line, the agent reports the model its harness actually ran, or `unknown` when it cannot tell.

## Inspect a run

To see what a review would do before it calls any provider, run it as a dry run:

```sh
slopvac review revised.md --original original.md --dry-run
```

The command prints the review type and the reason for it, the scope, the exact payload, the models it resolved and any notices. A dry run ends after this preview, before any provider call.

## Model recommendations

If you need a starting point for the reviewer, [Reviewer model recommendations](../model-recommendations.md) ranks models by their eval results. The published rows for the mechanical and update review types are the 2026-12-20 results, scored by detection by quotation. Nearly every model scored 1.00 on them, so those rows do not separate the models. The rows for the rewrite type come from the 2026-11 runs, rescored on 2026-12-21 with the fixed scorers and no model call, and they are matched over 11 planted tasks. `gpt-6.1-sol` ranks first there, but only its lead over `gpt-6-luna` is clear of noise.
