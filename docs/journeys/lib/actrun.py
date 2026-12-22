#!/usr/bin/env python3
"""Run the `run:` steps of a composite action.yml in a scratch checkout.

Usage: actrun.py ACTION_YML --input NAME=VALUE ... --github NAME=VALUE ... --temp DIR

It reads the steps of the composite action with PyYAML, evaluates the `if:` of each step
and the `${{ }}` expressions of `env:`, runs each `run:` step with bash, and prints one
line per step: `step N NAME: ran exit=E`, `skipped (if)`, `skipped (after failure)` or
`needs runner (uses ACTION)`. A step with `uses:` is never run. It reads the outputs that
a step writes to GITHUB_OUTPUT. It stops at the first failed step that has no
`continue-on-error`, and then runs only the steps whose `if:` holds `always()`.
"""
import os
import re
import subprocess
import sys
from pathlib import Path

import yaml

CONTEXT = re.compile(r"\b(inputs|github|steps|runner)((?:\.[A-Za-z0-9_-]+)+)")


class Ctx:
    def __init__(self, inputs: dict[str, str], github: dict[str, str], temp: str) -> None:
        self.inputs, self.github, self.temp = inputs, github, temp
        self.steps: dict[str, dict[str, str]] = {}
        self.outcomes: dict[str, str] = {}

    def get(self, path: str) -> str:
        head, _, rest = path.partition(".")
        if head == "inputs":
            return self.inputs.get(rest, "")
        if head == "runner":
            return self.temp if rest == "temp" else ""
        if head == "github":
            return self.github.get(rest, "")
        step, _, tail = rest.partition(".")
        if tail == "outcome":
            return self.outcomes.get(step, "")
        return self.steps.get(step, {}).get(tail.removeprefix("outputs."), "")

    def evaluate(self, expr: str) -> object:
        code = CONTEXT.sub(lambda m: f"C({(m.group(1) + m.group(2))!r})", expr)
        code = code.replace("||", " or ").replace("&&", " and ").replace("always()", "True")
        code = code.replace("format(", "fmt(")
        return eval(code, {"C": self.get, "fmt": lambda t, *a: t.format(*a)})

    def expand(self, text: str) -> str:
        return re.sub(r"\$\{\{(.*?)\}\}", lambda m: str(self.evaluate(m.group(1).strip())), text)


def pairs(items: list[str]) -> dict[str, str]:
    return dict(item.split("=", 1) for item in items)


def main(argv: list[str]) -> int:
    action = Path(argv[1])
    opts: dict[str, list[str]] = {"--input": [], "--github": [], "--temp": []}
    rest = argv[2:]
    for flag, value in zip(rest[::2], rest[1::2]):
        opts[flag].append(value)
    spec = yaml.safe_load(action.read_text())
    inputs = {k: str(v.get("default", "")) for k, v in spec["inputs"].items()}
    inputs.update(pairs(opts["--input"]))
    github = pairs(opts["--github"])
    github.setdefault("action_path", str(action.parent))
    ctx = Ctx(inputs, github, opts["--temp"][0])
    failed = False
    for n, step in enumerate(spec["runs"]["steps"]):
        name = step.get("name", "?")
        label = f"step {n} {name}"
        cond = str(step.get("if", "True"))
        if failed and "always()" not in cond:
            print(f"{label}: skipped (after failure)")
            continue
        if not ctx.evaluate(cond):
            print(f"{label}: skipped (if)")
            continue
        if "uses" in step:
            print(f"{label}: needs runner (uses {step['uses'].split('@')[0]})")
            continue
        out = Path(ctx.temp) / f"gh-output-{n}"
        out.write_text("")
        env = dict(os.environ, GITHUB_OUTPUT=str(out))
        env.update({k: ctx.expand(str(v)) for k, v in (step.get("env") or {}).items()})
        done = subprocess.run(["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", ctx.expand(step["run"])], env=env, check=False)
        sid = step.get("id", str(n))
        ctx.outcomes[sid] = "success" if done.returncode == 0 else "failure"
        ctx.steps[sid] = dict(line.split("=", 1) for line in out.read_text().splitlines() if "=" in line)
        print(f"{label}: ran exit={done.returncode}")
        if done.returncode != 0 and not step.get("continue-on-error"):
            failed = True
    outs = {k: ctx.expand(v["value"]) for k, v in (spec.get("outputs") or {}).items()}
    print("outputs: " + " ".join(f"{k}={outs[k]}" for k in sorted(outs) if outs[k]))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
