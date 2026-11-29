"""The user-text-literal rule covers the sources of every crate.

`ast-grep test` cannot check the rule's `files` and `ignores` globs, because it runs each
case on a snippet. These tests copy the real rule into a scratch tree, add a source file with
a literal message, and run `ast-grep scan` there, so a crate that the globs leave out shows up
as a missing finding.

They need ast-grep. The Rust static job in CI has it and sets REQUIRE_AST_GREP=1, so there a
missing binary fails the test instead of skipping it.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
RULE = Path("ast-grep") / "rules" / "user-text-literal.yml"
LITERAL = 'pub fn f() {\n    println!("could not read the file");\n}\n'


@pytest.fixture
def ast_grep() -> None:
    if shutil.which("ast-grep") is None:
        if os.environ.get("REQUIRE_AST_GREP"):
            pytest.fail("ast-grep is not on PATH but REQUIRE_AST_GREP is set")
        pytest.skip("ast-grep is not on PATH")


def scan(
    tmp_path: Path,
    files: dict[str, str],
    *,
    rule: str | None = None,
    inline: str | None = None,
) -> list[dict]:
    """The findings of `ast-grep scan` on a scratch tree that holds the rule and `files`."""
    (tmp_path / RULE.parent).mkdir(parents=True)
    text = rule if rule is not None else (ROOT / RULE).read_text(encoding="utf-8")
    (tmp_path / RULE).write_text(text, encoding="utf-8")
    (tmp_path / "sgconfig.yml").write_text("ruleDirs:\n  - ast-grep/rules\n")
    for source, content in files.items():
        target = tmp_path / source
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
    command = ["ast-grep", "scan", "--json=compact"]
    if inline is not None:
        command += ["--inline-rules", inline]
    done = subprocess.run(command, cwd=tmp_path, capture_output=True, text=True, check=False)
    assert done.returncode in (0, 1), done.stderr
    return json.loads(done.stdout)


def flagged(tmp_path: Path, *sources: str, text: str = LITERAL) -> list[str]:
    """The files of a scratch tree that the real rule flags, given `text` at each source."""
    findings = scan(tmp_path, {source: text for source in sources})
    return sorted({finding["file"] for finding in findings})


@pytest.mark.parametrize(
    "source",
    [
        pytest.param("crates/slopvac-comments/src/lib.rs", id="comments"),
        pytest.param("crates/slopvac-fs/src/lib.rs", id="fs"),
        pytest.param("crates/slopvac-a-new-crate/src/inner/mod.rs", id="a-crate-not-yet-written"),
    ],
)
def test_a_literal_message_in_any_crate_is_flagged(ast_grep: None, tmp_path: Path, source: str) -> None:
    assert flagged(tmp_path, source) == [source]


def test_a_literal_message_in_a_crate_test_directory_is_not_flagged(
    ast_grep: None, tmp_path: Path
) -> None:
    assert flagged(tmp_path, "crates/slopvac-fs/tests/io.rs") == []


@pytest.mark.parametrize(
    ("ignored", "sibling"),
    [
        pytest.param(
            "crates/slopvac/src/messages.rs",
            "crates/slopvac/src/a_new_module.rs",
            id="permanent-exact-file",
        ),
        pytest.param(
            "crates/slopvac-schemas/src/main.rs",
            "crates/slopvac-schemas/src/error.rs",
            id="permanent-exact-file-in-a-generator",
        ),
        pytest.param(
            "crates/slopvac-context/src/reference.rs",
            "crates/slopvac-context/src/a_new_module.rs",
            id="permanent-generated-page",
        ),
        pytest.param(
            "crates/slopvac-rules/src/ext.rs",
            "crates/slopvac-rules/src/a_new_module.rs",
            id="temporary-exact-file",
        ),
        pytest.param(
            "crates/slopvac-packs/src/manifest.rs",
            "crates/slopvac-packs/src/a_new_module.rs",
            id="temporary-exact-file-in-packs",
        ),
        pytest.param(
            "crates/slopvac-pcre2/src/ffi.rs",
            "crates/slopvac-pcre2/src/a_new_module.rs",
            id="temporary-exact-file-in-pcre2",
        ),
        pytest.param(
            "crates/slopvac-context/src/declared.rs",
            "crates/slopvac-context/src/a_new_module.rs",
            id="temporary-exact-file-with-tag-evidence",
        ),
        pytest.param(
            "crates/slopvac-context/src/builtin/sentence.rs",
            "crates/slopvac-context/src/builtin/a_new_module.rs",
            id="temporary-exact-file-with-tag-evidence-in-builtin",
        ),
        pytest.param(
            "crates/slopvac/src/report/fields.rs",
            "crates/slopvac/src/report/a_new_module.rs",
            id="exact-file-in-a-directory",
        ),
    ],
)
def test_an_exact_file_ignore_leaves_its_siblings_flagged(
    ast_grep: None, tmp_path: Path, ignored: str, sibling: str
) -> None:
    assert flagged(tmp_path, ignored, sibling) == [sibling]


@pytest.mark.parametrize(
    "ignored",
    [
        pytest.param("crates/frontmatter-spans/src/lib.rs", id="frontmatter-spans-top"),
        pytest.param("crates/frontmatter-spans/src/inner/mod.rs", id="frontmatter-spans-deep"),
        pytest.param("crates/slopvac-messages-derive/src/lib.rs", id="messages-derive"),
    ],
)
def test_a_crate_wide_ignore_covers_the_crate_and_no_other(
    ast_grep: None, tmp_path: Path, ignored: str
) -> None:
    other = "crates/slopvac-fs/src/lib.rs"
    assert flagged(tmp_path, ignored, other) == [other]


@pytest.mark.parametrize(
    ("ignored", "near_name"),
    [
        pytest.param(
            "crates/slopvac-messages-derive/src/lib.rs",
            "crates/slopvac-messages/src/lib.rs",
            id="messages-derive-and-messages",
        ),
        pytest.param(
            "crates/frontmatter-spans/src/lib.rs",
            "crates/frontmatter-spans-extra/src/lib.rs",
            id="frontmatter-spans-and-a-longer-name",
        ),
    ],
)
def test_a_crate_wide_ignore_leaves_a_crate_with_a_near_name_flagged(
    ast_grep: None, tmp_path: Path, ignored: str, near_name: str
) -> None:
    assert flagged(tmp_path, ignored, near_name) == [near_name]


# A structural control: an `evidence:` initializer outside `slopvac-context`, shaped like the
# `Evidence` of `slopvac-styles/src/detect.rs`. The rule has no evidence exemption, so it must
# flag the literal here.
STYLES_EVIDENCE = """pub fn probe(n: usize) -> Suggestion {
    Suggestion {
        style: String::new(),
        preset: None,
        evidence: Evidence {
            file: String::new(),
            line: 1,
            text: format!("found {} problems", n),
        },
    }
}
"""


def test_an_evidence_initializer_outside_the_context_crate_is_flagged(
    ast_grep: None, tmp_path: Path
) -> None:
    source = "crates/slopvac-styles/src/probe.rs"
    assert flagged(tmp_path, source, text=STYLES_EVIDENCE) == [source]


EVIDENCE_FILES = [
    "crates/slopvac-context/src/declared.rs",
    "crates/slopvac-context/src/builtin/sentence.rs",
]

# The five expressions that build the evidence of a context tag at this commit, as (file,
# 1-based line).
EVIDENCE_SITES = [
    ("crates/slopvac-context/src/builtin/sentence.rs", 86),
    ("crates/slopvac-context/src/builtin/sentence.rs", 94),
    ("crates/slopvac-context/src/builtin/sentence.rs", 235),
    ("crates/slopvac-context/src/builtin/sentence.rs", 240),
    ("crates/slopvac-context/src/declared.rs", 88),
]

# The exact expressions that build the evidence of a context tag. Each relation names the
# parent it needs, so a `format!` nested anywhere else does not match:
# - a `format!` that is the value of the `evidence:` field of a `Tag { ... }` struct
#   expression, alone or as the receiver of `.into()`.
# - a `format!` that the evidence closure, the fourth argument of `sentence_tags`, returns.
#   The closure returns `Ok(...)` through a `return` whose nearest closure or function is that
#   closure, or as the last expression of its body. The `format!` sits in it as
#   `Ok(Some(format!(...)))` or as the body of the closure in `Ok(x.map(|m| format!(...)))`.
# The arguments of a macro are a token tree to ast-grep, so the rule reports a `format!` inside
# another macro only as part of the outer macro, and the guard judges that outer finding.
EVIDENCE_SHAPES = """id: evidence-shapes
language: rust
severity: error
message: evidence
utils:
  tag-evidence-field:
    kind: field_initializer
    has: {field: field, regex: '^evidence$'}
    inside:
      kind: field_initializer_list
      inside:
        kind: struct_expression
        field: body
        has: {field: name, regex: '^Tag$'}
  sentence-closure:
    kind: closure_expression
    nthChild:
      position: 4
      ofRule:
        not:
          any: [{kind: line_comment}, {kind: block_comment}]
    inside:
      kind: arguments
      inside:
        kind: call_expression
        field: arguments
        has: {field: function, kind: identifier, regex: '^sentence_tags$'}
  closure-result:
    kind: call_expression
    has: {field: function, kind: identifier, regex: '^Ok$'}
    any:
      - inside:
          kind: return_expression
          inside:
            kind: closure_expression
            matches: sentence-closure
            stopBy:
              any:
                - {kind: closure_expression}
                - {kind: function_item}
      - nthChild:
          position: 1
          reverse: true
          ofRule:
            not:
              any: [{kind: line_comment}, {kind: block_comment}]
        inside:
          kind: block
          inside:
            kind: closure_expression
            field: body
            matches: sentence-closure
rule:
  kind: macro_invocation
  has: {field: macro, kind: identifier, regex: '^format$'}
  any:
    - inside:
        field: value
        matches: tag-evidence-field
    - inside:
        kind: field_expression
        field: value
        has: {field: field, regex: '^into$'}
        inside:
          kind: call_expression
          field: function
          has: {field: arguments, regex: '^\\(\\s*\\)$'}
          inside:
            field: value
            matches: tag-evidence-field
    - inside:
        kind: arguments
        inside:
          kind: call_expression
          field: arguments
          has: {field: function, kind: identifier, regex: '^Some$'}
          inside:
            kind: arguments
            inside:
              kind: call_expression
              field: arguments
              matches: closure-result
    - inside:
        kind: closure_expression
        field: body
        inside:
          kind: arguments
          inside:
            kind: call_expression
            field: arguments
            has:
              field: function
              kind: field_expression
              has: {field: field, regex: '^map$'}
            inside:
              kind: arguments
              inside:
                kind: call_expression
                field: arguments
                matches: closure-result
"""


def without_ignores(rule: str, *paths: str) -> str:
    for path in paths:
        entry = f"  - {path}\n"
        assert rule.count(entry) == 1, path
        rule = rule.replace(entry, "")
    return rule


def real_evidence_files() -> dict[str, str]:
    return {path: (ROOT / path).read_text(encoding="utf-8") for path in EVIDENCE_FILES}


def span(finding: dict) -> tuple[str, int, int]:
    """A finding's file and full byte range."""
    offsets = finding["range"]["byteOffset"]
    return finding["file"], offsets["start"], offsets["end"]


def evidence_scan(tmp_path: Path, files: dict[str, str]) -> tuple[list[dict], list[dict], list[dict]]:
    """The rule's findings on `files` with the two evidence ignores removed, the matches of
    `EVIDENCE_SHAPES`, and the findings whose full range is not one of those matches."""
    rule = without_ignores((ROOT / RULE).read_text(encoding="utf-8"), *EVIDENCE_FILES)
    found = scan(tmp_path / "rule", files, rule=rule)
    shapes = [
        f
        for f in scan(tmp_path / "shapes", files, rule=rule, inline=EVIDENCE_SHAPES)
        if f["ruleId"] == "evidence-shapes"
    ]
    evidence = {span(f) for f in shapes}
    stray = [f for f in found if span(f) not in evidence]
    return found, shapes, stray


def test_the_evidence_shapes_match_exactly_the_known_evidence_sites(
    ast_grep: None, tmp_path: Path
) -> None:
    _, shapes, _ = evidence_scan(tmp_path, real_evidence_files())
    sites = sorted((f["file"], f["range"]["start"]["line"] + 1) for f in shapes)
    assert sites == EVIDENCE_SITES


def test_every_finding_in_the_evidence_files_is_tag_evidence(ast_grep: None, tmp_path: Path) -> None:
    found, shapes, _ = evidence_scan(tmp_path, real_evidence_files())
    assert sorted(span(f) for f in found) == sorted(span(f) for f in shapes)


SENTENCE = EVIDENCE_FILES[1]
DECLARED = EVIDENCE_FILES[0]


@pytest.mark.parametrize(
    ("target", "planted", "expected"),
    [
        pytest.param(
            DECLARED,
            'fn planted() { println!("cannot read the file"); }',
            ['println!("cannot read the file")'],
            id="a-print",
        ),
        pytest.param(
            DECLARED,
            'fn planted() { let _unused = format!("cannot read {}", 1); }',
            ['format!("cannot read {}", 1)'],
            id="a-format-outside-the-evidence",
        ),
        pytest.param(
            DECLARED,
            "fn planted(g: &str) -> Tag { Tag { kind: String::new(), span: 0..1, confidence: 1.0,"
            ' evidence: label(format!("genre name {g}")).into() } }',
            ['format!("genre name {g}")'],
            id="a-format-in-a-call-in-the-evidence-value",
        ),
        pytest.param(
            DECLARED,
            "fn planted(g: &str) -> Tag { Tag { kind: String::new(), span: 0..1, confidence: 1.0,"
            ' evidence: format!("declared by genre {g}").help("Print the report") } }',
            [
                'format!("declared by genre {g}")',
                'format!("declared by genre {g}").help("Print the report")',
            ],
            id="a-help-call-that-starts-with-the-evidence-format",
        ),
        pytest.param(
            SENTENCE,
            "fn planted(doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), Error> {"
            ' sentence_tags(doc, &format!("kind of {}", 1), 0.5, |_| Ok(None), sink) }',
            ['format!("kind of {}", 1)'],
            id="a-format-in-another-sentence-tags-argument",
        ),
        pytest.param(
            SENTENCE,
            "fn planted(doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), Error> {"
            ' sentence_tags(doc, "k", 0.5, |s| { emit(format!("found a marker {s}")); Ok(None) },'
            " sink) }",
            ['format!("found a marker {s}")'],
            id="a-format-in-the-closure-that-is-printed",
        ),
        pytest.param(
            SENTENCE,
            "fn planted(doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), Error> {"
            ' sentence_tags(doc, "k", 0.5, |s| { let shown = format!("found a marker {s}");'
            " emit(&shown); Ok(None) }, sink) }",
            ['format!("found a marker {s}")'],
            id="a-format-in-the-closure-that-is-bound",
        ),
        pytest.param(
            SENTENCE,
            "fn planted(doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), Error> {"
            ' sentence_tags(doc, "k", 0.5, |s| { let f = || { return Ok(Some(format!("found a'
            ' marker {s}"))); }; Ok(None) }, sink) }',
            ['format!("found a marker {s}")'],
            id="a-format-returned-from-an-inner-closure",
        ),
    ],
)
def test_a_planted_literal_in_an_evidence_file_is_not_tag_evidence(
    ast_grep: None, tmp_path: Path, target: str, planted: str, expected: list[str]
) -> None:
    files = real_evidence_files()
    files[target] += f"\n{planted}\n"
    _, _, stray = evidence_scan(tmp_path, files)
    assert sorted((f["file"], f["text"]) for f in stray) == [(target, text) for text in expected]
