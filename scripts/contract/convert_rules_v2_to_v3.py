"""Convert 2.x rule YAML to v3 category instances.

Reads ``tests/fixtures/rules-2x/*.yml`` (or any directory of 2.x
rule files) and writes one ``<category>.json`` per category, valid against
``schemas/v3/category.schema.json``. Spec: docs/contract/rules.md.

    python scripts/contract/convert_rules_v2_to_v3.py OUT_DIR [--rules-dir DIR]
        [--tiers-out FILE] [--prune] [--check]

2.x ``tiers`` are dropped from the instances. ``--tiers-out`` writes them to one
JSON file keyed by ``<category>.<rule>`` so the profile mapping (slopvac-8l4.2.10)
can consume them. ``--prune`` deletes every other ``*.json`` in OUT_DIR, so a category
that the rules no longer define does not stay behind. ``--check`` writes nothing: it
converts into a temporary directory and exits 1 when OUT_DIR's ``*.json`` files differ
from that output by name (with ``--prune``, an extra file too) or by bytes.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import tempfile
import tomllib
from pathlib import Path

import yaml

DEFAULT_RULES_DIR = (
    Path(__file__).resolve().parents[2] / "tests/fixtures/rules-2x"
)
RULE_OVERRIDES_FILE = Path(__file__).resolve().parent / "v3_rule_overrides.json"
# Rules that 3.x ships and 2.x never had, as 2.x-shaped rules keyed by `<category>.<rule>`.
ADDED_RULES_FILE = Path(__file__).resolve().parent / "v3_added_rules.json"
SCHEMA_VERSION = 3
ALLOWED_WORDS_PLACEHOLDER = "ALLOWED_WORDS"
# Exceptions that become v3 detectors of the same name. The 2.x engine resolves
# `quotation` itself (engine.py, `"quotation" in rule.exceptions`); `negated-antecedent`
# and `proper-noun` are 3.x built-ins that the 2.x engine does not run. Every other
# exception is an annotation-only reason.
MECHANICAL_DETECTORS = frozenset({"quotation", "negated-antecedent", "proper-noun"})
LEXICAL_KINDS = frozenset({"tokens", "pattern", "substitution"})
CHECK_KINDS = frozenset({"structure", "vocabulary"})

# The only 2.x rule that carries an ALLOWED_WORDS placeholder; the 2.x loader
# (rules._inject_heading_allow) substitutes it for this rule id alone.
PLACEHOLDER_RULE_ID = "title-case-heading"
# 2.x rules that 3.0 does not ship, as `<category>.<rule>`, from the contract's list.
# The converter and the generators that list 2.x rules skip them.
REMOVED_RULES_FILE = (
    Path(__file__).resolve().parents[2]
    / "docs"
    / "contract"
    / "compat"
    / "removed-rules.toml"
)


def load_removed_rules(path: Path = REMOVED_RULES_FILE) -> frozenset[str]:
    """The removed rule ids in the contract file; a missing file raises."""
    entries = tomllib.loads(path.read_text(encoding="utf-8"))["rules"]
    return frozenset(entry["id"] for entry in entries)


REMOVED_RULES = load_removed_rules()
RULE_OVERRIDES = json.loads(RULE_OVERRIDES_FILE.read_text(encoding="utf-8"))
ADDED_RULES = json.loads(ADDED_RULES_FILE.read_text(encoding="utf-8"))

CATEGORY_ID = re.compile(r"^[a-z][a-z0-9-]*$")

_UNICODE_ESCAPE = re.compile(
    r"(?<!\\)((?:\\\\)*)\\(?:u([0-9a-fA-F]{4})|U([0-9a-fA-F]{8}))"
)
_OPEN_ENDED_REPEAT = re.compile(r"\{(\d+),\}")


class ConversionError(ValueError):
    """A 2.x rule that cannot become a valid v3 rule without a human edit."""


def unicode_escapes(pattern: str) -> list[str]:
    """Return each ``\\uXXXX`` or ``\\UXXXXXXXX`` escape in ``pattern``."""
    return [m.group(0)[len(m.group(1)) :] for m in _UNICODE_ESCAPE.finditer(pattern)]


def _class_end(pattern: str, start: int) -> int:
    """Index just past the character class that opens at ``start``."""
    i = start + 1
    if pattern[i : i + 1] == "^":
        i += 1
    if pattern[i : i + 1] == "]":
        i += 1
    while i < len(pattern):
        if pattern[i] == "\\":
            i += 2
        elif pattern.startswith("[:", i):
            end = pattern.find(":]", i + 2)
            i = len(pattern) if end < 0 else end + 2
        elif pattern[i] == "]":
            return i + 1
        else:
            i += 1
    return len(pattern)


def unbounded_lookbehinds(pattern: str) -> list[str]:
    """Return each lookbehind in ``pattern`` that holds ``+``, ``*`` or ``{n,}``.

    A quantifier inside a character class is a literal and does not count.
    """
    found: list[str] = []
    stack: list[tuple[int, bool]] = []  # (start, is_lookbehind)
    flagged: set[int] = set()
    i = 0
    while i < len(pattern):
        ch = pattern[i]
        if ch == "\\":
            i += 2
        elif ch == "[":
            i = _class_end(pattern, i)
        elif ch == "(":
            stack.append((i, pattern.startswith(("(?<=", "(?<!"), i)))
            i += 1
        elif ch == ")":
            if stack:
                start, lookbehind = stack.pop()
                if lookbehind and start in flagged:
                    found.append(pattern[start : i + 1])
            i += 1
        else:
            m = _OPEN_ENDED_REPEAT.match(pattern, i)
            if ch in "+*" or m:
                flagged.update(start for start, lb in stack if lb)
            i = m.end() if m else i + 1
    return found


def to_pcre2(pattern: str) -> str:
    """Check that a 2.x pattern is already in the PCRE2 subset v3 allows.

    The converter does not rewrite. It raises ConversionError for a ``\\u`` or
    ``\\U`` escape (write the literal character, or ``\\x{...}`` in v3-only
    rules) and for an unbounded lookbehind. The fix is a data edit to the rule.
    """
    if escapes := unicode_escapes(pattern):
        raise ConversionError(
            f"Unicode escape {escapes[0]!r}; write the literal character"
        )
    if bad := unbounded_lookbehinds(pattern):
        raise ConversionError(f"unbounded lookbehind {bad[0]!r}")
    return pattern


def _convert_match(rule: dict) -> dict:
    try:
        return _convert_match_unchecked(rule)
    except ConversionError as exc:
        raise ConversionError(f"{rule['id']}: {exc}") from exc


def _metric_fields(rule: dict[str, object]) -> dict[str, object]:
    """The match fields of a metric rule: the 2.x ones, and the 3.x-only pattern it counts."""
    fields = {"metric": rule["metric"], "threshold": rule["threshold"]}
    if "comparison" in rule:
        fields["comparison"] = rule["comparison"]
    # 3.x only: what `pattern_per_1000_words` counts.
    if "pattern" in rule:
        fields["pattern"] = to_pcre2(str(rule["pattern"]))
    return fields


def _convert_match_unchecked(rule: dict) -> dict:
    kind = rule["kind"]
    match: dict = {"kind": kind}
    if kind == "tokens":
        match["tokens"] = list(rule["tokens"])
    elif kind == "pattern":
        match["pattern"] = to_pcre2(rule["pattern"])
        if (
            rule["id"] == PLACEHOLDER_RULE_ID
            and ALLOWED_WORDS_PLACEHOLDER in rule["pattern"]
        ):
            match["placeholders"] = {ALLOWED_WORDS_PLACEHOLDER: "allowed-words"}
    elif kind == "substitution":
        match["substitutions"] = {
            to_pcre2(k): v for k, v in rule["substitutions"].items()
        }
    elif kind == "metric":
        match.update(_metric_fields(rule))
    elif kind in CHECK_KINDS:
        # 2.x dispatches these by rule id; v3 names the check.
        match["check"] = rule["id"]
    elif kind == "judgement":
        match["question"] = rule["judgement_question"]
    else:  # pragma: no cover - guarded by the 2.x loader
        raise ValueError(f"{rule['id']}: unknown kind {kind!r}")
    if kind in LEXICAL_KINDS:
        for key in ("ignore_case", "match_all_caps"):
            if key in rule:
                match[key] = rule[key]
    match.update(_pos_fields(kind, rule))
    return match


def _pos_fields(kind: str, rule: dict) -> dict:
    """3.x only: the part-of-speech entries of a pattern rule."""
    return {"pos": rule["pos"]} if kind == "pattern" and "pos" in rule else {}


def _convert_exception(name: str) -> dict:
    exception = {"name": name}
    if name in MECHANICAL_DETECTORS:
        exception["detector"] = name
    return exception


# A one-word local id, such as `spelling`, is ordinary prose, so only a hyphenated one counts as
# a name. The 2.x rule files never held the generated spelling rule.
_REMOVED_LOCAL_IDS = frozenset(
    local for key in REMOVED_RULES if "-" in (local := key.split(".", 1)[1])
)
# Sentences that describe a removed rule without naming it; a sentence equal to one is dropped.
# Exact match only, so a custom rule that uses similar words is kept.
REMOVED_RULE_SENTENCES = (
    "The formatting sub-requirements of this rule are separate mechanizable rules below.",
)
# Category descriptions that name what a removed rule checked. The 2.x source is not edited;
# a description equal to the stale text below is replaced at conversion, and any other
# description is kept. Add an entry here when a removed rule leaves a description stale.
# Keyed by category id: (stale source text, replacement).
CATEGORY_DESCRIPTION_OVERRIDES = {
    "ai-tells-content-shape": (
        "Defects in what the prose contains rather than how it is arranged: "
        "fabricated citations, fake specificity, vaporware description, dilution, and rationale nobody asked for.",
        "Defects in what the prose contains rather than how it is arranged: "
        "fabricated citations, fake specificity, vaporware description, dilution, and rationale the reader did not request.",
    ),
    "ste-practices": (
        "Covers rewriting when substitution fails, correct word sense, phrasal verbs, consistency, and the eight general recommendations.",
        "Covers rewriting when substitution fails, correct word sense, phrasal verbs, and the eight general recommendations.",
    ),
    "ste-safety": (
        "Governs how a document marks a risk, orders the command, and explains the consequence.",
        "Governs how a document marks a risk and orders the command.",
    ),
}
# Fix texts that the 3.x messages replace. The 2.x source is not edited; a fix equal to the
# stale text below is replaced at conversion, and any other fix fails the conversion, so an
# entry that drifts from its source is found at once. Keyed by full rule id: (stale, new).
FIX_OVERRIDES = {
    "ai-tells-structure.contrastive-inversion-frames": (
        "Delete the negated half and state what the thing is.",
        "Delete the negated half and state what the thing is. If the negated half is a real limit, state it as a fact in the form that fits: `The parser reads JSON only.`, `YAML input fails with exit 2.` or `Convert YAML files to JSON before you run the parser.`",
    ),
    "ai-tells-structure.contrastive-appositive": (
        "Delete the negated half unless it records a limit the reader needs.",
        "If a reader would assume the negated thing, state the limit in the form that fits it: the scope (`The parser reads JSON only.`), the outcome (`YAML input fails with exit 2.`) or the way around it (`For FTP, use the sync tool.`). Otherwise, delete it.",
    ),
    "ai-tells-structure.negative-guarantee-core": (
        "State what the component does. Where the limit matters, name what enforces it (a hook, test, gate, lock, or permission); otherwise delete the sentence. In agent guidance, write the limit as a directive. Review modal and passive guarantees with prose-discipline.negative-guarantee-remainder.",
        "State what the component does. Where the limit matters and the text names nothing that enforces it, name what does: a hook, a test, a gate, a lock or a permission. Otherwise, delete the sentence. In agent guidance, write the limit as a directive.",
    ),
    "prose-agency.unattributed-recommendation": (
        "Name the recommender, or drop the frame and give the instruction.",
        "Drop the frame and state the step, or name the recommender.",
    ),
    "ste-descriptive.information-not-gradual": (
        "Split the paragraph so each sentence adds one idea in reading order.",
        "Give each new idea its own sentence, in the order the reader needs them.",
    ),
    "ste-descriptive.missing-key-word-structure": (
        "Repeat the key word from the previous sentence rather than substituting a synonym.",
        "Use the same noun for the same thing through the paragraph, and change the word only when the thing changes.",
    ),
    "ste-descriptive.sentence-too-long-descriptive": (
        "Split the sentence at a clause boundary.",
        "Cut the sentence where one clause ends and the next begins. When it carries a series, a list may read better.",
    ),
    "ste-descriptive.paragraph-without-related-information": (
        "Add a topic sentence, or move the unrelated sentence to its own paragraph.",
        "Open the paragraph with a sentence that names its subject, and move a sentence on another subject to its own paragraph.",
    ),
    "ste-descriptive.paragraph-has-multiple-topics": (
        "Split the paragraph at the topic change.",
        "Start a new paragraph where the subject changes. A small second topic may belong under another heading.",
    ),
    "ste-descriptive.paragraph-too-many-sentences": (
        "Split the paragraph into two.",
        "Split the paragraph where one group of facts ends. When the sentences are steps or items, use a list.",
    ),
    "ste-words.word-outside-controlled-vocabulary": (
        "Use the replacement the blocklist names, or rewrite the sentence.",
        "Use the replacement the list names. If it names none, say the plain action or thing.",
    ),
    "ste-words.approved-word-substitution": (
        "Replace the flagged word with the listed replacement.",
        "Replace the word with the listed one. When the swap reads badly, rewrite the sentence around it.",
    ),
    "ste-words.obligation-word-substitution": (
        'Replace with "must" where the requirement is real. Where it is genuinely optional, say so plainly ("optional", "you can") rather than hedging the obligation word. In a document using RFC 2119 keywords, write them in capitals.',
        'Write "must" where the requirement is real, and "optional" or "you can" where it isn\'t. In a document that uses RFC 2119 keywords, write them in capitals.',
    ),
    "ste-words.word-used-in-wrong-part-of-speech": (
        "Rewrite so the word carries its permitted part of speech, or choose a different word.",
        "Rewrite so the word has a part of speech the blocklist allows, such as `test` as a noun where the blocklist refuses it as a verb, or choose another word.",
    ),
    "ste-words.word-used-outside-permitted-sense": (
        "Replace the word with one whose permitted sense matches your intent.",
        "Replace the word with one whose recorded sense is the one you mean.",
    ),
    "ste-words.verb-or-adjective-form-not-permitted": (
        "Use a listed form of the word, or rewrite the sentence.",
        "Replace the refused word form with one the blocklist allows, such as `more useful` for `usefuller`, or rewrite the sentence around another word.",
    ),
    "ste-words.domain-noun-category-membership": (
        "Register the term in a domain-noun category, or replace it with a vocabulary word.",
        "Register the term in a domain-noun category in the project config, or replace it with a vocabulary word.",
    ),
    "ste-words.unapproved-word-not-a-domain-noun": (
        "Register the domain noun, or replace the word.",
        "Replace the word with a vocabulary word, or rewrite the phrase. If it names a component or concept in the project, register it as a domain noun instead.",
    ),
    "ste-words.domain-noun-not-organization-approved": (
        "Replace the term with the glossary term.",
        "Replace the term with the one the glossary defines. If the glossary lacks the thing, add it there first.",
    ),
    "ste-words.domain-noun-too-long-or-unclear": (
        "Shorten the term to three words or fewer, or define it once and use a short form.",
        "Shorten the term to three words or fewer. When the full name must stay, define it once and give a short form.",
    ),
    "ste-words.slang-or-jargon-term": (
        "Replace the slang term with a plain description of the behaviour.",
        "Replace the slang with a plain description of the behaviour.",
    ),
    "ste-words.domain-verb-category-membership": (
        "Rewrite with a vocabulary verb, or register the verb in a domain-verb category.",
        "Rewrite with a vocabulary verb. Register the verb as a domain verb only when no vocabulary verb says the same thing.",
    ),
    "ste-words.verb-used-as-noun": (
        "Replace the verb-as-noun with the noun form, or rewrite with the verb.",
        "Replace the word with its noun form, or rewrite the sentence around the verb.",
    ),
    "ste-safety.risk-level-word-missing-or-wrong": (
        "Add the correct risk marker, or raise the existing marker to match the consequence.",
        "Decide what the worst outcome is. Loss that can't be recovered, or a security exposure, takes WARNING. A recoverable failure takes CAUTION. Add the marker, or change it to match.",
    ),
    "ste-safety.safety-block-does-not-start-with-command": (
        "Move the command or the condition to the first sentence of the block.",
        "Move the instruction or the condition to the first sentence of the block, with the explanation after it.",
    ),
    "ste-nouns.multiword-noun-too-long": (
        "Break the stack with a preposition, or define a short form.",
        "Break the stack with a preposition such as of, for or in, or define a short form once and use it.",
    ),
    "ste-nouns.long-domain-term-without-short-form": (
        "Write the term in full once, then declare a short form or hyphenate the fixed unit.",
        "Write the full term at its first use and name the short form there. Use the short form after that.",
    ),
    "ste-verbs.verb-form-not-listed": (
        "Use a listed form of the verb.",
        "Replace the refused verb form with one the blocklist allows, such as the simple past or present, or rewrite the sentence around another verb.",
    ),
    "ste-verbs.complex-tense": (
        "Rewrite in the simple present, simple past, or simple future tense.",
        "Rewrite the verb in the simple present, past or future tense.",
    ),
    "ste-verbs.past-participle-not-adjectival": (
        "Move the participle before the noun it describes, or rewrite in the active voice.",
        "Move the participle before the noun it describes, or rewrite the clause in the active voice with the actor as subject.",
    ),
    "ste-verbs.auxiliary-stacking": (
        "Rewrite as an imperative, or name the actor and use the active voice.",
        "Rewrite as a command, or name the actor and use the active voice.",
    ),
    "ste-verbs.gerund-outside-noun-use": (
        "Rewrite the clause with a finite verb, or split it into a separate sentence.",
        "Rewrite the clause with a finite verb. When it hides a second step, give that step its own sentence.",
    ),
    "ste-verbs.passive-voice": (
        "Name the actor as the subject, or rewrite as an imperative.",
        "Make the actor the subject, or write a command when the reader is the actor.",
    ),
    "ste-punctuation.semicolon-used": (
        "Replace the semicolon with a period and capitalize the next word.",
        "Pick the form that shows how the clauses relate: a full stop, a conjunction that names the relation, or a list when the clauses are parallel items. Write it the way that fits. Don't copy one shape.",
    ),
    "ste-punctuation.hyphen-missing-in-compound-modifier": (
        "Join the two modifier words with a hyphen.",
        'Join the two words with a hyphen when they come before the noun. After the noun, leave the hyphen out ("the traffic is read only").',
    ),
    "ste-punctuation.hyphen-group-too-long": (
        "Break the group with a preposition, or register it as a domain term.",
        "Break the group with a preposition so the head noun stands alone, or register it as a domain term when it's a fixed name.",
    ),
    "ste-punctuation.parentheses-misuse": (
        "Promote the parenthetical to its own sentence, or delete it.",
        "If the content matters, move it out of the brackets into its own sentence or a clause of the main one. If it doesn't, delete it.",
    ),
    "ste-punctuation.colon-terminates-sentence-for-count": (
        "Shorten the lead-in, or move detail into the list items.",
        "Cut the lead-in to what the reader needs to read the list. Detail that belongs to one item moves into that item.",
    ),
    "ste-sentences.omitted-subject": (
        "Restore the omitted subject.",
        "Put the subject back into the opening clause.",
    ),
    "ste-sentences.sentence-not-short-or-clear": (
        "Split the sentence into one instruction or topic per sentence.",
        "Give each related instruction its own sentence, and use a numbered list when the instructions are a sequence. Move an unrelated topic to the section where it belongs. Write it the way that fits. Don't copy one shape.",
    ),
    "ste-sentences.complex-text-not-in-vertical-list": (
        "Convert the coordinated series into a vertical list.",
        "Move the items into a vertical list under a short lead-in. When the items have attributes, a table may fit better.",
    ),
    "ste-sentences.missing-connector-between-related-sentences": (
        "Add a connecting word or phrase that names the relation.",
        "Add the word or phrase that names the relation, such as because, then, so or but.",
    ),
    "ste-sentences.missing-article-or-determiner": (
        'Add "the", "a", "an", "this", or "these" before the noun.',
        "Add the article or demonstrative that says which one you mean.",
    ),
    "ste-practices.word-swap-insufficient": (
        "Restructure the sentence around a permitted verb, rather than swapping one word.",
        "Rebuild the sentence around a listed verb, with the actor as subject.",
    ),
    "ste-practices.word-sense-incorrect": (
        "Replace the word with one whose recorded sense matches your intent.",
        "Replace the word with one whose recorded sense is the one you mean.",
    ),
    "ste-practices.ambiguous-preposition-with": (
        'Rewrite so the sense of "with" is explicit, or state the condition first.',
        'Make the sense explicit: state a condition first, name the tool with "use", or say what includes what.',
    ),
    "ste-practices.unclear-demonstrative-this": (
        "Replace the demonstrative with the noun phrase it refers to.",
        "Replace the demonstrative with the noun phrase it refers to, or add the noun after it.",
    ),
    "ste-practices.latin-abbreviation": (
        "Replace the abbreviation with the English words, or delete the trailing list.",
        'Replace the abbreviation with English words. A trailing "etc." means the rest of the list doesn\'t matter, so delete it or finish the list.',
    ),
    "ste-practices.gendered-or-exclusionary-language": (
        "Replace the term with the inclusive alternative, unless it is an identifier.",
        "Replace the term with the inclusive one. An identifier, such as a branch name or an API field, stays as written.",
    ),
    "ste-practices.possessive-form-unclear": (
        'Rewrite with "of the", or split the sentence.',
        'Rewrite with "of the" or "for each", or split the sentence so each possessive stands alone.',
    ),
    "ste-procedural.sentence-too-long-procedural": (
        "Split the instruction into separate numbered steps.",
        "Split the instruction where one action ends. Each action can be its own numbered step, or a short sentence inside one step.",
    ),
    "ste-procedural.multiple-instructions-per-sentence": (
        "Split the step so each sentence gives one instruction.",
        "Give each instruction its own sentence or step.",
    ),
    "ste-procedural.note-gives-instruction": (
        "Move the instruction into a numbered step and leave only information in the note.",
        "Move the instruction into a step, and leave only information in the note.",
    ),
    "ai-tells-figurative.figurative-sits": (
        "Replace with the literal relation, or delete the sentence if it carries no fact.",
        "Write the literal relation: where the thing is, who owns it, or what state it's in. If the sentence holds no fact, delete it.",
    ),
    "ai-tells-figurative.figurative-runs": (
        "State what happens, or which assumption the code actually makes.",
        "State what happens, or which assumption the code makes.",
    ),
    "ai-tells-figurative.figurative-falls": (
        "Give the number it misses by, or name the set and the owner.",
        "Give the number it misses by, or name the set and its owner.",
    ),
    "ai-tells-figurative.figurative-draws": (
        "Cite the source, or state the two things and how they differ.",
        "Cite the source, or state both things and how they differ.",
    ),
    "ai-tells-figurative.figurative-casts": (
        "Name the observation, then the doubt it creates.",
        "Name the observation and the claim it puts in doubt.",
    ),
    "ai-tells-figurative.figurative-strikes": (
        "Name the effect, or the two things traded off and which one this takes.",
        "Name the effect, or what is traded and which side this takes.",
    ),
    "ai-tells-figurative.figurative-rides": (
        "State the dependency as a condition: X works only when Y holds.",
        "State the dependency as a condition: what must hold for the thing to work.",
    ),
    "ai-tells-figurative.figurative-loud": (
        "Say which channel it writes to and at what level.",
        "Say which channel it writes to, at what level, and with what exit code.",
    ),
    "ai-tells-figurative.resonate-overuse": (
        "State who agreed with what, or delete the sentence.",
        "State who agreed with what and how you know, or delete the sentence.",
    ),
    "ai-tells-figurative.colloquial-assessment": (
        "Name the criterion, then say which option meets it.",
        "Name the criterion, then say which option meets it and by how much.",
    ),
    "prose-inflation.slop-lexicon": (
        "Delete the adjective, or replace it with the number, benchmark, or feature list that backs it.",
        "Delete the word, or replace it with the number, benchmark or feature list that backs it.",
    ),
    "prose-inflation.business-jargon": (
        'Use the plain verb -- "double down" is "commit", "circle back" is "return to".',
        'Use the plain verb: "double down" is "commit", and "circle back" is "return to".',
    ),
    "prose-inflation.additive-hedge": (
        "Keep the half that carries the claim; delete the negation.",
        "Keep the half that carries the claim and state it directly. If both halves matter, state both as plain facts.",
    ),
    "prose-inflation.hedge-stack": (
        "Keep one hedge or none; commit to the claim or cut it.",
        "Keep one hedge or none. Commit to the claim and show the evidence, or cut it.",
    ),
    "prose-inflation.uncomparables": (
        "Delete the intensifier; the adjective already means the maximum.",
        "Delete the intensifier. The adjective already means the maximum.",
    ),
    "prose-inflation.vague-quantifier": (
        "Supply the count, or name the cases.",
        "Give the count, or name the cases. Where the count is unknown, say so.",
    ),
    "prose-inflation.document-preamble": (
        "Delete the sentence; the document starts on its first fact.",
        "Delete the sentence. The document starts on its first fact.",
    ),
    "prose-inflation.apologizing": (
        "Answer the question, or delete the passage that raises it.",
        "Answer the question, say where the answer lives, or delete the passage that raises it.",
    ),
    "prose-promotion.strategy-buzzwords": (
        "Name the loop or the barrier, and what makes it hold.",
        "Name the loop or the barrier and what makes it hold.",
    ),
    "prose-promotion.promotional-verbs": (
        'Use the plain verb: "showcase" is "show", "harness" is "use", "embark on" is "start", "foster" is "encourage" or "cause".',
        'Use the plain verb: "showcase" is "show", "embark on" is "start", "foster" is "encourage" or "cause", and "spearhead" is "lead".',
    ),
    "ai-tells-structure.contrastive-inversion-remainder": (
        None,
        "Decide whether a reader would assume the alternative. If so, state the limit in the form that fits it: the scope (`The parser reads JSON only.`), the outcome (`YAML input fails with exit 2.`), the way around it (`For FTP, use the sync tool.`) or the reason (`Use SHA-256, because MD5 is broken for signatures.`). If not, delete it and state what the thing is or does.",
    ),
    "ai-tells-structure.definitional-negation-pair": (
        "Keep the sentence that says what the thing is; delete the one that says what it is not, unless the negated half states an independent fact a reader would otherwise assume.",
        "Keep the sentence that says what the thing is. Delete the one that says what it isn't, unless it states a limit a reader would otherwise miss. State that limit as a fact in the form that fits it, such as `Cached entries can be up to 5 minutes old.` or `The client supports HTTP. For FTP, use the sync tool.`",
    ),
    "ai-tells-structure.staccato-negative-parallel-frames": (
        "Write one declarative sentence naming what the thing is.",
        "Write the fact the fragments point at as one complete sentence.",
    ),
    "ai-tells-structure.staccato-negative-parallel-remainder": (
        "Rejoin the fragments into one or two sentences.",
        "Rejoin the fragments, and replace each adjective with the fact that supports it. Drop any fragment with no fact behind it.",
    ),
    "ai-tells-structure.tricolon-abuse-core": (
        "Keep the one or two items that carry load and break the symmetry.",
        "Keep the claim that carries the load, and give its evidence. Two items or four are as fine as one, if each has substance. Write it the way that fits. Don't copy one shape.",
    ),
    "ai-tells-structure.tricolon-abuse-remainder": (
        "Merge into prose, or keep only the items with distinct substance.",
        "Keep only the items that say something different. If one or two remain, prose may serve better than a list.",
    ),
    "ai-tells-structure.false-suspense-frames": (
        "Delete the phrase and state the point.",
        "Delete the phrase and open on the point.",
    ),
    "ai-tells-structure.fragment-question-pivot": (
        "Write one declarative sentence.",
        "Write the result as a statement. A question a reader would really ask, in an FAQ, stays.",
    ),
    "ai-tells-structure.rhetorical-question-transition": (
        "Delete the question and state the answer.",
        "Delete the question and state the answer. A heading that is a real reader question can stay in an FAQ.",
    ),
    "ai-tells-structure.meta-narration-frames": (
        "Delete the sentence; the table of contents carries navigation.",
        "Delete the sentence. The table of contents carries navigation.",
    ),
    "ai-tells-structure.meta-narration-remainder": (
        "Delete the navigation sentence; retain the fact, constraint, or purpose it was masking.",
        "Delete the navigation sentence. Retain the fact, constraint, or purpose it was masking.",
    ),
    "ai-tells-structure.summary-closer-frames": (
        "Delete the closer; the last fact ends the section.",
        "Delete the closer. The last fact ends the section.",
    ),
    "ai-tells-structure.summary-closer-remainder": (
        "Delete the section.",
        "Delete the section. If it holds one new fact, move that fact up to where it belongs.",
    ),
    "ai-tells-structure.listicle-in-a-trench-coat": (
        "Convert to a list, or rewrite as prose where each paragraph follows from the last.",
        "If the items are parallel, use a list. If they depend on each other, write prose that says how each follows from the last.",
    ),
    "ai-tells-structure.anaphora-abuse": (
        "Write the subject-verb once and list the objects.",
        "Write the shared subject and verb once, and list what differs. A list helps when the items are long.",
    ),
    "ai-tells-structure.analogy-stack-authority": (
        "Keep the one comparison that shares a mechanism with the subject, or cut all of them.",
        "Keep the one comparison that shares a mechanism with the subject, or cut them all and state the mechanism.",
    ),
    "ai-tells-structure.cataphoric-lead-in-remainder": (
        "Delete the forecast unless the reader must budget effort before reading.",
        "Delete the forecast. Keep it only when the reader must know the size before starting, as in a long procedure.",
    ),
    "ai-tells-structure.hollow-acknowledgment": (
        "State the action, or delete the paragraph.",
        "State the action or the behaviour that handles the problem, or delete the paragraph.",
    ),
    "ai-tells-structure.absolute-assertion-core": (
        None,
        "Narrow the claim to the cases the evidence covers, and name them.",
    ),
    "ai-tells-structure.absolute-assertion-remainder": (
        "Narrow the claim to the scope the evidence supports.",
        "Narrow the claim to the scope the evidence supports. A real invariant, a requirement, or a claim about a named finite set stays.",
    ),
    "ai-tells-structure.negative-inventory-core": (
        "State the actionable behavior, enforced constraint, or reproducible result; delete the inventory otherwise.",
        "State the behaviour, the enforced constraint or the reproducible result. Where the gap matters, say what the reader does about it. Delete the rest.",
    ),
    "ai-tells-structure.negative-inventory-remainder": (
        "Keep the actionable boundary or result and delete inventory narration.",
        "Keep the boundary or the result that changes what the reader does, and delete the narration around it.",
    ),
    "ai-tells-structure.think-of-it-as-remainder": (
        "State the mechanism; keep the analogy only if it shortens the explanation.",
        "State the mechanism. Keep an analogy only if it makes the explanation shorter.",
    ),
    "ai-tells-structure.false-range": (
        "List the items, or name the dimension that actually varies.",
        "List the items, or name the dimension that varies and give its ends.",
    ),
    "ai-tells-structure.vague-attribution-core": (
        "Name the source with a citation, or state the claim in your own voice.",
        "Cite the source, or state the claim in your own voice with its evidence.",
    ),
    "ai-tells-structure.vague-attribution-remainder": (
        "Add the citation, or restate the claim as your own.",
        "Add a citation the reader can follow, or restate the claim as your own.",
    ),
    "ai-tells-structure.audience-straddle-core": (
        "Pick the audience the document has and write for it.",
        "Name the audience the page serves and write for it. Say what the reader must know before starting.",
    ),
    "ai-tells-structure.audience-straddle-remainder": (
        "Pick the audience for the task and cut material that cannot help complete it.",
        "Pick the audience for the task. Cut material that can't help it, or link to a page for the other audience.",
    ),
    "orwell.not-un": (
        "State the positive.",
        "State the positive adjective. If the double negative hides a weaker claim, say the weaker claim plainly.",
    ),
    "orwell.compound-preposition": (
        "Substitute the single word.",
        "Use the single word where it keeps the meaning. Rewrite the sentence for `used in order to`, `prior to and including` and `with regard to`.",
    ),
    "ai-tells-agentic.formulaic-universal-heading": (
        "Name the section with a noun phrase, or scope the claim and state it as a sentence.",
        "Name the section with a noun phrase for its topic, or scope the claim and state it as a sentence.",
    ),
    "prose-format.no-unicode-dash": (
        'Replace with `--`, a comma, a colon, or two sentences. For a range, write "to".',
        "Pick the punctuation the sentence needs: `--` in this house style, a comma, a colon, a full stop, or `to` for a range.",
    ),
    "prose-format.emoji-heading": (
        "Delete the emoji; the heading text carries the meaning.",
        "Delete the emoji. The heading text carries the meaning.",
    ),
    "prose-format.prose-block": (
        "Split the paragraph, or turn the enumeration into a list or a table.",
        "Pull the series out into a list or a table. If the paragraph holds one argument, split it where the argument turns.",
    ),
    "prose-inclusive.exclusive": (
        "Use the settled replacement.",
        "Use the settled replacement. An identifier such as a branch name or an API field stays as written.",
    ),
    "prose-agency.false-agency": (
        'Name the human, or use "you" and put the reader in the seat.',
        "Name the person or team who acted, or address the reader as `you` when the reader acts.",
    ),
    "prose-agency.anthropomorphism": (
        "Replace the cognition verb with the mechanism -- matches, requires, selects, branches.",
        "Replace the cognition verb with the mechanism: matches, requires, selects, branches.",
    ),
    "prose-agency.narrator-distance": (
        "Name the actor, or address the reader directly with a concrete action.",
        "Name the actor, or address the reader directly with the concrete action or condition.",
    ),
    "ai-tells-content-shape.fabricated-citations-core": (
        "Strip the tracking parameters from the URL.",
        "Open the reference and confirm it supports the claim, then strip the tracking parameters from the URL.",
    ),
    "ai-tells-content-shape.fabricated-citations-remainder": (
        "Fetch each reference, or delete the claim that rests on it.",
        "Fetch each reference and confirm it says what the sentence claims. Delete the claim if the source cannot be found.",
    ),
    "ai-tells-content-shape.fake-specificity": (
        "Give the count, or delete the quantifier.",
        "Give the count, list the items, or delete the quantifier.",
    ),
    "ai-tells-content-shape.vaporware-description": (
        "For current artifacts, delete an unsupported claim or keep only the documented opt-in behavior. For change, history, decisions, plans, and specifications, label the status and date or target explicitly instead of disguising it as current behavior.",
        "For a current artifact, delete the unsupported claim and keep the documented behavior. For a change note, plan or spec, label the status and the date or target.",
    ),
    "ai-tells-content-shape.adjective-per-noun-spray": (
        "Keep adjectives that change what the reader does; cut decoration.",
        "Keep adjectives that change what the reader does. Cut decoration.",
    ),
    "ai-tells-content-shape.one-point-dilution": (
        "Delete each restatement after the first unless it carries a distinct required fact or purpose.",
        "Keep the clearest statement and delete each restatement after it, unless one carries a distinct required fact.",
    ),
    "ai-tells-content-shape.padded-symmetry": (
        "Delete the padding and let the section be short.",
        "Delete the padding. A section of one or two sentences is fine.",
    ),
    "ai-tells-content-shape.superficial-ing-analysis": (
        "State the claim as its own sentence, or delete the clause.",
        "If the clause hides a fact, state the fact. If it does not, delete the clause.",
    ),
    "ai-tells-content-shape.durable-vocabulary-habits": (
        "Replace with the concrete verb or noun.",
        "Replace it with the concrete verb or noun.",
    ),
    "ai-tells-content-shape.textbook-connector-runs": (
        "Delete the connectors; if the relation is real, rewrite so the sentences carry it.",
        "Delete the connectors. If a real relation exists, name it with because, so, then or but.",
    ),
    "ai-tells-content-shape.over-writing-remainder": (
        "Cut to the behavior; move decision history to an ADR, spec, commit, or change record.",
        "Cut the passage to the behavior. Move decision history to a decision record, spec, commit or change note.",
    ),
    "ai-tells-content-shape.unasked-for-rationale": (
        "Delete the rationale and keep the behavior, or move the reason to the appropriate decision or change record.",
        "Delete the rationale and keep the behavior, or move the reason to the decision or change record.",
    ),
    "ai-tells-formatting.em-dash-density": (
        "Convert each dash that is not marking a real aside into a comma, a colon, or two sentences. Every em or en dash is also flagged by `prose-format.no-unicode-dash`, on by default.",
        "Keep a dash only where it marks a real aside. Give each other dash the punctuation it needs: a comma, a colon, parentheses or a full stop.",
    ),
    "ai-tells-formatting.inline-header-list": (
        "Rewrite as prose, or as a table when there are real columns.",
        "Rewrite as prose when the bullets are sentences. Use a table when the items share real columns, and a numbered list for steps.",
    ),
    "ai-tells-formatting.heading-hierarchy": (
        "Use the next level down, and delete any horizontal rule immediately before a heading.",
        "Use the next level down.",
    ),
    "ai-tells-formatting.italicised-copula": (
        "Delete the emphasis; rewrite so word order carries the contrast if it is real.",
        "Delete the emphasis. If the contrast is real, state it in words.",
    ),
    "ai-tells-formatting.emoji-list-markers": (
        "Delete the emoji; use a plain list marker.",
        "Delete the emoji and use a plain list marker.",
    ),
    "prose-craft.ambiguity": (
        'State the reading you meant -- "a and b", "a or b", or "a, b, or both".',
        'State the reading you meant: "a and b", "a or b", or "a, b, or both".',
    ),
    "prose-craft.articles": (
        "Use the article the initialism's spoken form takes.",
        "Use the article that the initialism's spoken form takes.",
    ),
    "prose-craft.command-prompt": (
        "Show the command alone; name the shell in the fence's language tag if it matters.",
        "Show the command alone. Name the shell in the fence's language tag if it matters.",
    ),
    "prose-craft.dead-opener": (
        "Move the real subject into the subject slot.",
        "Move the real subject into the subject slot and delete the opener.",
    ),
    "prose-craft.directional-ref": (
        "Name or link the target section, table, or element.",
        "Name or link the target section, table or element. A sentence in a table cell that says `above` or `below` stays silent unless the same sentence names a side, such as `on the right`, so in a cell name the target when it is not the text right before or after the table.",
    ),
    "prose-craft.first-person-plural": (
        "Put the artifact in the subject slot.",
        "Put the artifact in the subject slot. In a commit, a decision record or CONTRIBUTING, `we` is correct voice.",
    ),
    "prose-craft.future-tense": (
        "Put the verb in the present tense.",
        "Put the verb in the present tense. If the behavior does not exist yet, move it to the roadmap with its target.",
    ),
    "prose-craft.gerund-heading": (
        "Rewrite the heading in the imperative.",
        "Rewrite the heading in the imperative. A topic heading stays, such as `Logging` or `Testing the Rust workspace`.",
    ),
    "prose-craft.latinisms": (
        "Write the English phrase.",
        "Write the English phrase. For `etc.`, finish the list or delete the tail.",
    ),
    "prose-craft.negative-requirement": (
        "Invert the sentence to state the requirement.",
        "Invert the sentence to state the requirement. A spec may state a constraint negatively on purpose.",
    ),
    "prose-craft.ordinals": (
        'Use "first", or drop the ordinal and let the list marker carry it.',
        "Use `first`, or drop the ordinal and let a numbered list carry the order.",
    ),
    "prose-craft.sentence-length": (
        "Split the sentence, or turn the enumeration into a list.",
        "Find what makes the sentence long. A series becomes a list, a second idea gets its own sentence, and a parenthetical aside may go.",
    ),
    "prose-craft.spacing": (
        "Use exactly one space.",
        "Use exactly one space after the period.",
    ),
    "prose-craft.versions": (
        'Use "and later" or "and earlier".',
        "Use `and later` or `and earlier`.",
    ),
    "prose-craft.wordiness": (
        "Substitute the short word.",
        "Use the short word.",
    ),
    "prose-scope.code-change-prose-scope": (
        "Revert unrelated prose changes; retain directly related stale-comment corrections and explicitly requested prose edits.",
        "Revert unrelated prose changes. Keep corrections of stale comments about the changed behavior, and prose edits the user asked for.",
    ),
    "prose-scope.rejected-alternative": (
        "Cut to the behaviour; move the decision to an ADR, a spec, or the commit that made it.",
        "Cut to the behavior. Move the decision to a decision record, a spec, or the commit that made it.",
    ),
    "prose-scope.unrequested-reassurance": (
        "Keep the positive statement alone, or delete the sentence -- a step that needs no setup has no setup step.",
        "Keep the positive statement alone, or delete the sentence. If the reader has nothing to configure, leave configuration out of the page.",
    ),
    "prose-scope.epigram": (
        "Delete it; the paragraph or table above already carried the content.",
        "Delete it. The paragraph or table above already carried the content.",
    ),
    "ai-tells-register.hedged-symmetry": (
        "Delete the invented counter-claim and state the position the evidence supports.",
        "Delete the invented counter-claim and state the position the evidence supports. A real trade-off with a named cost stays.",
    ),
    "ai-tells-register.figurative-verb-verdict-core": (
        "State the judgement as a claim, with the observation that supports it.",
        "State the judgment as a claim, with the observation that supports it.",
    ),
    "ai-tells-register.figurative-verb-verdict-remainder": (
        "Replace the metaphor with the observation and the judgement it supports.",
        "Replace the metaphor with the observation and the judgment it supports.",
    ),
    "ai-tells-register.false-agency-remainder": (
        'Name the human. Where no specific person fits, use "you" and put the reader in the seat.',
        "Name the human. Where no specific person fits, use `you` and put the reader in the seat. A component that acts, such as a parser, stays.",
    ),
    "ai-tells-register.disclaimed-claim-core": (
        'Name the check and its result, such as "This branch does not test X", or delete the sentence.',
        "Name the check and its result, such as `This branch does not test X`, or delete the sentence.",
    ),
    "ai-tells-register.disclaimed-claim-remainder": (
        'Name the check and its result, such as "This branch does not test X", or delete the sentence.',
        "Name the check and its result, such as `This branch does not test X`, or delete the sentence. A component contract stays.",
    ),
    "prose-discipline.phrasal-verb": (
        "Replace with the plain verb the list names.",
        "Replace it with the plain verb the list names. Names of real operations such as `set up` and `log in` stay.",
    ),
    "prose-discipline.hedged-hedge": (
        "Delete the hedging verbs and the quantifier, then name what actually changes.",
        "Delete the hedging verbs and the quantifier, then name what changes.",
    ),
    "prose-discipline.bare-quantifier-with-figure-available": (
        "Replace the quantifier with the figure. Where the set is genuinely unmeasured, say so and name why.",
        "Replace the quantifier with the figure or the list. Where the set is unmeasured, say so and why.",
    ),
    "prose-discipline.no-longer-change-remainder": (
        "State the current behaviour; move the delta to a changelog or release note.",
        "State the current behavior. Move the delta to a changelog or release note. Runtime state such as `the run is no longer live` stays.",
    ),
    "docs-discipline.status-language": (
        "Delete the passage, or state the behaviour the code has now.",
        "Delete the passage, or state the behavior the code has now. A plan belongs in a roadmap or a change note with its target.",
    ),
    "docs-discipline.history-narration": (
        "Delete the delta; a changelog or release note carries it.",
        "Delete the delta. A changelog or release note carries it.",
    ),
    "docs-discipline.no-longer-change": (
        "State the current behaviour; a changelog or release note carries the delta.",
        "State the current behavior. A changelog or release note carries the delta.",
    ),
    "docs-discipline.internal-refs": (
        "State the behaviour; drop the pointer to internal process.",
        "State the behavior and drop the pointer to internal process.",
    ),
    "docs-discipline.history-internal-reference": (
        "State the behaviour. Move the commit, PR or ticket pointer to the change note or the tracker.",
        "State the behavior. Move the commit, PR or ticket pointer to the change note or the tracker.",
    ),
    "prose-craft.unclear-antecedent": (
        "Add the noun after the demonstrative.",
        "When the sentences before leave more than one thing that the demonstrative can point at, add the noun after it.",
    ),
    "ste-procedural.instruction-not-imperative": (
        "Rewrite the step as a direct command to the reader.",
        "If the sentence tells the reader to act, rewrite it as a direct command, such as `Stop the pump at 90 degrees.` Keep a sentence that states a requirement on a system, or describes it, as it is.",
    ),
}
# Citation notes that name a retired file or a stale fact. The 2.x source is not edited;
# a note equal to the stale text below is replaced at conversion, and any other note
# fails the conversion, so an entry that drifts from its source is found at once.
# Keyed by full rule id (category.rule): (stale source text, replacement).
CITATION_NOTE_OVERRIDES = {
    "ai-residue.chat-leakage": (
        "E5 in the retired slop-lint.py. Enforced at every tier because the match is never a register question. No published Vale style covers it: checked tbhb/vale-ai-tells v1.25.0, where SycophancyMarkers is praise only and SelfReference is cross-references only. The .vale.ini keeps it at error for source files too. Go->Python regex conversion: the Vale source wrote the CJK bracket citation range as `\\x{3010}`, `\\x{2020}`, `\\x{3011}`; rewritten as `【`, `†`, `】` for the Python `regex` module.",
        "E5 in the retired slop-lint.py. Enforced at every tier because the match is never a register question. No published Vale style covers it: checked tbhb/vale-ai-tells v1.25.0, where SycophancyMarkers is praise only and SelfReference is cross-references only. The retired 2.x .vale.ini keeps it at error for source files too. Go->Python regex conversion: the Vale source wrote the CJK bracket citation range as `\\x{3010}`, `\\x{2020}`, `\\x{3011}`; rewritten as `【`, `†`, `】` for the Python `regex` module.",
    ),
    "ai-tells-formatting.inline-header-list": (
        'This is the mechanizable SHAPE half of two catalog entries: formatting.md\'s "Inline-header list" and structure.md\'s "Bold-lead-in bullet symmetry". The content half -- whether the bullets carry distinct substance -- is ai-tells-structure.tricolon-abuse-remainder, and the document-level framing judgement is ai-tells-register.over-formatting-reflex. Threshold 4 is INFERRED from the structure catalog\'s "x 6" illustration; calibrate.',
        'This is the mechanizable SHAPE half of two catalog entries: the retired formatting.md\'s "Inline-header list" and the retired structure.md\'s "Bold-lead-in bullet symmetry". The content half -- whether the bullets carry distinct substance -- is ai-tells-structure.tricolon-abuse-remainder, and the document-level framing judgement is ai-tells-register.over-formatting-reflex. Threshold 4 is INFERRED from the structure catalog\'s "x 6" illustration; calibrate.',
    ),
    "ai-tells-register.sycophantic-meta-residue": (
        "Enforced at every tier for the same reason ai-residue.chat-leakage is: it is session residue, never a register choice. Fully mechanizable as a token list, so no judgement partner; the catalog's own fix names the audit step, which is carried in `fix`. Overlaps upstream ai-tells.SycophancyMarkers, ai-tells.AffirmativeFormulas (kept at error even for source comments in .vale.ini), and ai-tells.ClosingPleasantries.",
        "Enforced at every tier for the same reason ai-residue.chat-leakage is: it is session residue, never a register choice. Fully mechanizable as a token list, so no judgement partner; the catalog's own fix names the audit step, which is carried in `fix`. Overlaps upstream ai-tells.SycophancyMarkers, ai-tells.AffirmativeFormulas (kept at error even for source comments in the retired 2.x .vale.ini), and ai-tells.ClosingPleasantries.",
    ),
    "ai-tells-register.urgency-inflation-core": (
        "Mechanizable core, enforced at every tier: .vale.ini already keeps upstream ai-tells.UrgencyInflation at error even for source comments, so this port inherits that disposition. Stakes asserted to substitute for consequence. Judgement remainder in ai-tells-register.urgency-inflation-remainder.",
        "Mechanizable core, enforced at every tier: the retired 2.x .vale.ini already keeps upstream ai-tells.UrgencyInflation at error even for source comments, so this port inherits that disposition. Stakes asserted to substitute for consequence. Judgement remainder in ai-tells-register.urgency-inflation-remainder.",
    ),
    "ai-tells-structure.staccato-negative-parallel-frames": (
        "Mechanizable core. Upstream ai-tells.ParallelStaccato covers this and is DEMOTED to warning in .vale.ini because its own rule comments concede the pattern is over-broad; this port inherits that level. Judgement remainder in ai-tells-structure.staccato-negative-parallel-remainder.",
        "Mechanizable core. Upstream ai-tells.ParallelStaccato covers this and is DEMOTED to warning in the retired 2.x .vale.ini because its own rule comments concede the pattern is over-broad; this port inherits that level. Judgement remainder in ai-tells-structure.staccato-negative-parallel-remainder.",
    ),
    "ai-tells-structure.staccato-negative-parallel-remainder": (
        'Judgement remainder of ai-tells-structure.staccato-negative-parallel-frames. Also covers register.md\'s "Punchy-fragment cadence" bullet at the paragraph level.',
        'Judgement remainder of ai-tells-structure.staccato-negative-parallel-frames. Also covers the retired register.md\'s "Punchy-fragment cadence" bullet at the paragraph level.',
    ),
    "ai-tells-structure.vague-attribution-core": (
        "Mechanizable core, enforced at every tier: an unsourced appeal to authority is a factual defect in any register, and .vale.ini already keeps upstream ai-tells.VagueAttributions at error even for source comments. Judgement remainder in ai-tells-structure.vague-attribution-remainder. This is the one structure rule the source config already trusted enough to gate code comments on.",
        "Mechanizable core, enforced at every tier: an unsourced appeal to authority is a factual defect in any register, and the retired 2.x .vale.ini already keeps upstream ai-tells.VagueAttributions at error even for source comments. Judgement remainder in ai-tells-structure.vague-attribution-remainder. This is the one structure rule the source config already trusted enough to gate code comments on.",
    ),
    "docs-discipline.status-language": (
        "E1 in the retired slop-lint.py. The negative lookahead on `currently` exempts runtime-state description (currently running/active/...), which is legitimate present tense, not doc status. Relaxed is advisory rather than excluded because a false status claim is a factual defect, not a register preference. .vale.ini turns it off for the package's own normative source files, which quote the ban list they enforce. Go->Python: the lookahead `(?!...)` is RE2-safe and ports unchanged. `Draft` excludes a following lowercase `a`, `an`, `the`, or `your`, so the imperative verb in `draft a comment` is not status language. The exclusion is case-sensitive, so a `Draft` label that ends a line before a new sentence still matches. Noun uses such as `a draft`, `in draft`, and `a draft that ...` match.",
        "E1 in the retired slop-lint.py. The negative lookahead on `currently` exempts runtime-state description (currently running/active/...), which is legitimate present tense, not doc status. Relaxed is advisory rather than excluded because a false status claim is a factual defect, not a register preference. The retired 2.x .vale.ini turns it off for the package's own normative source files, which quote the ban list they enforce. Go->Python: the lookahead `(?!...)` is RE2-safe and ports unchanged. `Draft` excludes a following lowercase `a`, `an`, `the`, or `your`, so the imperative verb in `draft a comment` is not status language. The exclusion is case-sensitive, so a `Draft` label that ends a line before a new sentence still matches. Noun uses such as `a draft`, `in draft`, and `a draft that ...` match.",
    ),
    "docs-discipline.internal-refs": (
        "E3 in the retired slop-lint.py, and a CONSUMER-genre rule only, so excluded at relaxed. Scope is deliberately prose and not raw: the original scanned whole lines so a spec path inside a link target was caught, but measured on the source corpus that cost 5 false positives per README (`--no-constitution` in a command example, `.specify/` in a code span) against one real prose hit. Link targets are validated by lychee in CI. .vale.ini disables it for specs/, .specify/, ADR paths, CONTRIBUTING, constitution, and the two package READMEs that document the rule itself.",
        "E3 in the retired slop-lint.py, and a CONSUMER-genre rule only, so excluded at relaxed. Scope is deliberately prose and not raw: the original scanned whole lines so a spec path inside a link target was caught, but measured on the source corpus that cost 5 false positives per README (`--no-constitution` in a command example, `.specify/` in a code span) against one real prose hit. Link targets are validated by lychee in CI. The retired 2.x .vale.ini disables it for specs/, .specify/, ADR paths, CONTRIBUTING, constitution, and the two package READMEs that document the rule itself.",
    ),
    "docs-discipline.history-internal-reference": (
        'Commit SHAs, PR and issue numbers, ticket ids and "we refactored" narrate how the code got here, which a reader of the released artifact cannot act on. Change communications exist to carry these references, so the rule is off there. The built-in genre definitions (crates/slopvac-context/src/builtin/genres.yaml) turn it off in change-comms, make it a suggestion in internal docs and keep it a warning in consumer and reference docs. The Python reference expresses only the profile tiers. The ticket-id alternative needs a prefix of three or more characters, so a document\'s own short ids such as the threat ids TM-12 do not match. It skips common standard prefixes (UTF, SHA, ISO, RFC, CVE and similar) and inline code, which the engine masks before matching.',
        'Commit SHAs, PR and issue numbers, ticket ids and "we refactored" narrate how the code got here, which a reader of the released artifact cannot act on. Change communications exist to carry these references, so the rule is off there. The built-in genre definitions (the per-genre files under crates/slopvac-context/src/builtin/genres/) turn it off in change-comms, make it a suggestion in internal docs and keep it a warning in consumer and reference docs. The Python reference expresses only the profile tiers. The ticket-id alternative needs a prefix of three or more characters, so a document\'s own short ids such as the threat ids TM-12 do not match. It skips common standard prefixes (UTF, SHA, ISO, RFC, CVE and similar) and inline code, which the engine masks before matching. A lowercase tracker id needs a dotted child and a hash segment of three to eight characters that holds a letter and a digit (slopvac-8l4.13.153), so a package version such as lxml-4.4.1 or node-v20.1 stays silent. After a tracker noun (bead, issue, ticket, task, epic, bug) any dotted id matches (issue abc-12.3). An architecture tag such as linux-x86.64 is not a tracker id. landed in needs a release, commit or version that ends the clause (landed in the third release.), a version number after v, release or version, or main, master or trunk, so the first packet landed in the queue, landed in the release queue and the commit that HEAD points to stay silent.',
    ),
    "prose-agency.false-agency": (
        'Enforced at every tier: a deleted actor is a defect in any register. Subject-anchored, not verb-anchored -- "the data tells us" is the tell, "tells" alone is not -- which keeps "the loader resolves paths" clean. The `allows you to` band (allows/enables/permits/empowers + you/users/ developers/teams/clients) was removed in human labelling, 2026-10: all 15 human-reviewed hits were false positives, because "the cache allows you to", or even "this change enables teams to", names the subject that acts, so no actor is deleted. The same labelling restricted `becomes` to a following determiner ("becomes a fix"): "the feedback becomes clearer" is a state change, not an abstraction acting. Also the mechanised half of the register catalog\'s "False agency" entry; see ai-tells-register.false-agency-remainder for the judgement remainder. .vale.ini keeps it at error for source comments.',
        'Enforced at every tier: a deleted actor is a defect in any register. Subject-anchored, not verb-anchored -- "the data tells us" is the tell, "tells" alone is not -- which keeps "the loader resolves paths" clean. The `allows you to` band (allows/enables/permits/empowers + you/users/ developers/teams/clients) was removed in human labelling, 2026-10: all 15 human-reviewed hits were false positives, because "the cache allows you to", or even "this change enables teams to", names the subject that acts, so no actor is deleted. The same labelling restricted `becomes` to a following determiner ("becomes a fix"): "the feedback becomes clearer" is a state change, not an abstraction acting. Also the mechanised half of the register catalog\'s "False agency" entry; see ai-tells-register.false-agency-remainder for the judgement remainder. The retired 2.x .vale.ini keeps it at error for source comments.',
    ),
    "prose-agency.agentless-passive": (
        'Only the two shapes where the deletion is the point: a dummy or abstract subject carrying the verb, and the stock agentless confessions. Passives that name their agent ("the record was created by the importer") and state descriptions ("the rule is disabled") stay clean. Measures the SENTENCE; prose-density.passive-density measures the DOCUMENT, and neither subsumes the other. .vale.ini keeps it at error for source comments. Narrowed in human labelling, 2026-10, which marked all three reviewed hits false positives: "that was agreed" (dropped from the dummy-subject band: "that" points at a named antecedent), the referential `to be` raising form ("it was determined to be too costly", where "it" is the option under review), and the audience prerequisite "it is assumed that the reader knows", a stock scope statement.',
        'Only the two shapes where the deletion is the point: a dummy or abstract subject carrying the verb, and the stock agentless confessions. Passives that name their agent ("the record was created by the importer") and state descriptions ("the rule is disabled") stay clean. Measures the SENTENCE; prose-density.passive-density measures the DOCUMENT, and neither subsumes the other. The retired 2.x .vale.ini keeps it at error for source comments. Narrowed in human labelling, 2026-10, which marked all three reviewed hits false positives: "that was agreed" (dropped from the dummy-subject band: "that" points at a named antecedent), the referential `to be` raising form ("it was determined to be too costly", where "it" is the option under review), and the audience prerequisite "it is assumed that the reader knows", a stock scope statement.',
    ),
    "prose-agency.narrator-distance": (
        'The opener forms are anchored to line start, because these phrases are a tell only in that position: "what people tend to forget is documented in the runbook" mid-sentence is ordinary prose. `ignorecase` is absent from the Vale source, so ignore_case is false and the case alternations inside the pattern are load-bearing. Advisory rather than enforced at relaxed: a blog or an essay legitimately uses the lecturer opener. .vale.ini disables it for the package\'s own normative source files.',
        'The opener forms are anchored to line start, because these phrases are a tell only in that position: "what people tend to forget is documented in the runbook" mid-sentence is ordinary prose. `ignorecase` is absent from the Vale source, so ignore_case is false and the case alternations inside the pattern are load-bearing. Advisory rather than enforced at relaxed: a blog or an essay legitimately uses the lecturer opener. The retired 2.x .vale.ini disables it for the package\'s own normative source files.',
    ),
    "prose-craft.misnomer": (
        'RAS syndrome. Split from Redundancy.yml because the cause differs and so does the diagnosis: a grammatical redundancy ("past history") is a slip in the sentence, a misnomer is a gap in what the writer knows the initialism expands to, so it tells you to check the surrounding text for more of the same. CRAFT AXIS despite a very low human base rate (0.1 hits per 10k words): a model that has seen the expansion is LESS likely to make this error than a human writing quickly, so as a generated-text signal it points the wrong way.',
        'RAS syndrome. Split from the retired Vale style Redundancy.yml because the cause differs and so does the diagnosis: a grammatical redundancy ("past history") is a slip in the sentence, a misnomer is a gap in what the writer knows the initialism expands to, so it tells you to check the surrounding text for more of the same. CRAFT AXIS despite a very low human base rate (0.1 hits per 10k words): a model that has seen the expansion is LESS likely to make this error than a human writing quickly, so as a generated-text signal it points the wrong way.',
    ),
    "prose-format.no-unicode-dash": (
        "Replaces the disabled ai-tells.EmDashUsage. The difference that makes it usable: it matches ONLY the real Unicode characters, not the literal `--` this house style writes (measured 6,743 uses of `--` against 2,124 real dashes, so the upstream rule fired ~40 times per document on the house convention and buried every other finding). `scope: raw` is required here: Vale's default scope skips code fences, indented code, and inline code, which is where a pasted Unicode dash does the most damage. Measured on a fixture carrying one dash in each position, the default scope found 1 of 4 and raw found all 4. Also measured for source comments: 172 hits, all real U+2014/U+2013 (206 Unicode dashes against 2,591 ASCII `--` across the same 55 files), which is why .vale.ini puts it in the source allowlist at error. Kept at error after the 2026-09-12 audit weighed a demotion: the character is the strongest single origin signal in the corpora (6.79 per 1,000 words in unguided model prose against 0.28 in pre-2022 human prose, a 24x ratio; 15x with the genre held to READMEs), and demoting it to warning let 11 more of 48 unguided model documents pass the `normal` gate while the human cost of the error was 6 dashes in 27k words. ai-tells-formatting.em-dash-density carries the per-document density signal. Advisory at relaxed: an issue comment may keep its dashes. Go->Python: Vale's `\\x{2014}` hex-brace form is rewritten as `—`.",
        "Replaces the disabled ai-tells.EmDashUsage. The difference that makes it usable: it matches ONLY the real Unicode characters, not the literal `--` this house style writes (measured 6,743 uses of `--` against 2,124 real dashes, so the upstream rule fired ~40 times per document on the house convention and buried every other finding). `scope: raw` is required here: Vale's default scope skips code fences, indented code, and inline code, which is where a pasted Unicode dash does the most damage. Measured on a fixture carrying one dash in each position, the default scope found 1 of 4 and raw found all 4. Also measured for source comments: 172 hits, all real U+2014/U+2013 (206 Unicode dashes against 2,591 ASCII `--` across the same 55 files), which is why the retired 2.x .vale.ini puts it in the source allowlist at error. Kept at error after the 2026-09-12 audit weighed a demotion: the character is the strongest single origin signal in the corpora (6.79 per 1,000 words in unguided model prose against 0.28 in pre-2022 human prose, a 24x ratio; 15x with the genre held to READMEs), and demoting it to warning let 11 more of 48 unguided model documents pass the `normal` gate while the human cost of the error was 6 dashes in 27k words. ai-tells-formatting.em-dash-density carries the per-document density signal. Advisory at relaxed: an issue comment may keep its dashes. Go->Python: Vale's `\\x{2014}` hex-brace form is rewritten as the literal U+2014 character.",
    ),
    "prose-inflation.slop-lexicon": (
        "E2 in the retired slop-lint.py. This is the maintained mechanical ban list, and it is why ai-tells.OverusedVocabulary ships disabled: that rule carries ~190 tokens of the retired 2023-mid-2024 era band plus a creative-writing tail and words with ordinary technical uses. Enforced at every tier and kept at error for source comments in .vale.ini -- a marketing adjective is a defect in any register.",
        "E2 in the retired slop-lint.py. This is the maintained mechanical ban list, and it is why ai-tells.OverusedVocabulary ships disabled: that rule carries ~190 tokens of the retired 2023-mid-2024 era band plus a creative-writing tail and words with ordinary technical uses. Enforced at every tier and kept at error for source comments in the retired 2.x .vale.ini -- a marketing adjective is a defect in any register.",
    ),
    "prose-inflation.business-jargon": (
        "Three bands: meeting-register verbs, idioms whose literal reading is not the intended one, and verbed nouns plus vision vocabulary. The idiom band is a second defect on top of the register one: a reader who learned English elsewhere has to look it up. Harvested from neighbor's EnglishIdiom, proselint's CorporateSpeak, and Joblint's Visionary, minus entries already present and minus `greenfield`, which names a real project condition. Enforced at every tier and kept at error for source comments in .vale.ini.",
        "Three bands: meeting-register verbs, idioms whose literal reading is not the intended one, and verbed nouns plus vision vocabulary. The idiom band is a second defect on top of the register one: a reader who learned English elsewhere has to look it up. Harvested from neighbor's EnglishIdiom, proselint's CorporateSpeak, and Joblint's Visionary, minus entries already present and minus `greenfield`, which names a real project condition. Enforced at every tier and kept at error for source comments in the retired 2.x .vale.ini.",
    ),
    "prose-inflation.vague-declarative": (
        'The tell is an abstract plural subject plus a bare significance predicate. The closing `\\b` on each adjective keeps "the implications are documented in ADR-4" clean: a predicate that continues into a specific is not this tell. Kept at error for source comments in .vale.ini.',
        'The tell is an abstract plural subject plus a bare significance predicate. The closing `\\b` on each adjective keeps "the implications are documented in ADR-4" clean: a predicate that continues into a specific is not this tell. Kept at error for source comments in the retired 2.x .vale.ini.',
    ),
    "prose-inflation.additive-hedge": (
        'Both halves are claimed, and the negation exists only to inflate the second. Kept at error for source comments in .vale.ini. This is the mechanised form of the structure catalog\'s "Not-only-but-also" tell; the broader contrastive-inversion family is ai-tells-structure.contrastive-inversion.',
        'Both halves are claimed, and the negation exists only to inflate the second. Kept at error for source comments in the retired 2.x .vale.ini. This is the mechanised form of the structure catalog\'s "Not-only-but-also" tell; the broader contrastive-inversion family is ai-tells-structure.contrastive-inversion.',
    ),
    "prose-scope.rejected-alternative": (
        'Excluded at relaxed and disabled by glob for specs/, .specify/, ADR paths, and CONTRIBUTING/constitution in .vale.ini: an ADR or spec IS the place for this content, so the disposition inverts by genre rather than by trying to detect the genre from the prose. Anchored to constructions that announce a comparison against a road not taken, never to "instead" or "rather" alone -- those do ordinary work ("run this instead of the wrapper"). "in favour of" needs a `because` clause, because a changelog line ("dropped X in favour of Y") states the delta, which is that genre\'s whole job. Mechanised half of the content-shape catalog\'s "Over-writing" entry; the unnamed-alternative case is ai-tells-content-shape.unasked-for-rationale.',
        'Excluded at relaxed and disabled by glob for specs/, .specify/, ADR paths, and CONTRIBUTING/constitution in the retired 2.x .vale.ini: an ADR or spec IS the place for this content, so the disposition inverts by genre rather than by trying to detect the genre from the prose. Anchored to constructions that announce a comparison against a road not taken, never to "instead" or "rather" alone -- those do ordinary work ("run this instead of the wrapper"). "in favour of" needs a `because` clause, because a changelog line ("dropped X in favour of Y") states the delta, which is that genre\'s whole job. Mechanised half of the content-shape catalog\'s "Over-writing" entry; the unnamed-alternative case is ai-tells-content-shape.unasked-for-rationale.',
    ),
    "ste-punctuation.colon-terminates-sentence-for-count": (
        "The colon rule changes the sentence UNIT: the lead-in is measured against its own procedural cap; a runtime must select twenty or twenty-five from the text type of the lead-in, exactly as the two sentence-length rules do. Each list item is then counted as its own sentence against the same cap. metrics.md gives the algorithm and states why this sentence unit differs from the paragraph-sentence unit. The three counting definitions that sit beside it in the specification (8.5 parentheticals, 8.6 elements, 8.7 hyphenated groups) are tokenizer contracts, not review questions; they live in docs/metrics.md phases 0-8 rather than in this catalogue.",
        "The colon rule changes the sentence UNIT: the lead-in is measured against its own cap. The specification selects twenty or twenty-five words from the text type of the lead-in; this rule ships a fixed cap of twenty for the text before the colon. Each list item is then counted as its own sentence, and its cap follows the text type of that item, as for any sentence. metrics.md gives the algorithm and states why this sentence unit differs from the paragraph-sentence unit. The three counting definitions that sit beside it in the specification (8.5 parentheticals, 8.6 elements, 8.7 hyphenated groups) are tokenizer contracts, not review questions; they live in the Word counting and Sentence boundaries sections of https://github.com/slopvac/slopvac/blob/v2.18.1/packages/slopvac-lint/docs/metrics.md rather than in this catalogue.",
    ),
    "ste-words.approved-word-substitution": (
        "The pair set is ours. It seeds from the specification's own recurring-error table (a factual list of 39 word pairs) and adds software-documentation entries. Full pair set lives in seed-vocabulary.json; this rule file carries an illustrative subset so the YAML stays reviewable. Advisory at relaxed tier because a longer synonym is understood, only inconsistent.",
        "The pair set is ours. It seeds from the specification's own recurring-error table (a factual list of 39 word pairs) and adds software-documentation entries. The substitutions map of this rule holds the pair set. Advisory at relaxed tier because a longer synonym is understood, only inconsistent.",
    ),
    "ste-words.domain-noun-category-membership": (
        "The specification states its own category example lists are not exhaustive, so absence from a list proves nothing. Membership is therefore a judgement, and the category set itself is project configuration (see domain-categories.md).",
        "The specification states its own category example lists are not exhaustive, so absence from a list proves nothing. Membership is therefore a judgement, and the category set itself is project configuration.",
    ),
    # The rules merged by the owner's rule review (2026-12-25, slopvac-sc49.19): a note that
    # named a merged rule names the rule that holds its check now.
    "prose-discipline.marketing-register": (
        "Paired with orwell.unsupported-evaluative, which owns the token list. This half exists because the token list is perishable and incomplete: a passage can carry the marketing register with no listed word in it, and that is the commoner failure in generated prose.",
        "Paired with prose-inflation.slop-lexicon, which owns the token list. This half exists because the token list is perishable and incomplete: a passage can carry the marketing register with no listed word in it, and that is the commoner failure in generated prose.",
    ),
    "prose-discipline.marketing-lexicon": (
        "Distinct from orwell.unsupported-evaluative by test rather than by taste: that rule asks whether evidence is present, this one asks whether the word belongs to advertising at all. `bulletproof` fails even with a benchmark beside it.",
        "Distinct from prose-inflation.slop-lexicon by test rather than by taste: that rule asks whether evidence is present, this one asks whether the word belongs to advertising at all. `bulletproof` fails even with a benchmark beside it.",
    ),
    "ai-tells-register.false-agency-remainder": (
        'Judgement remainder of prose-agency.false-agency, which mechanises the seven named subject-verb bands. This rule carries the open case, because the catalog\'s own definition -- "an abstraction promoted to actor" -- is productive: any abstract noun can occupy the subject slot, so no closed list finishes the job. The catalog distinguishes it from the two entries around it: those grant a component desert ("earns its keep", ai-tells-register.anthropomorphised-justification-core) or self-causation ("falls out naturally", ai-tells-register.organic-consequence-core). An artifact that disclaims a claim ("this change makes no claim about...") is ai-tells-register.disclaimed-claim-core, not this rule.',
        'Judgement remainder of prose-agency.false-agency, which mechanises the seven named subject-verb bands. This rule carries the open case, because the catalog\'s own definition -- "an abstraction promoted to actor" -- is productive: any abstract noun can occupy the subject slot, so no closed list finishes the job. The catalog distinguishes it from the two entries around it: those grant a component desert ("pulls its weight", ai-tells-register.anthropomorphised-justification-core) or self-causation ("falls out naturally", ai-tells-register.organic-consequence-core). An artifact that disclaims a claim ("this change makes no claim about...") is ai-tells-register.disclaimed-claim-core, not this rule.',
    ),
}
_SENTENCE_END = re.compile(r"(?<=[.!?])\s+")


def mentions_removed_rule(text: str) -> bool:
    """Whether ``text`` names a removed rule by id, or describes one by a listed phrase."""
    return any(local in text for local in _REMOVED_LOCAL_IDS) or any(
        sentence in text for sentence in REMOVED_RULE_SENTENCES
    )


def scrub_removed_rules(text: str) -> str:
    """Drop each sentence of ``text`` that names a removed rule.

    A message or note that mentions a removed rule reaches rule pages and ``explain``.
    The remaining sentences read on their own. A text that is only such a sentence is a
    conversion error, because it would need a human rewrite.
    """
    if not mentions_removed_rule(text):
        return text
    kept = [p for p in _SENTENCE_END.split(text.strip()) if not mentions_removed_rule(p)]
    if not kept:
        raise ConversionError(f"text names only a removed rule: {text!r}")
    return " ".join(kept)


def _scrub(value):
    if isinstance(value, str):
        return scrub_removed_rules(value)
    if isinstance(value, list):
        return [_scrub(v) for v in value]
    if isinstance(value, dict):
        return {k: _scrub(v) for k, v in value.items()}
    return value


def convert_rule(rule: dict) -> dict:
    """One 2.x rule mapping to one v3 rule mapping. ``tiers`` is dropped."""
    out = _scrub_rule(_convert_rule(rule))
    return out


def _scrub_rule(out: dict) -> dict:
    """Scrub every user-facing text of a converted rule. The rule id stays as it is."""
    return {k: (v if k in ("id", "match") else _scrub(v)) for k, v in out.items()}


def _convert_rule(rule: dict) -> dict:
    out: dict = {
        "id": rule["id"],
        "name": rule["name"],
        "message": rule["message"],
    }
    judgement = rule["kind"] == "judgement"
    # The 2.x loader forces judgement severity to suggestion and defaults the rest.
    out["severity"] = "suggestion" if judgement else rule.get("severity", "warning")
    out["scope"] = rule.get("scope", "prose")
    if rule.get("text_type", "any") != "any":
        out["text_type"] = rule["text_type"]
    out["match"] = _convert_match(rule)
    if rule.get("contexts") is not None:
        # An empty list is a value the v3 schema allows; only an absent key is omitted.
        out["contexts"] = {
            k: list(v) for k, v in rule["contexts"].items() if v is not None
        }
    if rule.get("exceptions"):
        out["exceptions"] = [_convert_exception(n) for n in rule["exceptions"]]
    if rule.get("allowlist"):
        out["allowlist"] = list(rule["allowlist"])
    if rule.get("examples"):
        out["examples"] = [
            {k: v for k, v in e.items() if v is not None} for e in rule["examples"]
        ]
    if rule.get("fix") is not None:
        out["fix"] = rule["fix"]
    for key in ("ai_signal", "ai_signal_source"):
        if key in rule:
            out[key] = rule[key]
    out["citation"] = {k: v for k, v in rule["provenance"].items() if v is not None}
    return out


def _category_description(category: dict) -> str:
    description = str(category["description"])
    override = CATEGORY_DESCRIPTION_OVERRIDES.get(category["id"])
    if override is not None and description == override[0]:
        return override[1]
    return description


def _apply_citation_note_override(category_id: str, source: dict, rule: dict) -> dict:
    """Replace the stale note of ``rule``; ``source`` is the raw 2.x rule, checked unscrubbed."""
    key = f"{category_id}.{rule['id']}"
    override = CITATION_NOTE_OVERRIDES.get(key)
    if override is None:
        return rule
    citation = rule["citation"]
    if source["provenance"].get("note") != override[0]:
        raise ConversionError(
            f"{key}: the citation note no longer matches the stale text of its override"
        )
    return {**rule, "citation": {**citation, "note": override[1]}}


def _sha256(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


# The rule keys an override may set whole. `match` and `citation` have their own entries.
OVERRIDE_RULE_FIELDS = frozenset(
    {
        "contexts",
        "exceptions",
        "allowlist",
        "examples",
        "message",
        "name",
        "what",
        "why",
        "exclude_blocks",
        "severity",
    }
)
# The rule keys an override must give nonblank text. `what` and `why` are 3.x only: the 2.x
# YAML never has them, so an override adds them, guarded by the hash of an absent value.
OVERRIDE_TEXT_FIELDS = frozenset({"message", "name", "what", "why"})
# The match keys an override may set, each with the matcher kind that owns it. An override
# never gives a matcher the payload of another kind (docs/contract/rules.md, the match kinds).
OVERRIDE_MATCH_FIELDS = {
    "substitutions": "substitution",
    "tokens": "tokens",
    "metric": "metric",
    "pattern": "metric",
    # 3.x only: the part-of-speech entries of a pattern rule, added under an absent value.
    "pos": "pattern",
}


def _match_value_is_wellformed(name: str, value: object) -> bool:
    """Whether ``value`` has the shape the schema gives the match field ``name``."""
    if name in ("metric", "pattern"):
        return isinstance(value, str) and bool(value)
    if name == "pos":
        return (
            isinstance(value, list)
            and bool(value)
            and all(isinstance(entry, dict) and isinstance(entry.get("group"), str) for entry in value)
        )
    if name == "tokens":
        return (
            isinstance(value, list)
            and bool(value)
            and all(isinstance(t, str) and t.strip() for t in value)
        )
    return (
        isinstance(value, dict)
        and bool(value)
        and all(isinstance(k, str) and k and isinstance(v, str) for k, v in value.items())
    )


def _value_sha256(value: object) -> str:
    """SHA-256 of the canonical JSON of a converted value; an absent value hashes as null."""
    return _sha256(json.dumps(value, sort_keys=True, ensure_ascii=False))


def _guarded_value(key: str, name: str, entry: dict, current: dict) -> object:
    """The replacement of one overridden field, once the converted source still matches."""
    if _value_sha256(current.get(name)) != entry["source_sha256"]:
        raise ConversionError(
            f"{key}: the converted {name} no longer matches its 3.x override"
        )
    value = entry["value"]
    if name in OVERRIDE_TEXT_FIELDS and not (isinstance(value, str) and value.strip()):
        raise ConversionError(
            f"{key}: the 3.x {name} override is null or empty; the converter requires nonblank text"
        )
    return value


def _match_field_value(
    key: str, name: str, kind: str, entry: dict[str, object], match: dict[str, object]
) -> object:
    """The replacement of match field ``name``, once ``match`` is of ``kind`` and the value fits."""
    if match.get("kind") != kind:
        raise ConversionError(
            f"{key}: match field {name!r} needs a {kind!r} matcher, "
            f"not {match.get('kind')!r}"
        )
    value = _guarded_value(key, name, entry, match)
    if not _match_value_is_wellformed(name, value):
        raise ConversionError(f"{key}: the 3.x {name} override is malformed")
    return value


def apply_rule_override(category_id: str, source: dict, rule: dict) -> dict:
    """Give ``rule`` its 3.x-only fields; ``source`` is the raw 2.x rule.

    The frozen 2.x YAML is never edited, so a rule that 3.x ships differently carries the
    difference in ``v3_rule_overrides.json``. Every entry names the SHA-256 of the 2.x text
    or converted value it replaces, and a source that drifts from it fails the conversion.
    An entry holds any of: ``pattern`` (guarded by ``source_pattern_sha256``), ``note``
    (``source_note_sha256``), ``fields`` (whole top-level rule keys) and ``match_fields``
    (keys of the match), the last two as ``{name: {source_sha256, value}}``.
    """
    key = f"{category_id}.{rule['id']}"
    override = RULE_OVERRIDES.get(key)
    if override is None:
        return rule
    out = dict(rule)
    if "pattern" in override:
        if _sha256(str(source.get("pattern"))) != override["source_pattern_sha256"]:
            raise ConversionError(
                f"{key}: the 2.x pattern no longer matches its 3.x override"
            )
        out["match"] = {**out["match"], "pattern": override["pattern"]}
    if "note" in override:
        if (
            _sha256(str(source["provenance"].get("note")))
            != override["source_note_sha256"]
        ):
            raise ConversionError(
                f"{key}: the 2.x note no longer matches its 3.x override"
            )
        out["citation"] = {**out["citation"], "note": override["note"]}
    for name, entry in override.get("match_fields", {}).items():
        if name not in OVERRIDE_MATCH_FIELDS:
            raise ConversionError(f"{key}: match field {name!r} cannot be overridden")
        kind = OVERRIDE_MATCH_FIELDS[name]
        out["match"] = {
            **out["match"],
            name: _match_field_value(key, name, kind, entry, out["match"]),
        }
    for name, entry in override.get("fields", {}).items():
        if name not in OVERRIDE_RULE_FIELDS:
            raise ConversionError(f"{key}: field {name!r} cannot be overridden")
        out[name] = _guarded_value(key, name, entry, out)
    return _reasons_after_message(out)


def _reasons_after_message(rule: dict[str, object]) -> dict[str, object]:
    """``rule`` with ``what`` and ``why``, when it has them, right after ``message``."""
    reasons = {k: rule[k] for k in ("what", "why") if k in rule}
    out: dict[str, object] = {}
    for name, value in rule.items():
        if name not in reasons:
            out[name] = value
        if name == "message":
            out.update(reasons)
    return out


def _apply_fix_override(category_id: str, source: dict, rule: dict) -> dict:
    """Replace the stale fix of ``rule``; ``source`` is the raw 2.x rule."""
    key = f"{category_id}.{rule['id']}"
    override = FIX_OVERRIDES.get(key)
    if override is None:
        return rule
    if source.get("fix") != override[0]:
        raise ConversionError(
            f"{key}: the fix no longer matches the stale text of its override"
        )
    return {**rule, "fix": override[1]}


# Rules whose citation note gives a 2.x level or profile default, by tier or profile, and does
# not date it. A 3.0 profile sets no rule level (docs/contract/profiles.md, section 1), so
# such a claim is history: the converter ends the note with ``TWO_X_LEVEL_MARKER``, and the
# rule page says under a marked note how to set the level. A note that dates its own claim
# (`In 2.x, ...`) or gives a 3.x level is not listed.
TWO_X_LEVEL_MARKER = (
    "A level or default that this note gives for a tier or a profile is from 2.x."
)
TWO_X_LEVEL_NOTES = frozenset(
    {
        "ai-residue.chat-leakage",
        "ai-tells-content-shape.fabricated-citations-remainder",
        "ai-tells-content-shape.over-writing-remainder",
        "ai-tells-content-shape.unasked-for-rationale",
        "ai-tells-content-shape.vaporware-description",
        "ai-tells-formatting.em-dash-density",
        "ai-tells-formatting.heading-hierarchy",
        "ai-tells-formatting.title-case-heading",
        "ai-tells-register.organic-consequence-core",
        "ai-tells-register.sycophantic-meta-residue",
        "ai-tells-register.urgency-inflation-core",
        "ai-tells-structure.cataphoric-lead-in-core",
        "ai-tells-structure.fragment-question-pivot",
        "ai-tells-structure.negative-guarantee-core",
        "ai-tells-structure.vague-attribution-core",
        "docs-discipline.history-narration",
        "docs-discipline.internal-refs",
        "docs-discipline.no-longer-change",
        "docs-discipline.status-language",
        "prose-agency.false-agency",
        "prose-agency.narrator-distance",
        "prose-craft.acronym-periods",
        "prose-craft.conflict-markers",
        "prose-craft.directional-ref",
        "prose-craft.first-person-plural",
        "prose-craft.future-tense",
        "prose-craft.gerund-heading",
        "prose-craft.hyphens",
        "prose-craft.latinisms",
        "prose-craft.link-text",
        "prose-craft.negative-requirement",
        "prose-craft.ordinals",
        "prose-craft.politeness",
        "prose-craft.unclear-antecedent",
        "prose-craft.versions",
        "prose-format.no-unicode-dash",
        "prose-format.prose-block",
        "prose-inclusive.ableist",
        "prose-inclusive.device-assumption",
        "prose-inflation.apologizing",
        "prose-inflation.borderline-hype",
        "prose-inflation.business-jargon",
        "prose-inflation.document-preamble",
        "prose-inflation.hedge-stack",
        "prose-inflation.intensifier",
        "prose-inflation.slop-lexicon",
        "prose-inflation.vague-quantifier",
        "prose-scope.epigram",
        "prose-scope.implementation-leak",
        "prose-scope.rejected-alternative",
        "prose-scope.unrequested-reassurance",
        "ste-descriptive.paragraph-has-multiple-topics",
        "ste-descriptive.paragraph-without-related-information",
        "ste-nouns.multiword-noun-too-long",
        "ste-practices.ambiguous-preposition-with",
        "ste-practices.false-friend-term",
        "ste-practices.latin-abbreviation",
        "ste-practices.omitted-conjunction-that",
        "ste-practices.possessive-form-unclear",
        "ste-practices.unclear-demonstrative-this",
        "ste-practices.unclear-pronoun",
        "ste-procedural.note-gives-instruction",
        "ste-procedural.sentence-too-long-procedural",
        "ste-punctuation.hyphen-missing-in-compound-modifier",
        "ste-punctuation.parentheses-misuse",
        "ste-punctuation.semicolon-used",
        "ste-safety.risk-level-word-missing-or-wrong",
        "ste-sentences.missing-article-or-determiner",
        "ste-sentences.sentence-not-short-or-clear",
        "ste-verbs.passive-voice",
        "ste-words.approved-word-substitution",
        "ste-words.obligation-word-substitution",
    }
)


def _mark_two_x_level(category_id: str, rule: dict) -> dict:
    """End the citation note of a rule in ``TWO_X_LEVEL_NOTES`` with the marker."""
    if f"{category_id}.{rule['id']}" not in TWO_X_LEVEL_NOTES:
        return rule
    citation = rule["citation"]
    note = f"{citation['note'].rstrip()} {TWO_X_LEVEL_MARKER}"
    return {**rule, "citation": {**citation, "note": note}}


def convert_category(category: dict, *, core: bool = True) -> dict:
    """One 2.x category mapping to a v3 category instance.

    With ``core`` (the repository's own 2.x catalogue), the category's 3.x-only rules
    from ``v3_added_rules.json`` follow its 2.x rules. A ``--rules-dir`` of house rules
    gets none of them.
    """
    if not CATEGORY_ID.fullmatch(str(category.get("id", ""))):
        raise ConversionError(f"invalid category id {category.get('id')!r}")
    out: dict = {
        "schema_version": SCHEMA_VERSION,
        "id": category["id"],
        "title": category["title"],
        "description": _category_description(category),
    }
    for key in ("weight", "max_per_100_words", "recommended_for"):
        if key in category:
            out[key] = category[key]
    out["rules"] = [
        apply_rule_override(
            category["id"],
            r,
            _apply_fix_override(
                category["id"],
                r,
                _apply_citation_note_override(category["id"], r, convert_rule(r)),
            ),
        )
        for r in category["rules"]
        if f"{category['id']}.{r['id']}" not in REMOVED_RULES
    ]
    if core:
        out["rules"] += added_rules(category["id"], {r["id"] for r in category["rules"]})
        out["rules"] = [_mark_two_x_level(category["id"], r) for r in out["rules"]]
    return out


# The keys of an added rule that 2.x has no field for. The converter sets them after the
# message, as it does for an override.
ADDED_TEXT_FIELDS = ("what", "why")


def added_rule_sources(category_id: str) -> list[dict]:
    """The 2.x-shaped sources of the 3.x-only rules of ``category_id``, in file order.

    Each value of ``v3_added_rules.json`` holds ``why`` (the reason 3.x adds the rule) and
    ``rule``, a rule in the 2.x YAML shape plus ``what`` and ``why``. The key must be
    ``<category>.<rule id>``.
    """
    found = []
    for key, entry in ADDED_RULES.items():
        category, _, rule_id = key.partition(".")
        if category != category_id:
            continue
        rule = entry.get("rule") if isinstance(entry, dict) else None
        if not isinstance(rule, dict):
            raise ConversionError(f"{key}: an added rule needs an object with a `rule` object")
        if rule.get("id") != rule_id:
            raise ConversionError(f"{key}: the added rule's id is {rule.get('id')!r}")
        if not (isinstance(entry.get("why"), str) and entry["why"].strip()):
            raise ConversionError(f"{key}: an added rule needs a nonblank reason in `why`")
        found.append(rule)
    return found


# `{{listed:<category>.<rule>}}` in an added rule's pattern stands for the words of a 2.x
# list rule, so the added rule can leave them to it. The list stays written once.
LISTED_PLACEHOLDER = re.compile(r"\{\{listed:([a-z0-9-]+)\.([a-z0-9-]+)\}\}")
# The shape of such a list rule: a comma, space, one group of alternatives and a word end.
LISTED_SHAPE = re.compile(r",\\s\+(\(\?:[^()]+\))\\b")


def listed_words(category_id: str, rule_id: str) -> str:
    """The alternation of the converted 2.x list rule ``<category_id>.<rule_id>``."""
    patterns = [
        rule["match"].get("pattern", "")
        for category in load_categories(DEFAULT_RULES_DIR)
        if category["id"] == category_id
        for rule in convert_category(category, core=False)["rules"]
        if rule["id"] == rule_id
    ]
    found = LISTED_SHAPE.fullmatch(patterns[0]) if patterns else None
    if not found:
        raise ConversionError(f"{category_id}.{rule_id}: not a rule that lists words")
    return found[1]


def fill_listed_words(pattern: str) -> str:
    """``pattern`` with each ``{{listed:…}}`` placeholder replaced by that rule's words."""
    return LISTED_PLACEHOLDER.sub(lambda name: listed_words(name[1], name[2]), pattern)


def added_rules(category_id: str, existing: set[str]) -> list[dict]:
    """The converted 3.x-only rules of ``category_id``; ``existing`` holds its 2.x rule ids."""
    out = []
    for source in added_rule_sources(category_id):
        key = f"{category_id}.{source['id']}"
        if source["id"] in existing:
            raise ConversionError(f"{key}: an added rule has the id of a 2.x rule")
        texts = {name: source.get(name) for name in ADDED_TEXT_FIELDS}
        for name, value in texts.items():
            if not (isinstance(value, str) and value.strip()):
                raise ConversionError(f"{key}: an added rule needs a nonblank {name}")
        shape = {k: v for k, v in source.items() if k not in ADDED_TEXT_FIELDS}
        if "pattern" in shape:
            shape["pattern"] = fill_listed_words(shape["pattern"])
        rule = convert_rule(shape)
        out.append(_reasons_after_message({**rule, **texts}))
    return out


def check_added_categories(categories: list[dict]) -> None:
    """Fail when an added rule names a category that no 2.x or 3.0 category holds."""
    known = {c["id"] for c in categories}
    for key in ADDED_RULES:
        if key.partition(".")[0] not in known:
            raise ConversionError(f"{key}: an added rule names an unknown category")


def extract_tiers(category: dict) -> dict[str, dict[str, str]]:
    """The 2.x per-profile dispositions, keyed by ``<category>.<rule>``."""
    return {
        f"{category['id']}.{r['id']}": dict(r["tiers"])
        for r in category["rules"]
        if "tiers" in r and f"{category['id']}.{r['id']}" not in REMOVED_RULES
    }


def load_categories(rules_dir: Path) -> list[dict]:
    """Every category document in ``rules_dir``, in file then document order."""
    categories: list[dict] = []
    for path in sorted(rules_dir.glob("*.y*ml")):
        for document in yaml.safe_load_all(path.read_text(encoding="utf-8")):
            if isinstance(document, dict):
                categories.append(document)
    return categories


def is_core_catalogue(rules_dir: Path) -> bool:
    """Whether ``rules_dir`` is the repository's 2.x catalogue, which the additions extend."""
    return rules_dir.resolve() == DEFAULT_RULES_DIR.resolve()


def convert_dir(rules_dir: Path) -> list[dict]:
    categories = load_categories(rules_dir)
    core = is_core_catalogue(rules_dir)
    if core:
        check_added_categories(categories)
    return [convert_category(c, core=core) for c in categories]


def write_categories(out_dir: Path, converted_all: list[dict], *, prune: bool) -> None:
    """Write one ``<id>.json`` per category; `prune` deletes every other ``*.json``."""
    out_dir.mkdir(parents=True, exist_ok=True)
    written = set()
    for converted in converted_all:
        path = out_dir / f"{converted['id']}.json"
        path.write_text(
            json.dumps(converted, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
        )
        written.add(path.name)
    if prune:
        for stale in out_dir.glob("*.json"):
            if stale.name not in written:
                stale.unlink()


def category_drift(out_dir: Path, expected: Path, *, prune: bool) -> list[str]:
    """How `out_dir`'s ``*.json`` files differ from `expected`'s, one line per file."""
    want = {p.name: p.read_bytes() for p in expected.glob("*.json")}
    have = {p.name: p for p in out_dir.glob("*.json")} if out_dir.is_dir() else {}
    drift = [f"{name} is missing" for name in sorted(want.keys() - have.keys())]
    drift += [
        f"{name} differs"
        for name in sorted(want.keys() & have.keys())
        if have[name].read_bytes() != want[name]
    ]
    if prune:
        drift += [f"{name} is obsolete" for name in sorted(have.keys() - want.keys())]
    return drift


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    parser.add_argument("out_dir", type=Path)
    parser.add_argument("--rules-dir", type=Path, default=DEFAULT_RULES_DIR)
    parser.add_argument("--tiers-out", type=Path)
    parser.add_argument(
        "--prune", action="store_true", help="delete every other *.json in OUT_DIR"
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="write nothing; exit 1 when OUT_DIR differs from the converter output",
    )
    args = parser.parse_args(argv)
    if args.check and args.tiers_out:
        parser.error("--check writes nothing, so it takes no --tiers-out")

    categories = load_categories(args.rules_dir)
    tiers: dict[str, dict[str, str]] = {}
    converted_all: list[dict] = []
    core = is_core_catalogue(args.rules_dir)
    if core:
        try:
            check_added_categories(categories)
        except ConversionError as exc:
            print(f"error: {exc}", file=sys.stderr)
            return 1
    for category in categories:
        try:
            converted_all.append(convert_category(category, core=core))
        except ConversionError as exc:
            print(f"error: {category.get('id')}: {exc}", file=sys.stderr)
            return 1
        tiers.update(extract_tiers(category))
    if args.check:
        with tempfile.TemporaryDirectory() as scratch:
            expected = Path(scratch)
            write_categories(expected, converted_all, prune=False)
            drift = category_drift(args.out_dir, expected, prune=args.prune)
        for line in drift:
            print(f"drift: {line}", file=sys.stderr)
        return 1 if drift else 0
    write_categories(args.out_dir, converted_all, prune=args.prune)
    if args.tiers_out:
        args.tiers_out.write_text(
            json.dumps(tiers, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
    print(f"converted {len(categories)} categories", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
