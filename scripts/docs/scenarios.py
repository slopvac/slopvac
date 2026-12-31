"""Curated scenarios: argv fixtures that the docs render and the tests run.

A scenario is a TOML file under ``tests/docs/scenarios/``. It holds input files and a
list of steps. A step names an argv (without the binary), the exit code it must give,
and the structured facts to check: dotted paths into the parsed JSON report, the set
of rule ids or notice codes, and the file inventory of the working directory after
the step. The guides render the same fixture that the tests run, so a rendered
command cannot differ from a run one. Markdown is never executed.

Each run gets a fresh working directory and home, an allowlisted environment, the
binary pinned through ``SLOPVAC_BIN``, ``--offline``, and a network denial. A text-only
scenario runs in an empty network namespace (``unshare -rn``). A scenario that runs a code
plugin cannot: the host refuses a plugin whose directories have an owner that a user
namespace cannot map (bead slopvac-8l4.23.201). It runs only after the runner finds the
egress deny for this user in both iptables and ip6tables (``egress.verify``: the tagged,
UID-scoped rules at the head of OUTPUT, loopback allowed). A TCP and DNS probe then has to
fail as corroboration. No environment flag authorizes a launch; without the rules the runner
refuses to start the scenario.
"""

from __future__ import annotations

import hashlib
import json
import os
import shutil
import stat
import subprocess
import tempfile
import tomllib
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import egress

SCENARIOS_DIR = Path(__file__).resolve().parents[2] / "tests" / "docs" / "scenarios"
FIXTURES_DIR = SCENARIOS_DIR / "fixtures"
STEP_TIMEOUT = 60  # seconds one step may run
_STEP_KEYS = {
    "name", "argv", "exit", "write", "stdin", "parse", "expect", "rule_ids",
    "notice_codes", "files_after", "note", "same_findings_as", "leaves_files",
}
_TOP_KEYS = {
    "id", "title", "summary", "example", "hooks", "files", "binary_files", "executable", "gate",
    "steps",
}


@dataclass(frozen=True)
class Step:
    name: str
    argv: tuple[str, ...]
    exit: int
    write: dict[str, str] = field(default_factory=dict)
    stdin: str | None = None
    parse: str = "none"  # "json" parses standard output
    expect: dict[str, object] = field(default_factory=dict)
    rule_ids: tuple[str, ...] | None = None
    notice_codes: tuple[str, ...] | None = None
    files_after: tuple[str, ...] | None = None
    note: str = ""
    # The name of an earlier step whose findings this step must repeat exactly.
    same_findings_as: str | None = None
    # True when the step must leave every file of the working directory byte for byte as it found it.
    leaves_files: bool = False


@dataclass(frozen=True)
class Scenario:
    id: str
    title: str
    summary: str
    example: bool
    hooks: tuple[str, ...]
    files: dict[str, str]
    steps: tuple[Step, ...]
    # Paths of ``files`` that get the execute bit, such as the script of a code plugin.
    executable: tuple[str, ...] = ()
    # The id of the host-test gate (docs/host-gates.toml) that a page of this scenario waits for.
    gate: str = ""
    # Checked-in binary inputs: working-directory path -> file under ``tests/docs/scenarios/fixtures``.
    binary_files: dict[str, str] = field(default_factory=dict)


@dataclass(frozen=True)
class StepResult:
    exit: int
    stdout: str
    parsed: Any
    files: tuple[str, ...]
    # The files whose bytes differ after the step from what the step started with.
    changed: tuple[str, ...] = ()


def _unknown(where: str, keys: set[str], allowed: set[str]) -> None:
    extra = sorted(keys - allowed)
    if extra:
        raise SystemExit(f"{where}: unknown key(s) {', '.join(extra)}")


def _step(where: str, raw: dict) -> Step:
    _unknown(where, set(raw), _STEP_KEYS)
    for key in ("name", "argv", "exit"):
        if key not in raw:
            raise SystemExit(f"{where}: a step needs {key}")
    if raw.get("parse", "none") not in ("none", "json"):
        raise SystemExit(f"{where}: parse must be none or json")
    if (raw.get("expect") or raw.get("rule_ids") is not None
            or raw.get("notice_codes") is not None) and raw.get("parse") != "json":
        raise SystemExit(f"{where}: expect, rule_ids and notice_codes need parse = \"json\"")

    def opt(key: str) -> tuple[str, ...] | None:
        return tuple(raw[key]) if key in raw else None

    leaves = raw.get("leaves_files", False)
    if not isinstance(leaves, bool):
        raise SystemExit(f"{where}: leaves_files must be true or false")

    return Step(
        name=raw["name"], argv=tuple(raw["argv"]), exit=raw["exit"],
        write=dict(raw.get("write", {})), stdin=raw.get("stdin"),
        parse=raw.get("parse", "none"), expect=dict(raw.get("expect", {})),
        rule_ids=opt("rule_ids"), notice_codes=opt("notice_codes"),
        files_after=opt("files_after"), note=raw.get("note", ""),
        same_findings_as=raw.get("same_findings_as"), leaves_files=leaves,
    )


def _check_comparison(where: str, steps: tuple[Step, ...], n: int) -> None:
    """A step that compares findings names an earlier step that parses json."""
    s = steps[n]
    if s.same_findings_as is None:
        return
    earlier = {e.name: e for e in steps[:n]}
    if s.parse != "json" or (target := earlier.get(s.same_findings_as)) is None or target.parse != "json":
        raise SystemExit(f"{where}: {s.name!r} compares findings with an earlier step that parses json")


def _check_steps(where: str, steps: tuple[Step, ...]) -> None:
    if not steps:
        raise SystemExit(f"{where}: a scenario needs at least one step")
    for n, s in enumerate(steps):
        if not step_slug(s):
            raise SystemExit(f"{where}: step {s.name!r} needs an ASCII letter or digit for its embed name")
        if step_slug(s) in RESERVED_EMBED_NAMES:
            raise SystemExit(f"{where}: step {s.name!r} has the reserved embed name {step_slug(s)}")
        _check_comparison(where, steps, n)
    slugs = [step_slug(s) for s in steps]
    if repeated := sorted({s for s in slugs if slugs.count(s) > 1}):
        raise SystemExit(f"{where}: two steps share the embed name {', '.join(repeated)}")


def _check_inputs(where: str, files: dict, executable: tuple, binary_files: dict) -> None:
    if missing := sorted(set(executable) - files.keys()):
        raise SystemExit(f"{where}: executable names no input file: {', '.join(missing)}")
    for name, fixture in binary_files.items():
        if name in files:
            raise SystemExit(f"{where}: {name} is both a text and a binary input")
        source = (FIXTURES_DIR / fixture).resolve()
        if not source.is_relative_to(FIXTURES_DIR.resolve()) or not source.is_file():
            raise SystemExit(f"{where}: binary fixture {fixture!r} is not a file under fixtures/")


def load_scenario(path: Path) -> Scenario:
    raw = tomllib.loads(path.read_text(encoding="utf-8"))
    where = path.name
    _unknown(where, set(raw), _TOP_KEYS)
    if raw.get("id") != path.stem:
        raise SystemExit(f"{where}: id must equal the file name {path.stem!r}")
    steps = tuple(_step(f"{where}: step {n}", s) for n, s in enumerate(raw.get("steps", []), 1))
    _check_steps(where, steps)
    files = dict(raw.get("files", {}))
    executable = tuple(raw.get("executable", []))
    binary_files = dict(raw.get("binary_files", {}))
    _check_inputs(where, files, executable, binary_files)
    if raw.get("gate") and raw.get("example"):
        raise SystemExit(f"{where}: a gated scenario is not an example; its page waits for the gate")
    return Scenario(
        id=raw["id"], title=raw["title"], summary=raw.get("summary", ""),
        example=bool(raw.get("example", False)), hooks=tuple(raw.get("hooks", [])),
        files=files, steps=steps, executable=executable, gate=raw.get("gate", ""),
        binary_files=binary_files,
    )


def load_all(directory: Path = SCENARIOS_DIR) -> dict[str, Scenario]:
    return {p.stem: load_scenario(p) for p in sorted(directory.glob("*.toml"))}


_NETWORK_DENIED: bool | None = None
_NETNS = ["unshare", "-rn"]


def network_prefix(allow_network: bool | None = None) -> list[str]:
    """``unshare -rn``: the argv prefix that denies a step every network.

    Denial is mandatory. When this host cannot create a network namespace the job fails
    with a message; it never falls back to host networking, because ``--offline`` does
    not confine a plugin (``docs/contract/plugin-protocol.md``). ``allow_network`` (or
    ``SLOPVAC_DOCS_ALLOW_NETWORK=1``) is a local development opt-out and no gate sets it.
    """
    global _NETWORK_DENIED
    if allow_network is None:
        allow_network = os.environ.get("SLOPVAC_DOCS_ALLOW_NETWORK") == "1"
    if allow_network:
        return []
    if _NETWORK_DENIED is None:
        try:
            probe = subprocess.run(
                [*_NETNS, "true"], capture_output=True, timeout=10, check=False
            )
            _NETWORK_DENIED = probe.returncode == 0
        except (OSError, subprocess.TimeoutExpired):
            _NETWORK_DENIED = False
    if not _NETWORK_DENIED:
        raise SystemExit(
            "cannot create a network namespace (unshare -rn): the scenarios must run "
            "with the network denied. Enable unprivileged user namespaces on this host. "
            "For local development only, set SLOPVAC_DOCS_ALLOW_NETWORK=1."
        )
    return list(_NETNS)


def require_egress_deny() -> list[str]:
    """The empty prefix of a scenario that runs a plugin, after proof that egress is denied.

    Fails closed. The proof is the policy itself: ``egress.verify`` checks with ``iptables -C``
    and ``ip6tables -C`` that the tagged rules for this UID exist and head OUTPUT. The probes
    corroborate it and never replace it. ``SLOPVAC_DOCS_ALLOW_NETWORK`` does not lift this.
    """
    try:
        egress.verify(os.getuid())
    except egress.EgressError as err:
        raise SystemExit(
            "a scenario that runs a code plugin cannot use a network namespace (bead "
            f"slopvac-8l4.23.201) and needs an egress deny for this user; {err}. "
            "Install it with scripts/docs/egress.py install (docs-site.yml does)."
        ) from None
    if opened := egress.external_open():
        raise SystemExit(
            "the egress deny rules are in place, but a probe got through "
            f"({', '.join(opened)}): the deny is not active, so no plugin scenario runs."
        )
    return []


def scenario_env(home: Path, binary: Path) -> dict[str, str]:
    """The allowlisted environment of one run. Nothing else is inherited."""
    return {
        "PATH": "/usr/bin:/bin",
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_CACHE_HOME": str(home / "cache"),
        "XDG_DATA_HOME": str(home / "data"),
        "XDG_STATE_HOME": str(home / "state"),
        "SLOPVAC_BIN": str(binary),
        "SLOPVAC_OFFLINE": "1",
        "SLOPVAC_NO_UPDATE_CHECK": "1",
        "NO_COLOR": "1",
        "LC_ALL": "C.UTF-8",
    }


def _inventory(work: Path) -> tuple[str, ...]:
    return tuple(sorted(
        p.relative_to(work).as_posix() for p in work.rglob("*") if p.is_file()
    ))


def _digest(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as handle:
        while chunk := handle.read(1 << 16):
            h.update(chunk)
    return h.hexdigest()


def _contents(work: Path) -> dict[str, str]:
    """A digest per regular file, read in chunks; a link is recorded by its target, never followed."""
    found: dict[str, str] = {}
    for p in work.rglob("*"):
        mode = p.lstat().st_mode
        if stat.S_ISLNK(mode):
            found[p.relative_to(work).as_posix()] = "link:" + os.readlink(p)
        elif stat.S_ISREG(mode):
            found[p.relative_to(work).as_posix()] = _digest(p)
    return found


def _put(work: Path, files: dict[str, str]) -> None:
    for name, text in files.items():
        target = work / name
        if not target.resolve().is_relative_to(work.resolve()):
            raise SystemExit(f"{name}: a scenario file stays inside its working directory")
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")


def run_scenario(scenario: Scenario, binary: Path, root: Path | None = None) -> list[StepResult]:
    """Run every step in a fresh directory under ``root`` (a new temporary one by default)."""
    base = Path(tempfile.mkdtemp(prefix=f"scenario-{scenario.id}-", dir=root))
    try:
        work, home = base / "work", base / "home"
        work.mkdir()
        home.mkdir()
        # A `.git` entry ends the upward config walk (docs/contract/config.md, section 2,
        # rule 3), so no ancestor `slopvac.toml` of the temporary root can reach a step.
        (work / ".git").mkdir()
        prefix = require_egress_deny() if scenario.executable else network_prefix()
        _put(work, scenario.files)
        for name, fixture in scenario.binary_files.items():
            target = work / name
            if not target.resolve().is_relative_to(work.resolve()):
                raise SystemExit(f"{name}: a scenario file stays inside its working directory")
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(FIXTURES_DIR / fixture, target)
        for name in scenario.executable:
            (work / name).chmod(0o755)
        env = scenario_env(home, binary)
        results = []
        for step in scenario.steps:
            _put(work, step.write)
            before = _contents(work) if step.leaves_files else {}
            done = subprocess.run(
                [*prefix, str(binary), "--offline", *step.argv],
                cwd=work, env=env, input=step.stdin, capture_output=True, text=True,
                timeout=STEP_TIMEOUT, check=False,
            )
            parsed = json.loads(done.stdout) if step.parse == "json" else None
            changed: tuple[str, ...] = ()
            if step.leaves_files:
                after = _contents(work)
                changed = tuple(sorted(n for n in before.keys() | after.keys() if before.get(n) != after.get(n)))
            results.append(StepResult(done.returncode, done.stdout, parsed, _inventory(work), changed))
        return results
    finally:
        shutil.rmtree(base, ignore_errors=True)


def lookup(parsed: Any, dotted: str) -> Any:
    """Follow a dotted path; a numeric part indexes a list."""
    node: Any = parsed
    for part in dotted.split("."):
        node = node[int(part)] if isinstance(node, list) else node[part]
    return node


def _rule_ids(parsed: Any) -> tuple[str, ...]:
    found = {f["rule_id"] for d in parsed["documents"] for f in d["findings"]}
    return tuple(sorted(found))


def check_step(step: Step, result: StepResult) -> list[str]:
    """What differs between the fixture's expectations and one real run."""
    problems = []
    if result.exit != step.exit:
        problems.append(f"{step.name}: exit {result.exit}, expected {step.exit}")
    for dotted, want in step.expect.items():
        try:
            got = lookup(result.parsed, dotted)
        except (KeyError, IndexError, TypeError):
            problems.append(f"{step.name}: {dotted} is missing from the report")
            continue
        if got != want:
            problems.append(f"{step.name}: {dotted} is {got!r}, expected {want!r}")
    if step.rule_ids is not None and _rule_ids(result.parsed) != tuple(sorted(step.rule_ids)):
        problems.append(f"{step.name}: rule ids are {_rule_ids(result.parsed)}")
    if step.notice_codes is not None:
        codes = tuple(sorted({n["code"] for n in result.parsed["notices"]}))
        if codes != tuple(sorted(step.notice_codes)):
            problems.append(f"{step.name}: notice codes are {codes}")
    if step.files_after is not None and result.files != tuple(sorted(step.files_after)):
        problems.append(f"{step.name}: files are {result.files}")
    if step.leaves_files and result.changed:
        problems.append(f"{step.name}: changed {', '.join(result.changed)}")
    return problems


def _findings(parsed: Any) -> list[Any]:
    return [d["findings"] for d in parsed["documents"]]


def check_scenario(scenario: Scenario, results: list[StepResult]) -> list[str]:
    problems = [p for s, r in zip(scenario.steps, results, strict=True) for p in check_step(s, r)]
    by_name = {s.name: r for s, r in zip(scenario.steps, results, strict=True)}
    for step, result in zip(scenario.steps, results, strict=True):
        if step.same_findings_as is None:
            continue
        if _findings(result.parsed) != _findings(by_name[step.same_findings_as].parsed):
            problems.append(f"{step.name}: findings differ from those of {step.same_findings_as}")
    return problems


# --- rendering -----------------------------------------------------------------


def _fence(text: str, lang: str = "") -> list[str]:
    ticks = "`" * max(3, max((len(r) for r in text.replace("\n", " ").split(" ") if set(r) == {"`"}), default=0) + 1)
    return [f"{ticks}{lang}", text.rstrip("\n"), ticks]


_LANGS = {".py": "python", ".toml": "toml", ".json": "json", ".sh": "sh"}


def _lang(name: str, text: str = "") -> str:
    if text.startswith("#!") and "python" in text.splitlines()[0]:
        return "python"
    return _LANGS.get(Path(name).suffix, "markdown")


def _argv(step: Step) -> str:
    quoted = [a if a and all(c.isalnum() or c in "-_./=:@," for c in a) else json.dumps(a) for a in step.argv]
    return " ".join(["slopvac", *quoted])


def render_step(step: Step, heading: bool = True) -> list[str]:
    """One step as Markdown lines; without ``heading`` the page that embeds it names the step."""
    lines = [f"### {step.name}", ""] if heading else []
    for name, text in step.write.items():
        lines += [f"Write `{name}`:", "", *_fence(text, _lang(name, text)), ""]
    lines += ["Run:", "", *_fence(_argv(step), "sh"), ""]
    lines.append(f"Exit code: {step.exit}.")
    facts = []
    for dotted, want in step.expect.items():
        facts.append(f"- `{dotted}` is `{json.dumps(want)}`")
    if step.rule_ids is not None:
        facts.append("- rule ids: " + (", ".join(f"`{r}`" for r in sorted(step.rule_ids)) or "none"))
    if step.notice_codes is not None:
        facts.append("- notice codes: " + (", ".join(f"`{c}`" for c in sorted(step.notice_codes)) or "none"))
    if step.same_findings_as is not None:
        facts.append(f"- findings: the same as in step {step.same_findings_as!r}")
    if step.leaves_files:
        facts.append("- every file is unchanged")
    if step.files_after is not None:
        facts.append("- files afterwards: " + ", ".join(f"`{f}`" for f in sorted(step.files_after)))
    if facts:
        lines += ["", "Checked facts:", "", *facts]
    if step.note:
        lines += ["", step.note]
    return lines + [""]


def _input_lines(scenario: Scenario, fixtures_url: str = "") -> list[str]:
    lines = []
    for name, fixture in scenario.binary_files.items():
        size = (FIXTURES_DIR / fixture).stat().st_size
        path = (FIXTURES_DIR / fixture).relative_to(SCENARIOS_DIR.parents[2]).as_posix()
        checked = f"[`{path}`]({fixtures_url}/{fixture})" if fixtures_url else f"`{path}`"
        lines += [f"Input file `{name}` (binary, {size} bytes, checked in as {checked}).", ""]
    for name, text in scenario.files.items():
        mark = " (mode `0755`)" if name in scenario.executable else ""
        lang = _lang(name, text)
        # A prose input is one long line; `wrap` makes Expressive Code wrap it, so the
        # whole sentence shows without a sideways scroll.
        info = f"{lang} wrap" if lang == "markdown" else lang
        lines += [f"Input file `{name}`{mark}:", "", *_fence(text, info), ""]
    return lines


def _joined(lines: list[str]) -> str:
    return "\n".join(lines).rstrip("\n") + "\n"


def render_inputs(scenario: Scenario) -> str:
    """The scenario's input files alone, for a page that walks through it step by step."""
    return _joined(_input_lines(scenario))


# Embed names a scenario page owns, so that no step can take one over.
RESERVED_EMBED_NAMES = frozenset({"inputs"})


def step_slug(step: Step) -> str:
    """The step name as ASCII lower case with hyphens: the last part of its embed id.

    The grammar is the marker grammar of ``guide_pages``: ``[a-z0-9-]`` here, a subset of its ids.
    """
    return "-".join("".join(c if c.isascii() and c.isalnum() else " " for c in step.name.lower()).split())


def render_one_step(step: Step) -> str:
    """One step without its heading, for a page that walks through the scenario."""
    return _joined(render_step(step, heading=False))


def render_scenario(scenario: Scenario, level: int = 2, fixtures_url: str = "") -> str:
    """The scenario as Markdown: the input files, then each step with its checked facts."""
    head = "#" * level
    lines = [f"{head} {scenario.title}", ""]
    if scenario.summary:
        lines += [scenario.summary, ""]
    if scenario.hooks:
        lines += ["Hooks that ran: " + ", ".join(scenario.hooks) + ".", ""]
    lines += _input_lines(scenario, fixtures_url)
    for step in scenario.steps:
        lines += [("#" * (level + 1)) + line[3:] if line.startswith("###") else line
                  for line in render_step(step)]
    return _joined(lines)


def scenario_embeds(loaded: dict[str, Scenario]) -> dict[str, str]:
    """The guide embed ids of the scenarios: the whole scenario, its inputs and each step."""
    out: dict[str, str] = {}
    for sid, scenario in loaded.items():
        # A gated scenario is published only through its own page, when its gate is open.
        if scenario.gate:
            continue
        out[f"scenario/{sid}"] = render_scenario(scenario, 3)
        # A page that walks through the scenario embeds its parts one at a time, by step name.
        out[f"scenario/{sid}/inputs"] = render_inputs(scenario)
        for step in scenario.steps:
            out[f"scenario/{sid}/{step_slug(step)}"] = render_one_step(step)
    return out
