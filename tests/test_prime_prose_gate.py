"""scripts/ci/gate_prime_prose.sh renders every prose branch of `prime` and lints it.

The script is the CI gate for the guidance text. These tests pin what it must do:

* lint receives the complete set of rendered files, checked at the subprocess boundary;
* every conditional expression in the `write`, `review` and `report` topics is one the gate
  knows, so a new branch cannot slip in without a render for it;
* each branch shows in the real output;
* a nonzero lint exit, including exit 2 (incomplete), fails the script;
* a render that is missing, is empty or lacks the text of its own branch never reaches lint;
* the output directory is never emptied: a non-empty one is refused.
"""

from __future__ import annotations

import os
import re
import subprocess
from pathlib import Path

import pytest
from real_binary import FIXTURES, ROOT, slopvac_binary  # noqa: F401

SCRIPT = ROOT / "scripts" / "ci" / "gate_prime_prose.sh"
CONFIG = FIXTURES / "slopvac-v3.toml"
TOPICS = ROOT / "crates" / "slopvac-agents" / "topics"

TYPES = ("mechanical", "update", "rewrite")
DEPTHS = ("self", "subagent", "adversary")
# Every file the gate renders, and so every file lint must receive.
RENDERS = (
    {"write-minimal.md", "write-ask.md", "write-full.md"}
    | {f"review-{kind}-{depth}.md" for kind in (*TYPES, "auto") for depth in DEPTHS}
    | {"review-auto-subagent-minimal.md"}
    | {"report-stable-on.md", "report-stable-unset.md", "report-candidate-on.md"}
)

# The conditions in each topic, each with the render that takes its branch. A new
# condition, even on a variable that is already here, changes this set and fails the test
# until the gate renders the new branch and the set lists it.
CONDITIONS = {
    "write.md.j2": {
        'level != "minimal"': "write-default and write-full",
        'level == "full"': "write-full",
        'review == "auto"': "write-full",
        'review == "ask"': "write-ask",
    },
    "review.md.j2": {
        'review_depth == "self"': "review-*-self",
        'review_depth == "adversary"': "review-*-adversary",
        'review_type == "auto"': "review-auto-*",
        'review_type == "mechanical"': "review-mechanical-*",
        'review_type == "update"': "review-update-*",
        'level != "minimal"': "review-* and review-auto-subagent-minimal",
    },
    # `unattended` is set from the condition below, which the gate reads as one too.
    "report.md.j2": {
        'report_consent == "on" and report_channel == "candidate"': "report-candidate-on",
        "unattended": "report-candidate-on",
        'report_consent == "on"': "report-stable-on",
        "not unattended": "report-stable-on and report-stable-unset",
    },
}


# The sentence that only one branch of the report topic has, as the gate checks it.
CANDIDATE_ON = "--gh --unattended`. It files the issue and prints its URL."
STABLE_ON = "Unattended filing runs only on a release candidate."
NOT_OPTED_IN = "File a report only when the user asks for one."


def conditions_of(text: str) -> set[str]:
    found = re.findall(r"{%-?\s*(?:if|elif|set\s+\w+\s*=)\s+(.*?)\s*-?%}", text, re.DOTALL)
    return {" ".join(cond.split()) for cond in found}


def stand_in(tmp_path: Path, *, real: Path | None = None, lint_exit: int = 0) -> Path:
    """A `slopvac` that records the argv of `lint`.

    With `real`, `prime` and `lint` run that binary, and the consent-on renders run the
    real `cargo`. Without it, `prime` prints one line and `lint` exits with
    `lint_exit`, and a stand-in `cargo` next to it prints one line too. For the report
    topic, each prints the sentence of the branch it renders. `run_gate` puts the
    stand-in's directory first on `PATH`.

    `GATE_FAULT=<render>:<fault>` spoils one render: `empty` prints nothing, `newline`
    prints only a newline (what an empty template body renders), `missing` removes the
    output file, `as-candidate` and `as-stable` print another branch's
    sentence, and `also-candidate` adds the candidate sentence to its own.
    """
    record = tmp_path / "lint-argv"
    if real is not None:
        prime = lint = f'exec "{real}" "$@"'
    else:
        # RACE_FILE lets a test create a file at the moment `prime` runs, to stand in for
        # another process that writes into the output directory during the run.
        prime = (
            'if [ -n "$RACE_FILE" ] && [ ! -e "$RACE_FILE" ]; then '
            'echo mine > "$RACE_FILE"; fi\n'
            "    name=${PWD##*/}\n"
            '    if [ "$2" != report ]; then text="# Prime: stand-in"\n'
            f"    else text='{NOT_OPTED_IN}'; fi\n"
            '    case "$GATE_FAULT" in\n'
            '      "$name:empty") exit 0 ;;\n'
            '      "$name:newline") echo; exit 0 ;;\n'
            '      "$name:missing") rm "../../$name.md"; exit 0 ;;\n'
            f'      "$name:as-candidate") text=\'{CANDIDATE_ON}\' ;;\n'
            f'      "$name:also-candidate") text="$text "\'{CANDIDATE_ON}\' ;;\n'
            "    esac\n"
            "    printf '%s\\n' \"$text\"; exit 0"
        )
        lint = f"exit {lint_exit}"
        cargo = tmp_path / "cargo"
        # The last argument names the channel of the consent-on render.
        cargo.write_text(
            "#!/bin/sh\n"
            'for channel; do :; done\n'
            'case "$channel" in\n'
            f"  stable) own='{STABLE_ON}' other='{CANDIDATE_ON}' ;;\n"
            f"  *) own='{CANDIDATE_ON}' other='{STABLE_ON}' ;;\n"
            "esac\n"
            'case "$GATE_FAULT" in\n'
            '  "report-$channel-on:empty") exit 0 ;;\n'
            '  "report-$channel-on:as-candidate" | "report-$channel-on:as-stable")\n'
            '    echo "$other"; exit 0 ;;\n'
            "esac\n"
            'echo "$own"\n',
            encoding="utf-8",
        )
        cargo.chmod(0o755)
    script = tmp_path / "slopvac"
    script.write_text(
        "#!/bin/sh\n"
        f'case "$1" in\n  prime) {prime} ;;\n'
        f'  lint) printf "%s\\n" "$@" > "{record}"; {lint} ;;\nesac\n',
        encoding="utf-8",
    )
    script.chmod(0o755)
    return script


def linted(tmp_path: Path) -> list[str]:
    """The file names `lint` received, in order."""
    argv = (tmp_path / "lint-argv").read_text(encoding="utf-8").splitlines()
    assert argv[0] == "lint"
    return [Path(arg).name for arg in argv[1:]]


def run_gate(
    binary: Path,
    out: Path | str,
    env: dict[str, str] | None = None,
    cwd: Path | None = None,
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["bash", str(SCRIPT), str(binary), str(CONFIG), str(out)],
        capture_output=True,
        text=True,
        check=False,
        cwd=cwd,
        env={
            **os.environ,
            "PATH": f"{binary.parent}{os.pathsep}{os.environ['PATH']}",
            **(env or {}),
        },
    )


@pytest.mark.parametrize("topic", sorted(CONDITIONS))
def test_every_condition_in_a_topic_is_a_branch_the_gate_knows(topic):
    text = (TOPICS / topic).read_text(encoding="utf-8")
    assert conditions_of(text) == set(CONDITIONS[topic])


@pytest.mark.parametrize(
    ("text", "expected"),
    [
        ('{% if level == "full" %}x{% endif %}', {'level == "full"'}),
        # A condition that wraps over lines is one condition.
        (
            '{% if review_type == "update"\n   and review_depth == "self" %}x{% endif %}',
            {'review_type == "update" and review_depth == "self"'},
        ),
        ('{%- elif\n  level != "minimal" -%}', {'level != "minimal"'}),
        # A set names a condition that later blocks test by name.
        ('{% set on = consent == "on" %}', {'consent == "on"'}),
    ],
)
def test_conditions_are_read_whether_or_not_they_wrap_over_lines(text, expected):
    assert conditions_of(text) == expected


def test_lint_receives_every_rendered_file_and_no_other(tmp_path):
    gate = stand_in(tmp_path)
    assert run_gate(gate, tmp_path / "out").returncode == 0
    names = linted(tmp_path)
    assert sorted(names) == sorted(RENDERS)
    assert len(names) == len(set(names))


def review_cell(text: str) -> tuple[str, str]:
    step = re.search(r"## Steps for (\w+)", text)
    depth = re.search(r"Depth: `(\w+)`", text)
    return (step.group(1) if step else "auto", depth.group(1) if depth else "subagent")


def test_the_gate_renders_each_conditional_branch(slopvac_binary, tmp_path):  # noqa: F811
    gate = stand_in(tmp_path, real=slopvac_binary)
    result = run_gate(gate, tmp_path / "out")
    assert result.returncode == 0, result.stdout + result.stderr
    assert sorted(linted(tmp_path)) == sorted(RENDERS)
    docs = [(tmp_path / "out" / name).read_text(encoding="utf-8") for name in RENDERS]
    writes = [t for t in docs if "# Prime: write" in t]
    reviews = [t for t in docs if "# Prime: review" in t]

    # write: the three levels, and the review control auto, ask and off.
    assert any("## Sentences" not in t for t in writes)
    assert any("## Sentences" in t and "## Scope of a run" not in t for t in writes)
    assert any("## Scope of a run" in t for t in writes)
    assert any("Before hand-off, run `slopvac prime review`." in t for t in writes)
    assert any("Before hand-off, ask the user whether to run" in t for t in writes)
    assert any("Before hand-off" not in t for t in writes)

    # review: every pair of type and depth, and the level without the verdict block.
    assert {review_cell(t) for t in reviews} >= {
        (kind, depth) for kind in ("auto", *TYPES) for depth in DEPTHS
    }
    assert any("## Verdict" not in t for t in reviews)
    assert any("## Verdict" in t for t in reviews)

    # report: unattended on a release candidate with consent on, attended on a stable
    # build with consent on, and filing only on request without consent.
    reports = [t for t in docs if "# Prime: report" in t]
    assert len(reports) == 3
    assert any(CANDIDATE_ON in t for t in reports)
    assert any(STABLE_ON in t and "--unattended" not in t for t in reports)
    assert any(NOT_OPTED_IN in t and "--unattended" not in t for t in reports)


@pytest.mark.parametrize("code", [0, 1, 2])
def test_the_gate_fails_on_every_nonzero_lint_exit(tmp_path, code):
    gate = stand_in(tmp_path, lint_exit=code)
    assert run_gate(gate, tmp_path / "out").returncode == code


REFUSED = 2  # the exit code for an output path or a render the script will not use


@pytest.mark.parametrize(
    ("fault", "refusal"),
    [
        pytest.param("write-minimal:empty", "write-minimal.md is empty", id="empty-write"),
        pytest.param("write-full:newline", "write-full.md is empty", id="newline-write"),
        pytest.param(
            "review-auto-self:newline", "review-auto-self.md is empty", id="newline-review"
        ),
        pytest.param(
            "review-update-self:missing", "review-update-self.md is missing", id="missing"
        ),
        pytest.param(
            "report-stable-unset:empty", "report-stable-unset.md is empty", id="empty-report"
        ),
        pytest.param(
            "report-candidate-on:empty",
            "report-candidate-on.md is empty",
            id="empty-candidate",
        ),
        # A consent-on render of the wrong channel.
        pytest.param(
            "report-stable-on:as-candidate",
            "report-stable-on.md lacks the text of its branch",
            id="stable-on-from-a-candidate",
        ),
        pytest.param(
            "report-candidate-on:as-stable",
            "report-candidate-on.md lacks the text of its branch",
            id="candidate-on-from-a-stable",
        ),
        pytest.param(
            "report-stable-unset:also-candidate",
            "report-stable-unset.md holds the text of another branch",
            id="two-branches",
        ),
    ],
)
def test_a_render_without_the_text_of_its_own_branch_is_refused_before_lint(
    tmp_path, fault, refusal
):
    gate = stand_in(tmp_path)
    result = run_gate(gate, tmp_path / "out", {"GATE_FAULT": fault})
    assert result.returncode == REFUSED, result.stdout + result.stderr
    assert refusal in result.stderr
    assert not (tmp_path / "lint-argv").exists()


def test_a_non_empty_output_directory_is_refused_and_left_alone(tmp_path):
    gate = stand_in(tmp_path)
    out = tmp_path / "keep"
    out.mkdir()
    (out / "mine.txt").write_text("keep", encoding="utf-8")
    assert run_gate(gate, out).returncode == REFUSED
    assert (out / "mine.txt").read_text(encoding="utf-8") == "keep"
    assert not (tmp_path / "lint-argv").exists()


def test_a_regular_file_as_the_output_path_is_refused_and_left_alone(tmp_path):
    gate = stand_in(tmp_path)
    out = tmp_path / "file"
    out.write_text("keep", encoding="utf-8")
    assert run_gate(gate, out).returncode == REFUSED
    assert out.read_text(encoding="utf-8") == "keep"


@pytest.mark.skipif(os.geteuid() == 0, reason="root reads any directory, so none is unreadable")
def test_an_unreadable_output_directory_is_refused_and_its_files_survive(tmp_path):
    gate = stand_in(tmp_path)
    out = tmp_path / "unreadable"
    out.mkdir()
    # A file with the name of a render: a run that got past the guard would truncate it.
    victim = out / "write-minimal.md"
    victim.write_text("keep", encoding="utf-8")
    out.chmod(0o300)  # write and search, but no read: `ls` fails, writes still work
    try:
        assert run_gate(gate, out).returncode == REFUSED
    finally:
        out.chmod(0o700)
    assert victim.read_text(encoding="utf-8") == "keep"
    assert not (tmp_path / "lint-argv").exists()


def test_a_dangling_symlink_as_the_output_path_is_refused_and_not_followed(tmp_path):
    gate = stand_in(tmp_path)
    target = tmp_path / "nowhere"
    out = tmp_path / "link"
    out.symlink_to(target)
    assert run_gate(gate, out).returncode == REFUSED
    assert not target.exists()
    assert out.is_symlink()


@pytest.mark.parametrize("slash", ["", "/"])
def test_a_symlink_to_a_directory_is_refused_and_the_directory_stays_empty(tmp_path, slash):
    gate = stand_in(tmp_path)
    real = tmp_path / "real"
    real.mkdir()
    link = tmp_path / "link"
    link.symlink_to(real, target_is_directory=True)
    # A Path would drop the slash, so pass text.
    assert run_gate(gate, f"{link}{slash}").returncode == REFUSED
    assert list(real.iterdir()) == []


def test_a_file_that_appears_in_the_output_directory_during_the_run_is_not_truncated(
    tmp_path,
):
    gate = stand_in(tmp_path)
    out = tmp_path / "out"
    racer = out / "review-update-self.md"
    result = run_gate(gate, out, {"RACE_FILE": str(racer)})
    assert result.returncode == 1
    assert racer.read_text(encoding="utf-8") == "mine\n"


@pytest.mark.parametrize("make_dir", [False, True])
def test_a_missing_or_empty_output_directory_is_used(tmp_path, make_dir):
    gate = stand_in(tmp_path)
    out = tmp_path / "out"
    if make_dir:
        out.mkdir()
    assert run_gate(gate, out).returncode == 0
    assert (out / "write-minimal.md").is_file()


@pytest.mark.parametrize("name", ["\n", "\n\n"])
def test_an_entry_named_only_with_newlines_makes_the_directory_non_empty(tmp_path, name):
    # `$(ls -A)` strips trailing newlines, so such an entry once looked like no entry.
    gate = stand_in(tmp_path)
    out = tmp_path / "out"
    out.mkdir()
    (out / name).write_text("keep", encoding="utf-8")
    result = run_gate(gate, out)
    assert result.returncode == REFUSED, result.stdout + result.stderr
    assert "is not empty" in result.stderr
    assert [p.name for p in out.iterdir()] == [name]


def test_a_listing_that_fails_is_refused_with_exit_2(tmp_path):
    gate = stand_in(tmp_path)
    find = tmp_path / "find"
    find.write_text("#!/bin/sh\nexit 1\n", encoding="utf-8")
    find.chmod(0o755)
    out = tmp_path / "out"
    out.mkdir()
    render = out / "write-minimal.md"
    render.write_text("mine\n", encoding="utf-8")
    result = run_gate(gate, out)
    assert result.returncode == REFUSED, result.stdout + result.stderr
    assert "cannot list" in result.stderr
    assert render.read_text(encoding="utf-8") == "mine\n"
    assert [p.name for p in out.iterdir()] == [render.name]
    assert not (tmp_path / "lint-argv").exists()


def test_an_empty_relative_directory_named_bang_is_used(tmp_path):
    gate = stand_in(tmp_path)
    (tmp_path / "!").mkdir()
    result = run_gate(gate, "!", cwd=tmp_path)
    assert result.returncode == 0, result.stdout + result.stderr
    assert (tmp_path / "!" / "write-minimal.md").is_file()


def test_a_non_empty_relative_directory_named_bang_is_refused(tmp_path):
    # `find !` reads the name as an expression and lists nothing, so it once looked empty.
    gate = stand_in(tmp_path)
    (tmp_path / "!").mkdir()
    (tmp_path / "!" / "keep").write_text("keep", encoding="utf-8")
    result = run_gate(gate, "!", cwd=tmp_path)
    assert result.returncode == REFUSED, result.stdout + result.stderr
    assert "is not empty" in result.stderr
    assert [p.name for p in (tmp_path / "!").iterdir()] == ["keep"]


def test_an_output_path_with_a_leading_dash_is_not_read_as_an_option(tmp_path):
    gate = stand_in(tmp_path)
    result = run_gate(gate, "-q/", cwd=tmp_path)
    assert result.returncode == 0, result.stdout + result.stderr
    assert (tmp_path / "-q" / "write-minimal.md").is_file()


@pytest.mark.skipif(os.geteuid() == 0, reason="root creates a directory anywhere")
def test_a_parent_that_cannot_be_created_is_refused_with_exit_2(tmp_path):
    gate = stand_in(tmp_path)
    locked = tmp_path / "locked"
    locked.mkdir()
    locked.chmod(0o500)
    try:
        result = run_gate(gate, locked / "sub" / "out")
    finally:
        locked.chmod(0o700)
    assert result.returncode == REFUSED, result.stdout + result.stderr
    assert "cannot create" in result.stderr
