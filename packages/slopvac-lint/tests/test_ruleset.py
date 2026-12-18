"""Ruleset integrity.


These tests are the reason the shipped rules can be trusted. A rule whose pattern
stopped firing passes every document, which is indistinguishable from clean prose,
so every claim a rule makes about itself is checked here.
"""

from __future__ import annotations

from pathlib import Path

import pytest
import regex as re
from pydantic import ValidationError

from slopvac.config import Severity
from slopvac.engine import build_substitution_pattern, rule_pattern
from slopvac.model import Example, Rule, RuleKind, Tier
from slopvac.rules import (
    RuleLoadError,
    _load_documents,
    _read_sources,
    _verify_examples,
    inject_locale_rule,
    load_ruleset,
)

_LEXICAL = (RuleKind.TOKENS, RuleKind.PATTERN, RuleKind.SUBSTITUTION)


@pytest.fixture(scope="module")
def ruleset():
    return load_ruleset()


def test_ruleset_loads_and_verifies(ruleset):
    """load_ruleset raises on any rule that fails validation, or the example proof
    when it is not a cache hit, so reaching here is the assertion."""
    assert ruleset.rules
    assert ruleset.categories


def test_every_shipped_example_proves_its_own_pattern():
    """THIS TEST PROVES THE SHIPPED EXAMPLES. A lint reuses a cached load once these
    exact files pass, so a lint does not prove them on every run. This test proves
    them on every suite run regardless of the cache: `verify=False` neither reads
    nor writes it, and the proof runs explicitly."""
    shipped = load_ruleset(verify=False)
    problems = [
        problem
        for category in shipped.categories.values()
        for problem in _verify_examples(category.rules, category.id)
    ]
    assert not problems, "\n".join(problems)


def test_a_shipped_example_that_stops_matching_fails_the_proof():
    """The negative control for the proof above: swap one shipped example's
    `bad` and `good`, so the bad text stops firing and the fix fires."""
    shipped = load_ruleset(verify=False)
    rule = next(
        r for r in shipped.rules if r.kind in _LEXICAL and any(e.good for e in r.examples)
    )
    example = next(e for e in rule.examples if e.good)
    swapped = rule.model_copy(
        update={"examples": [Example(bad=example.good, good=example.bad)]}
    )
    problems = _verify_examples([swapped], "shipped")
    assert len(problems) == 2, problems
    assert "'bad' text does not match its own pattern" in problems[0]
    assert "fires on its own fix" in problems[1]


def test_libyaml_builds_the_same_documents_as_the_pure_parser():
    """The loader parses with libyaml for speed. The pure parser is the reference."""
    import yaml

    shipped = _read_sources([])
    assert shipped
    for origin, text in shipped:
        reference = [d for d in yaml.safe_load_all(text) if d is not None]
        assert _load_documents(text, origin) == reference, origin


def test_invalid_yaml_reports_the_pure_parser_message(tmp_path):
    """libyaml words its errors differently and drops the quoted source line, so the
    loader parses a file it rejects again with the pure parser and reports that
    message."""
    import yaml

    text = "id: x\nrules:\n  - id: [unclosed\n    name: y\n"
    (tmp_path / "broken.yml").write_text(text, encoding="utf-8")
    with pytest.raises(yaml.YAMLError) as reference:
        list(yaml.safe_load_all(text))
    with pytest.raises(RuleLoadError) as caught:
        load_ruleset(extra_dirs=[tmp_path])
    assert str(caught.value) == f"{tmp_path / 'broken.yml'}: invalid YAML: {reference.value}"


def test_input_only_the_pure_parser_accepts_still_loads():
    """libyaml refuses a lone-surrogate escape that the pure parser accepts."""
    assert _load_documents('a: "\\ud800"\n', "probe") == [{"a": "\ud800"}]


def test_every_rule_has_provenance(ruleset):
    """A rule nobody can trace is a rule nobody can argue with."""
    for rule in ruleset.all_rules:
        assert rule.provenance.source, f"{rule.qualified_id} has no source"


def test_ste_refs_are_issue_qualified(ruleset):
    """Rule numbers are not portable across issues: Issue 7 rule 2.3 became
    Issue 9 rule 4.5. An unqualified reference is therefore ambiguous."""
    for rule in ruleset.all_rules:
        ref = rule.provenance.ste_ref
        if ref is None:
            continue
        assert re.fullmatch(r"\d+:(?:\d+\.\d+|GR-\d+)", ref), (
            f"{rule.qualified_id} has a non-issue-qualified ref: {ref}"
        )


def test_qualified_ids_are_unique(ruleset):
    ids = [r.qualified_id for r in ruleset.all_rules]
    duplicates = {i for i in ids if ids.count(i) > 1}
    assert not duplicates, f"duplicate rule ids: {duplicates}"


def test_checked_and_judgement_rules_partition_the_catalogue(ruleset):
    """`rules` is the lint surface; judgement rules reach only the guidance."""
    checked = {rule.qualified_id for rule in ruleset.rules}
    judgement = {rule.qualified_id for rule in ruleset.judgement_rules}
    assert "prose-scope.mixed-content-types" in judgement
    assert not checked & judgement
    assert checked | judgement == {rule.qualified_id for rule in ruleset.all_rules}
    assert {
        "ai-tells-structure.negative-inventory-core",
        "ai-tells-structure.negative-guarantee-core",
        "ai-tells-agentic.formulaic-universal-heading",
        "prose-scope.formulaic-subject-verb-slogan",
        "ai-tells-structure.contrastive-inversion-frames",
    } <= checked
    assert {
        "ai-tells-structure.negative-inventory-remainder",
        "prose-discipline.negative-guarantee-remainder",
        "ai-tells-content-shape.unasked-for-rationale",
        "ai-tells-structure.contrastive-inversion-remainder",
        "prose-scope.code-change-prose-scope",
    } <= judgement
    assert all(rule.kind is RuleKind.JUDGEMENT for rule in ruleset.judgement_rules)
    assert ruleset.by_id("orwell.concrete-floor") is not None


def test_every_judgement_rule_is_askable(ruleset):
    """A judgement rule exists to be asked: it needs a question, and it can never
    be suppressed, because it never emits a finding to suppress."""
    for rule in ruleset.judgement_rules:
        assert rule.judgement_question, rule.qualified_id
        assert not rule.exceptions, rule.qualified_id
        assert rule.severity is Severity.SUGGESTION, rule.qualified_id


def test_remainder_rules_name_a_partner_that_exists(ruleset):
    """A `-remainder` question covers only what its mechanical partner cannot
    name, so the partner it cites must still be in the catalogue."""
    known = {rule.qualified_id for rule in ruleset.rules}
    for rule in ruleset.judgement_rules:
        note = " ".join((rule.provenance.note or "").split())
        match = re.search(r"Judgement remainder of ([a-z-]+\.[a-z0-9-]+)", note)
        if match:
            assert match.group(1) in known, f"{rule.qualified_id} cites {match.group(1)}"


@pytest.mark.parametrize("genre", ["consumer", "reference", "change-comms", "internal"])
def test_every_judgement_category_is_on_each_genre_checklist_but_informal(ruleset, genre):
    """`slopvac rules --kind judgement --genre <genre>` is the review checklist. A
    judgement category missing from a genre drops its questions from that review;
    2.16.0 left 41 of the 67 off `reference`, the genre of agent guidance and
    runbooks. `informal` (the relaxed profile) keeps its own short list."""
    missing = sorted(
        {
            rule.category
            for rule in ruleset.judgement_rules
            if genre not in ruleset.categories[rule.category].recommended_for
        }
    )
    assert not missing, f"{genre} omits judgement categories: {missing}"


def _judgement_record(**fields) -> dict:
    record = {
        "id": "probe",
        "name": "probe",
        "kind": "judgement",
        "message": "probe",
        "judgement_question": "Does the sentence add a fact?",
        "provenance": {"source": "test"},
    }
    record.update(fields)
    return {k: v for k, v in record.items() if v is not None}


@pytest.mark.parametrize(
    ("fields", "error"),
    [
        ({"judgement_question": None}, "requires `judgement_question`"),
        ({"exceptions": ["quotation"]}, "cannot declare `exceptions`"),
        (
            {"kind": "pattern", "pattern": "x", "examples": [{"bad": "x"}]},
            "`judgement_question` is not valid for kind=pattern",
        ),
    ],
)
def test_judgement_validation(fields, error):
    with pytest.raises(ValidationError, match=re.escape(error)):
        Rule.model_validate(_judgement_record(**fields))


def test_a_judgement_rule_never_ships_a_real_severity():
    rule = Rule.model_validate(_judgement_record(severity="error"))
    assert rule.severity is Severity.SUGGESTION


def _pattern_record(**fields):
    record = {
        "id": "probe",
        "name": "probe",
        "kind": "pattern",
        "message": "probe",
        "pattern": "x",
        "provenance": {"source": "test"},
    }
    record.update(fields)
    return record


@pytest.mark.parametrize(
    "contexts",
    [
        {"only": ["requirement"]},
        {"skip": ["code-fence", "quotation"]},
        {"only": [], "skip": ["quotation"]},
    ],
)
def test_a_rule_accepts_a_context_gate(contexts):
    rule = Rule.model_validate(_pattern_record(contexts=contexts))
    assert rule.contexts.model_dump(exclude_none=True) == contexts


@pytest.mark.parametrize(
    ("contexts", "error"),
    [
        ({}, "must set `only` or `skip`"),
        ({"only": ["Bad Tag"]}, "String should match pattern"),
        ({"skip": ["a", "a"]}, "lists a tag twice"),
        ({"only": ["a"], "when": ["b"]}, "Extra inputs are not permitted"),
    ],
)
def test_a_malformed_context_gate_is_rejected(contexts, error):
    with pytest.raises(ValidationError, match=re.escape(error)):
        Rule.model_validate(_pattern_record(contexts=contexts))


def test_a_context_gate_does_not_change_what_the_rule_matches():
    gated = Rule.model_validate(_pattern_record(contexts={"only": ["requirement"]}))
    plain = Rule.model_validate(_pattern_record())
    assert rule_pattern(gated).pattern == rule_pattern(plain).pattern


def test_reads_better_is_never_an_exception(ruleset):
    """The whole point of the annotation contract: an unnamed override collapses
    the ruleset, which is what Orwell's sixth rule does in an automated pipeline."""
    for rule in ruleset.rules:
        for exception in rule.exceptions:
            assert exception not in {"reads-better", "readability", "flow", "style"}, (
                f"{rule.qualified_id} admits a taste exception: {exception}"
            )


def test_every_lexical_rule_has_an_example(ruleset):
    """An example is the rule's own regression test. Without one, a pattern can
    rot silently."""
    for rule in ruleset.rules:
        if rule.kind in (RuleKind.TOKENS, RuleKind.PATTERN, RuleKind.SUBSTITUTION):
            assert rule.examples, f"{rule.qualified_id} ships no example"


def _pcre2_problems(source: str) -> list[str]:
    """Find constructs that Python `regex` accepts and PCRE2 rejects.

    PCRE2 has no `\\uXXXX` or `\\UXXXXXXXX` escapes, and it needs every
    lookbehind to have a bounded length. Python-only rules may not use either,
    because the Rust port compiles the same YAML with PCRE2.
    """
    problems: list[str] = []
    in_class = False
    lookbehind_depths: list[int] = []  # paren depth of each open lookbehind
    depth = 0
    i = 0
    while i < len(source):
        char = source[i]
        if char == "\\":
            nxt = source[i + 1 : i + 2]
            if nxt in ("u", "U"):
                problems.append(f"\\{nxt} escape at {i}; use the literal character")
            i += 2
            continue
        if in_class:
            in_class = char != "]"
        elif char == "[":
            in_class = True
            # A `]` first in the class, or right after `^`, is a literal member.
            start = i + (2 if source.startswith("[^", i) else 1)
            if source.startswith("]", start):
                i = start
        elif char == "(":
            depth += 1
            if source.startswith(("(?<=", "(?<!"), i):
                lookbehind_depths.append(depth)
        elif char == ")":
            if lookbehind_depths and lookbehind_depths[-1] == depth:
                lookbehind_depths.pop()
            depth -= 1
        elif lookbehind_depths and (
            char in "*+" or re.match(r"\{\d*,\}", source[i:])
        ):
            problems.append(f"unbounded quantifier {char!r} inside a lookbehind at {i}")
        i += 1
    return problems


@pytest.mark.parametrize(
    ("source", "expected"),
    [
        (r"(?<=\bthat\s{1,3})will", 0),
        (r"(?<=\bthat\s+)will", 1),
        (r"(?<![\w-]+)x", 1),
        (r"(?<=a{2,})x", 1),
        (r"(?<=[+*]a)x\s+", 0),
        (r"x+(?<=a)", 0),
        (r"(?<=[])]a+)x", 1),
        (r"(?<=[^])]a+)x", 1),
        (r"(?<=[]]a)x+", 0),
        (r"[\u2014]", 1),
        (r"\\u2014", 0),
        ("\u2014 [\U0001F300-\U0001FAFF]", 0),
    ],
)
def test_pcre2_guard_flags_only_pcre2_incompatible_syntax(source, expected):
    assert len(_pcre2_problems(source)) == expected


def _future_tense_fires(text: str, ruleset) -> bool:
    rule = next(r for r in ruleset.rules if r.qualified_id == "prose-craft.future-tense")
    return bool(rule_pattern(rule).search(text))


@pytest.mark.parametrize(
    ("text", "fires"),
    [
        # The clause exception skips `will be` after `that` + 1-3 whitespace chars.
        ("The files that   will be visible.", False),
        ("The files that    will be visible.", True),
        # After which/where/when/what, the gap before `will` is 1-3 whitespace chars.
        ("It lists where   each will be freed.", False),
        ("It lists where    each will be freed.", True),
        ("It lists where each   will be freed.", False),
        ("It lists where each    will be freed.", True),
        # Each intervening word is at most 40 characters.
        (f"It lists where {'a' * 40} will be freed.", False),
        (f"It lists where {'a' * 41} will be freed.", True),
        # At most two intervening words.
        ("It lists where each buffer will be freed.", False),
        ("It lists where each old buffer will be freed.", True),
    ],
)
def test_future_tense_clause_exception_is_bounded(ruleset, text, fires):
    assert _future_tense_fires(text, ruleset) is fires


def test_every_lexical_pattern_is_pcre2_compatible(ruleset):
    """The Rust port compiles these patterns with PCRE2, which rejects `\\u`
    escapes and unbounded lookbehinds that Python `regex` accepts."""
    failures = []
    for rule in ruleset.rules:
        if rule.kind not in _LEXICAL:
            continue
        compiled = rule_pattern(rule)
        if compiled is None:
            continue
        failures += [f"{rule.qualified_id}: {p}" for p in _pcre2_problems(compiled.pattern)]
    assert not failures, "\n".join(failures)


def test_substitution_keys_resolve_to_a_replacement(ruleset):
    """A substitution rule must be able to name the fix for anything it matches.
    Keys are regex, so a direct dict lookup is not enough."""
    from slopvac.engine import match_substitution

    for rule in ruleset.rules:
        if rule.kind is not RuleKind.SUBSTITUTION or not rule.substitutions:
            continue
        pattern = re.compile(
            build_substitution_pattern(rule.substitutions),
            re.IGNORECASE if rule.ignore_case else 0,
        )
        for example in rule.examples:
            match = pattern.search(example.bad)
            assert match, f"{rule.qualified_id}: example does not match"
            replacement = match_substitution(rule.substitutions, match.group(0))
            assert replacement is not None, (
                f"{rule.qualified_id}: matched {match.group(0)!r} but no "
                f"replacement resolved"
            )


def test_tier_values_are_complete(ruleset):
    for rule in ruleset.rules:
        for profile in ("strict", "normal", "relaxed"):
            assert isinstance(rule.tier_for(profile), Tier)


def test_relaxed_is_never_stricter_than_normal_except_by_design(ruleset):
    """Two rules invert the tier ordering deliberately. Every OTHER rule must not,
    because an unexplained inversion is a mistake."""
    allowed = {"meta.invalid-suppression"}
    ranks = {Tier.EXCLUDED: 0, Tier.ADVISORY: 1, Tier.ENFORCED: 2}
    for rule in ruleset.rules:
        if rule.qualified_id in allowed:
            continue
        relaxed = ranks[rule.tier_for("relaxed")]
        normal = ranks[rule.tier_for("normal")]
        assert relaxed <= normal, (
            f"{rule.qualified_id} is stricter at relaxed than at normal"
        )


# --- locale ------------------------------------------------------------------


@pytest.mark.parametrize("tag", ["en-US", "en-GB"])
def test_locale_rule_generates_and_verifies(tag):
    """The generated rule goes through the same validation as a YAML rule, so a
    direction that inverted would fail to load rather than rewrite prose
    backwards."""
    ruleset = load_ruleset()
    note = inject_locale_rule(ruleset, tag)
    assert note is None, note
    rule = ruleset.by_id("ste-words.spelling")
    assert rule is not None
    assert rule.substitutions
    assert tag in rule.name


def test_locale_und_disables_without_error():
    ruleset = load_ruleset()
    assert inject_locale_rule(ruleset, "und") is None
    assert ruleset.by_id("ste-words.spelling") is None


def test_unknown_locale_reports_rather_than_raises():
    """A typo in locale.default must not stop the other 200 rules running."""
    ruleset = load_ruleset()
    note = inject_locale_rule(ruleset, "en-XX")
    assert note is not None
    assert "not known" in note
    assert ruleset.by_id("ste-words.spelling") is None


@pytest.mark.parametrize(
    "tag,text",
    [
        # Neither direction may rewrite correct technical prose. `program`,
        # `disk`, and `check` were all in the variant table at one point and all
        # three broke this.
        ("en-US", "The build checks the program on disk."),
        ("en-GB", "The build checks the program on disk."),
        ("en-US", "Set the color to gray and read the catalog."),
        ("en-GB", "Set the colour to grey and read the catalogue."),
        # CSS and web platform identifiers are American by specification.
        ("en-GB", "Set background-color and currentColor on the dialog."),
        # `whilst`, `amongst`, and `amidst` were in the table and are archaic
        # register rather than locale. The en-GB direction demanded `whilst` for
        # every `while`, which put 3 findings on this project's own README and
        # lowered its score for being written plainly. British technical writing
        # uses the short forms, so both directions must leave these alone.
        ("en-GB", "While the gate runs, it counts among the checks amid the rest."),
        ("en-US", "While the gate runs, it counts among the checks amid the rest."),
    ],
)
def test_locale_leaves_correct_prose_alone(tag, text):
    from slopvac.locale import resolve

    locale = resolve(tag)
    pattern = re.compile(build_substitution_pattern(locale.substitutions), re.I)
    hits = [m.group(0) for m in pattern.finditer(text)]
    assert not hits, f"{tag} would rewrite correct prose: {hits}"


@pytest.mark.parametrize(
    "tag,text,expected",
    [
        ("en-US", "The parser normalises the colour value.", "normalizes"),
        ("en-US", "The build cancelled the licence check.", "canceled"),
        ("en-GB", "The parser normalizes the color value.", "normalises"),
        ("en-GB", "The build canceled the license check.", "cancelled"),
    ],
)
def test_locale_catches_the_other_variant(tag, text, expected):
    from slopvac.engine import match_substitution
    from slopvac.locale import resolve

    locale = resolve(tag)
    pattern = re.compile(build_substitution_pattern(locale.substitutions), re.I)
    replacements = {
        match_substitution(locale.substitutions, m.group(0))
        for m in pattern.finditer(text)
    }
    assert expected in replacements, f"{tag}: got {replacements}"


def test_locale_inflections_are_generated():
    """`initialise` was caught and `initialises` was not, in the first revision of
    the hand-written rule. Generation exists to close that class of gap."""
    from slopvac.locale import resolve

    us = resolve("en-US").substitutions
    for form in ("initialise", "initialises", "initialised", "initialising"):
        assert form in us, f"{form} is missing from the en-US target map"


# --- schema tightening --------------------------------------------------------

_FIXTURES = Path(__file__).parent / "fixtures" / "rules"


def test_a_stray_kind_payload_is_a_load_error():
    """Exactly one kind-specific payload. A leftover field is not ignored."""
    with pytest.raises(RuleLoadError, match=r"stray-tokens.*`tokens`"):
        load_ruleset(extra_dirs=[_FIXTURES / "stray-payload"], verify=False)


def test_a_non_mapping_yaml_document_names_file_and_index(tmp_path):
    (tmp_path / "scalar.yml").write_text("just a string\n", encoding="utf-8")
    with pytest.raises(RuleLoadError, match=r"scalar\.yml: document 0 is a str"):
        load_ruleset(extra_dirs=[tmp_path], verify=False)

    (tmp_path / "scalar.yml").unlink()
    (tmp_path / "list.yml").write_text("- not\n- a mapping\n", encoding="utf-8")
    with pytest.raises(RuleLoadError, match=r"list\.yml: document 0 is a list"):
        load_ruleset(extra_dirs=[tmp_path], verify=False)


def test_empty_yaml_documents_are_allowed():
    ruleset = load_ruleset(extra_dirs=[_FIXTURES / "empty-docs"], verify=False)
    assert ruleset.by_id("empty-docs-probe.only-rule") is not None


def test_uncommented_starter_examples_load(tmp_path):
    """Every syntax-bearing commented example must be valid TOML config."""
    import tomllib

    from slopvac.templates import STARTER_CONFIG

    lines = []
    syntax = (
        "# [",
        "# [[",
        "# profile =",
        "# severity =",
        "# minimum_severity =",
        "# max_per_100_words =",
        "# files =",
        "# default =",
        "# allow =",
        "# path =",
        "# enabled =",
        "# binary =",
        "# config =",
        "# write =",
        "# review =",
    )
    for line in STARTER_CONFIG.format(profile="normal").splitlines():
        stripped = line.lstrip()
        lines.append(line[2:] if stripped.startswith(syntax) else line)
    path = tmp_path / "slopvac.toml"
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    tomllib.loads(path.read_text(encoding="utf-8"))
    from slopvac.config import load_config

    load_config(path, root=tmp_path)


def test_shipped_lexical_examples_fire_through_engine(ruleset):
    """The loader regex check is complemented by a batched native execution oracle."""
    from slopvac.analyze import parse
    from slopvac.config import Config, RuleSettings, Severity, resolve_for
    from slopvac.engine import Engine
    from slopvac.profiles import Profile, profile_rule_defaults

    profiles = ("strict", "normal", "relaxed")
    failures: list[str] = []
    for rule in ruleset.rules:
        if rule.kind not in (RuleKind.TOKENS, RuleKind.PATTERN, RuleKind.SUBSTITUTION):
            continue
        profile = next(
            (name for name in profiles if rule.tier_for(name) is Tier.ENFORCED), None
        )
        if profile is None:
            continue
        # A rule the profile ships off per rule is enforced by its tier and silent
        # by default. Its examples still have to fire, so ask for it the way a
        # project would; without this the oracle would skip exactly the rules whose
        # defaults changed and report nothing.
        default = profile_rule_defaults(Profile(profile)).get(rule.qualified_id)
        opt_in = (
            {rule.qualified_id: RuleSettings(severity=rule.severity)}
            if default is not None and default.severity is Severity.OFF
            else {}
        )
        config = Config(profile=profile, rules=opt_in)
        engine = Engine(ruleset.rules, resolve_for(config, Path("/repo/a.md")))
        for index, example in enumerate(rule.examples):
            bad = example.bad
            good = example.good
            if rule.scope.value == "heading":
                # YAML examples store the rendered heading text. Give native
                # parsing the Markdown marker that Vale's heading scope sees.
                if not bad.lstrip().startswith("#"):
                    bad = f"# {bad}"
                if good is not None and not good.lstrip().startswith("#"):
                    good = f"# {good}"
            bad_ids = {
                finding.rule_id for finding in engine.run(parse("a.md", bad + "\n"))
            }
            if rule.qualified_id not in bad_ids:
                failures.append(f"{rule.qualified_id} bad example {index}")
            if good is not None:
                good_ids = {
                    finding.rule_id for finding in engine.run(parse("a.md", good + "\n"))
                }
                if rule.qualified_id in good_ids:
                    failures.append(f"{rule.qualified_id} good example {index}")
    known_failures = {}
    unexpected = [
        failure for failure in failures if failure.split(" ", 1)[0] not in known_failures
    ]
    assert not unexpected, "\n".join(unexpected)


def _yaml_rule_counts() -> tuple[int, int]:
    """Total and judgement rule counts from the YAML text, independent of the loader."""
    rules_dir = Path(__file__).parents[1] / "src" / "slopvac" / "rules"
    total = judgement = 0
    for path in rules_dir.glob("*.yml"):
        for line in path.read_text(encoding="utf-8").splitlines():
            total += line.startswith("  - id: ")
            judgement += line == "    kind: judgement"
    return total, judgement


def test_loaded_catalogue_matches_the_yaml_text(ruleset):
    total, judgement = _yaml_rule_counts()
    assert len(ruleset.judgement_rules) == judgement
    assert len(ruleset.rules) + len(ruleset.judgement_rules) == total


def test_readme_rule_totals_match_the_yaml_text():
    """The README counts are prose with no generator, so they are checked here.

    Only the 2.x package README describes this catalogue. The root README
    documents the 3.x binary and states no 2.x rule count.
    """
    total, judgement = _yaml_rule_counts()
    checked = total - judgement
    root = Path(__file__).parents[3]
    for path in (root / "packages" / "slopvac-lint" / "README.md",):
        text = " ".join(path.read_text(encoding="utf-8").split())
        claims = re.findall(r"\b(\d+) (checked|judg(?:e)?ment) rules\b", text)
        assert claims, f"{path} states no rule count"
        expected = {"checked": checked, "judgment": judgement, "judgement": judgement}
        for number, kind in claims:
            assert int(number) == expected[kind], f"{path}: {number} {kind} rules"
