"""Generated fragments that the guides embed.

Each fragment comes from the contract, never from hand-written text: ``action.yml`` for
the Action inputs, the CLI itself for the format and harness tables and the built-in
prime guidance. The CLI fragments run the binary in an empty workspace with an isolated
home, so no project note, plugin note or user setting reaches them.
"""

from __future__ import annotations

import re
import subprocess
import tempfile
from pathlib import Path

import scenarios

Fragments = dict[str, str]

PRIME_TOPICS_IN_GUIDES = ("write", "review")


def fence(text: str, lang: str = "") -> str:
    """A fenced block whose fence is longer than any backtick run inside."""
    longest = max((len(m) for m in re.findall(r"`+", text)), default=0)
    ticks = "`" * max(3, longest + 1)
    return f"{ticks}{lang}\n{text.rstrip(chr(10))}\n{ticks}\n"


def cli(binary: Path, *args: str, cwd: Path | None = None) -> str:
    """Standard output of one run in an isolated, empty workspace. A nonzero exit stops the build."""
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp) / "home"
        home.mkdir()
        work = cwd or Path(tmp) / "work"
        work.mkdir(exist_ok=True)
        done = subprocess.run(
            [str(binary), "--offline", *args], cwd=work, env=scenarios.scenario_env(home, binary),
            capture_output=True, text=True, timeout=scenarios.STEP_TIMEOUT, check=False,
        )
    if done.returncode != 0:
        raise SystemExit(f"slopvac {' '.join(args)} exited {done.returncode}: {done.stderr.strip()}")
    return done.stdout


def _cell(text: str) -> str:
    return " ".join(text.split()).replace("|", "\\|")


def _inputs(action_yml: Path) -> dict:
    import yaml  # only the Action table needs it

    return yaml.safe_load(action_yml.read_text(encoding="utf-8"))["inputs"]


def action_inputs(action_yml: Path) -> str:
    """The inputs table of ``action.yml``: name, default and description."""
    inputs = _inputs(action_yml)
    rows = ["| Input | Default | Description |", "| --- | --- | --- |"]
    for name, spec in inputs.items():
        default = str(spec.get("default", ""))
        shown = f"`{default}`" if default and "${{" not in default else ("none" if not default else "`github.token`")
        rows.append(f"| `{name}` | {shown} | {_cell(spec.get('description', ''))} |")
    return "\n".join(rows) + "\n"


def action_input_names(action_yml: Path) -> set[str]:
    return set(_inputs(action_yml))


_VALUES = re.compile(r"\[possible values: ([^\]]+)\]")
_ALIAS = re.compile(r"^\s+--(\w+)\n\s+Alias for `?--format (\w+)`?\.", re.M)


def lint_formats(help_text: str) -> tuple[list[str], dict[str, str]]:
    """The ``--format`` values, in the order the CLI lists them, and the shorthand of each."""
    start = help_text.index("--format <FORMAT>")
    match = _VALUES.search(help_text, start)
    if not match:
        raise SystemExit("lint --help lists no --format values")
    formats = [v.strip() for v in match[1].split(",")]
    aliases = {fmt: f"--{flag}" for flag, fmt in _ALIAS.findall(help_text)}
    return formats, aliases


def format_table(help_text: str) -> str:
    formats, aliases = lint_formats(help_text)
    rows = ["| Format | Shorthand |", "| --- | --- |"]
    rows += [f"| `{f}` | {'`' + aliases[f] + '`' if f in aliases else 'none'} |" for f in formats]
    return "\n".join(rows) + "\n"


def harness_table(setup_list: str) -> str:
    """One row per harness with the files that ``slopvac setup <harness>`` manages."""
    rows = ["| Harness | Files |", "| --- | --- |"]
    for line in setup_list.splitlines():
        name, *files = line.split()
        shown = ", ".join(f"`{f.removeprefix('./')}`" for f in files)
        rows.append(f"| `{name}` | {shown} |")
    return "\n".join(rows) + "\n"


def prime_topics(help_text: str) -> list[str]:
    match = _VALUES.search(help_text)
    if not match:
        raise SystemExit("prime --help lists no topics")
    return [t.strip() for t in match[1].split(",")]


def cli_fragments(binary: Path) -> Fragments:
    """Fragments that need the binary: the format table, harness table and prime topics."""
    out: Fragments = {
        "format-table": format_table(cli(binary, "lint", "--help")),
        "harness-table": harness_table(cli(binary, "setup", "--list")),
    }
    topics = prime_topics(cli(binary, "prime", "--help"))
    for topic in PRIME_TOPICS_IN_GUIDES:
        if topic not in topics:
            raise SystemExit(f"prime has no topic {topic!r}; it lists {topics}")
        out[f"prime/{topic}"] = fence(cli(binary, "prime", topic), "markdown")
    out["prime-topics"] = ", ".join(f"`{t}`" for t in topics) + "\n"
    return out
