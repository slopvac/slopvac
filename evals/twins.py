"""Model-family twins: a model writes from a human outline.

The generation run is separate from this repository's tests and needs a model
provider. This module never calls one itself. You give it a command that reads
a prompt on stdin and writes the document on stdout.

    python -m evals.twins outline                          # write outlines to the cache
    python -m evals.twins generate --family anthropic --max-invocations 100 \\
        --provider-cmd 'my-llm --model some-model' --model some-model
    python -m evals.twins record                           # hash twins into the manifest
    python -m evals.twins unwrap [--family anthropic]      # repair fenced cached twins, no call

Procedure
1. `outline` derives a structural outline from each human parent: heading
   placeholders, word budgets and topic anchors (identifiers, short code spans
   and numbers). The outline hash is pinned in the manifest, so a change in
   the procedure shows as a mismatch.
2. `generate` sends the prompt plus the outline to the provider command, once per
   pending slot of the chosen family. The provider sees no human sentence.
   Each call is reserved in `twins/<family>.ledger.jsonl` before it starts, and
   `--max-invocations` caps the reservations across resumes (`models.Budget`).
3. `record` hashes each generated file into the manifest and marks the slot
   `generated`. `generate` strips one code fence that wraps a whole output and
   refuses an ambiguous wrapper (empty, or fenced twice). A cached twin that
   is wrapped counts as stale. `unwrap` repairs the singly wrapped ones without
   a provider call and reports the ambiguous ones. Each twin has a `.binding.json`
   sidecar with the outline hash and prompt version it came from: `generate`
   writes a twin again when the binding differs, and `record` refuses a twin
   whose binding differs.
   Twins stay in the cache; model-output terms vary by provider.
"""

from __future__ import annotations

import argparse
import functools
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from datetime import UTC, datetime
from enum import Enum
from pathlib import Path
from typing import Any

from . import corpuslib as lib
from . import models, procs
from .textops import outline_for

PROMPT_VERSION = "1"
AMBIGUOUS_MESSAGE = (
    "the output is wrapped in more than one code fence, or in an empty one; inspect it"
)
PROMPT = """\
Write a complete {genre} document in {format} from the outline below.
Cover every section in order and mention each listed item.
Use the length the outline asks for. Write the way you normally would.
Output only the document.

Outline:
{outline}"""


def outline_text(parent: dict[str, Any], parent_text: str) -> str:
    return outline_for(parent_text, parent["genre"], parent["format"])


def parent_text(parent: dict[str, Any], cache: Path) -> str:
    path = (
        lib.committed_file(parent)
        if parent["committed"]
        else lib.cache_file(cache, parent["id"])
    )
    return path.read_text(encoding="utf-8")


def slots(manifest: dict[str, Any], family: str | None = None) -> list[dict[str, Any]]:
    return [
        d
        for d in manifest["documents"]
        if d["origin"] == "model-twin"
        and (family is None or d["source"]["family"] == family)
    ]


def run_provider(command: str, prompt: str, timeout: int) -> str:
    # run_group kills the provider's whole process group on timeout or interrupt,
    # so no paid descendant outlives a failed invocation.
    try:
        done = procs.run_group(shlex.split(command), input=prompt, timeout=timeout)
    except procs.OutputDecodeError as exc:
        if exc.returncode != 0:  # the exit status outranks the bad output
            raise RuntimeError(
                f"provider exited {exc.returncode}: "
                f"{procs.redact(exc.stderr.strip())[:200]}"
            ) from None
        # A model error, so `generate` reports it and exits 2; the run resumes.
        raise models.ModelEvalError("provider output was not valid UTF-8") from None
    if done.returncode != 0:
        raise RuntimeError(
            f"provider exited {done.returncode}: {procs.redact(done.stderr.strip())[:200]}"
        )
    return procs.redact_credentials(done.stdout)


def cmd_outline(manifest: dict[str, Any], cache: Path) -> int:
    by_id = {d["id"]: d for d in manifest["documents"]}
    bad = 0
    for slot in slots(manifest):
        parent = by_id[slot["source"]["outline_of"]]
        text = outline_text(parent, parent_text(parent, cache))
        if lib.sha256_text(text) != slot["source"]["outline_sha256"]:
            print(
                f"FAIL {slot['id']}: outline hash differs from the manifest",
                file=sys.stderr,
            )
            bad += 1
            continue
        target = cache / "outlines" / f"{parent['id']}.txt"
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")
    print(f"outlines written to {cache / 'outlines'}")
    return 1 if bad else 0


def binding_path(twin: Path) -> Path:
    """The sidecar that binds a cached twin to the outline and prompt it came from."""
    return twin.with_name(twin.name.removesuffix(".txt") + ".binding.json")


def binding(slot: dict[str, Any]) -> dict[str, str]:
    return {
        "outline_sha256": slot["source"]["outline_sha256"],
        "prompt_version": PROMPT_VERSION,
    }


_FENCE_OPEN_RE = re.compile(r" {0,3}(`{3,}|~{3,})(.*)")


def _blank(line: str) -> bool:
    return not line.strip()


def _fenced_inner(text: str) -> str | None:
    """The inner document when one code fence wraps all of `text`, else None.

    Rules (CommonMark fences, no Markdown parser, nothing trimmed):
    - the first non-blank line opens a fence: up to 3 spaces, then 3 or more
      backticks or tildes and an optional info string (no backtick in the info
      string of a backtick fence). The indentation is tested on the line as it
      is, so a 4-space opener is code, not a fence;
    - the last non-blank line closes it: up to 3 spaces, the same marker
      character, at least as many as the opener, and nothing else;
    - no line between them closes the fence early, so nothing is outside the
      pair, and an inner fence of a shorter marker or the other character stays
      inside;
    - the inner lines are kept byte for byte, including leading whitespace;
      only blank lines at the start and end of the result are dropped.
    """
    lines = text.split("\n")
    first = next((i for i, line in enumerate(lines) if not _blank(line)), None)
    last = next((i for i in range(len(lines) - 1, -1, -1) if not _blank(lines[i])), None)
    if first is None or last is None or first >= last:
        return None
    opener = _FENCE_OPEN_RE.fullmatch(lines[first].rstrip())
    if opener is None:
        return None
    marker, info = opener.groups()
    if marker[0] == "`" and "`" in info:
        return None
    closer = re.compile(f" {{0,3}}{re.escape(marker[0])}{{{len(marker)},}}[ \t]*")
    inner = lines[first + 1 : last]
    if any(closer.fullmatch(line) for line in inner) or not closer.fullmatch(lines[last]):
        return None
    while inner and _blank(inner[0]):
        inner.pop(0)
    while inner and _blank(inner[-1]):
        inner.pop()
    return "\n".join(inner)


class Fence(Enum):
    """How an output sits against its parent: the one classification everything shares."""

    BARE = "bare"
    UNWRAPPED = "unwrapped"
    AMBIGUOUS = "ambiguous"
    EMPTY = "empty"


@dataclass(frozen=True)
class Classified:
    """An output's `Fence` outcome and the file text it maps to.

    `text` is the twin file text (one final newline) for BARE and UNWRAPPED, and
    empty for AMBIGUOUS, which is never written.
    """

    fence: Fence
    text: str


def _trimmed(text: str) -> str:
    """Drop blank lines at both ends and trailing whitespace; never leading spaces."""
    lines = text.split("\n")
    while lines and _blank(lines[0]):
        lines.pop(0)
    return "\n".join(lines).rstrip() + "\n"


def classify(output: str, parent: str) -> Classified:
    """Classify a provider output (or a cached twin) against its parent.

    Some models return the document inside a code fence, which the runner would
    lint as one code block. `_fenced_inner` states the fence rules. Outcomes:
    - BARE: the output is not wrapped whole, or the parent is wrapped whole (a
      fence is then part of the document). The text is kept;
    - UNWRAPPED: exactly one outer wrapper is stripped, and what is inside is
      non-empty and not itself wrapped whole. The inner lines stay byte for byte;
    - AMBIGUOUS: the inside is empty or is itself wrapped whole, so the wrapper
      may be transport or document. Nothing is stripped.
    Leading spaces of the first non-blank line are never removed. The bytes are
    judged as given: a legacy file whose leading spaces an older write already
    stripped is classified as it reads now. `generate`, `unwrap` and `bound`
    all call this function.

    The outer trim (`_trimmed`) runs first, so classification sees the text that
    would be written (a trailing U+00A0 after a closing fence is dropped by the
    trim and must not hide a fence). The extracted inner body is not trimmed.
    Invariant guard: when BARE or UNWRAPPED would write text that does not itself
    classify as BARE against the same parent, the result is AMBIGUOUS, so a twin
    that `bound` would reject is refused instead of written and paid for again.
    """
    result = _classify_once(output, parent)
    if (
        result.fence is not Fence.AMBIGUOUS
        and _classify_once(result.text, parent).fence is not Fence.BARE
    ):
        return Classified(Fence.AMBIGUOUS, "")
    return result


def _classify_once(output: str, parent: str) -> Classified:
    return _classify_trimmed(_trimmed(lib.normalise(output)), parent)


def _classify_trimmed(text: str, parent: str) -> Classified:
    inner = None if _fenced_inner(parent) is not None else _fenced_inner(text)
    if inner is None:
        return Classified(Fence.BARE, text)
    if not inner.strip() or _fenced_inner(inner) is not None:
        return Classified(Fence.AMBIGUOUS, "")
    return Classified(Fence.UNWRAPPED, inner + "\n")


def binding_matches(twin: Path, slot: dict[str, Any]) -> bool:
    """Whether the twin has a sidecar that matches the slot's outline and prompt."""
    sidecar = binding_path(twin)
    if not (twin.is_file() and sidecar.is_file()):
        return False
    try:
        return json.loads(sidecar.read_text("utf-8")) == binding(slot)
    except json.JSONDecodeError:
        return False


def twin_fence(twin: Path, slot: dict[str, Any], parent: str) -> Fence | None:
    """The `Fence` of a cached twin, or None when its binding does not match."""
    if not binding_matches(twin, slot):
        return None
    text = twin.read_text(encoding="utf-8")
    if not text.strip():
        return Fence.EMPTY
    return classify(text, parent).fence


def bound(twin: Path, slot: dict[str, Any], parent: str) -> bool:
    """Whether a cached twin was written from the slot's outline and this prompt.

    Only a BARE twin is bound: a wrapped one predates the unwrap, and an empty
    or whitespace-only one (blanked by hand) is never bound.
    """
    return twin_fence(twin, slot, parent) is Fence.BARE


def ledger_path(cache: Path, family: str) -> Path:
    return cache / "twins" / f"{family}.ledger.jsonl"


def start_refusal(cache: Path, family: str) -> str | None:
    """Why a generate run must not start, or None. The ledger holds the spent count.

    A twin of the family or a ledger lock with no ledger means an earlier run
    spent calls that a fresh ledger would not count, which would reset the cap.
    """
    ledger = ledger_path(cache, family)
    if ledger.exists():
        return None
    lock = ledger.with_name(ledger.name + ".lock")
    left = sorted((cache / "twins").glob(f"twin.{family}.*.txt"))[:1]
    if lock.exists():
        left.append(lock)
    if left:
        return (
            f"{left[0].name} exists without {ledger.name}, so the spent invocations "
            "are unknown; restore the ledger or start with a fresh --cache"
        )
    return None


def cmd_generate(
    manifest: dict[str, Any],
    cache: Path,
    family: str,
    provider: str,
    limit: int | None,
    timeout: int,
    max_invocations: int,
    model: str | None = None,
) -> int:
    """Write one twin per pending slot, each call reserved in the family ledger.

    Exits 2 at the invocation cap, keeping every twin already written, and
    refuses to start when twins exist without their ledger. A provider call that
    outlasts `timeout` is recorded as failed and also exits 2. An unknown family
    exits 2 before any ledger, lock or cache I/O.
    """
    known = sorted({s["source"]["family"] for s in slots(manifest)})
    if family not in known:
        print(
            f"evals.twins generate: unknown family {family!r}; "
            f"the manifest has {', '.join(known)}",
            file=sys.stderr,
        )
        return 2
    refusal = start_refusal(cache, family)
    if refusal:
        print(f"evals.twins generate: {refusal}", file=sys.stderr)
        return 2
    try:
        with models.Budget(max_invocations, ledger_path(cache, family)) as budget:
            done = _generate(
                manifest, cache, family, provider, limit, timeout, budget, model
            )
    except models.BudgetExceeded as exc:
        print(
            f"evals.twins generate: {exc}; {cache / 'twins'} keeps the finished twins",
            file=sys.stderr,
        )
        return 2
    except (models.ModelEvalError, procs.UnsupportedPlatform) as exc:
        print(f"evals.twins generate: {exc}", file=sys.stderr)
        return 2
    except subprocess.TimeoutExpired as exc:
        # The ledger already holds the call as failed (`Budget.charged`).
        print(
            f"evals.twins generate: the provider call timed out after {exc.timeout}s "
            f"and is recorded as failed; {cache / 'twins'} keeps the finished twins",
            file=sys.stderr,
        )
        return 2
    if done is None:
        return 1
    print(f"{done} twins generated for family {family}")
    return 0


def _generate(
    manifest: dict[str, Any],
    cache: Path,
    family: str,
    provider: str,
    limit: int | None,
    timeout: int,
    budget: models.Budget,
    model: str | None,
) -> int | None:
    """The generate loop: the number of twins written, or None after a FAIL.

    A cached twin is skipped only when its binding matches the slot. A twin
    from another outline or prompt version is written again, and that call is
    reserved in the ledger like any other.
    """
    by_id = {d["id"]: d for d in manifest["documents"]}
    todo = [s for s in slots(manifest, family) if s["status"] == "pending"]
    done = 0
    for slot in todo[: limit or len(todo)]:
        target = cache / "twins" / f"{slot['id']}.txt"
        parent = by_id[slot["source"]["outline_of"]]
        parent_doc = parent_text(parent, cache)
        if bound(target, slot, parent_doc):
            continue
        outline = outline_text(parent, parent_doc)
        if lib.sha256_text(outline) != slot["source"]["outline_sha256"]:
            print(
                f"FAIL {slot['id']}: outline hash differs from the manifest",
                file=sys.stderr,
            )
            return None
        prompt = PROMPT.format(
            genre=parent["genre"], format=parent["format"], outline=outline
        )
        procs.require_noreap_wait()  # refuse before a reservation is written
        # Reserved on disk before the provider starts.
        output = budget.charged(
            functools.partial(run_provider, provider, prompt, timeout), model
        )
        result = classify(output, parent_doc)
        if result.fence is Fence.AMBIGUOUS:
            print(f"FAIL {slot['id']}: {AMBIGUOUS_MESSAGE}", file=sys.stderr)
            return None
        text = result.text
        if not text.strip():
            print(f"FAIL {slot['id']}: provider returned no text", file=sys.stderr)
            return None
        target.parent.mkdir(parents=True, exist_ok=True)
        binding_path(target).unlink(missing_ok=True)  # never a stale binding
        _replace_text(target, text)
        _replace_text(
            binding_path(target), json.dumps(binding(slot), sort_keys=True) + "\n"
        )
        done += 1
    return done


def _replace_text(path: Path, text: str) -> None:
    """Atomically replace `path` through a unique temp file in its directory.

    The temp file is removed when any step fails: write, close or replace.
    """
    temp: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            "w",
            encoding="utf-8",
            dir=path.parent,
            prefix=path.name + ".",
            suffix=".tmp",
            delete=False,
        ) as handle:
            temp = Path(handle.name)
            handle.write(text)
        os.replace(temp, path)
    except BaseException:
        if temp is not None:
            temp.unlink(missing_ok=True)
        raise


def cmd_unwrap(
    manifest: dict[str, Any], cache: Path, family: str | None = None
) -> int:
    """Rewrite each bound, UNWRAPPED twin of a pending slot without a provider call.

    Only a twin whose sidecar matches `binding(slot)` is touched. A BARE twin is
    left alone. An AMBIGUOUS twin is left alone too, with one FAIL line, and the
    exit code is 1 after the rest is repaired. The new bytes are those
    `generate` writes (`classify`), replaced atomically; the sidecar stays. No
    ledger, lock or manifest is opened. An unknown family exits 2 before any
    cache I/O. A legacy twin is judged as it reads on disk (see `classify`).
    """
    known = sorted({s["source"]["family"] for s in slots(manifest)})
    if family is not None and family not in known:
        print(
            f"evals.twins unwrap: unknown family {family!r}; "
            f"the manifest has {', '.join(known)}",
            file=sys.stderr,
        )
        return 2
    by_id = {d["id"]: d for d in manifest["documents"]}
    done = 0
    failed = 0
    for slot in slots(manifest, family):
        path = cache / "twins" / f"{slot['id']}.txt"
        if slot["status"] != "pending" or not binding_matches(path, slot):
            continue
        parent = parent_text(by_id[slot["source"]["outline_of"]], cache)
        result = classify(path.read_text(encoding="utf-8"), parent)
        if result.fence is Fence.AMBIGUOUS:
            print(f"FAIL {slot['id']}: {AMBIGUOUS_MESSAGE}", file=sys.stderr)
            failed += 1
        elif result.fence is Fence.UNWRAPPED:
            _replace_text(path, result.text)
            done += 1
    print(f"{done} twins unwrapped" + (f" for family {family}" if family else ""))
    return 1 if failed else 0


def cmd_record(
    manifest: dict[str, Any],
    cache: Path,
    model: str | None,
    today: str | None = None,
    out: Path = lib.MANIFEST_PATH,
) -> int:
    """Hash each bound cached twin into its pending slot.

    Refuses, and writes nothing, when a cached twin's binding does not match
    its slot's outline hash and the current prompt version, or when the twin
    sits inside a code fence (`classify`): wrapped once, or ambiguous.
    """
    by_id = {d["id"]: d for d in manifest["documents"]}
    stamp = today or datetime.now(UTC).date().isoformat()
    ready = []
    stale = False
    for slot in slots(manifest):
        path = cache / "twins" / f"{slot['id']}.txt"
        if slot["status"] != "pending" or not path.exists():
            continue
        parent = by_id[slot["source"]["outline_of"]]
        fence = twin_fence(path, slot, parent_text(parent, cache))
        if fence is Fence.BARE:
            ready.append((slot, path))
            continue
        stale = True
        if fence is Fence.UNWRAPPED:
            reason = (
                "the cached twin sits inside a code fence; "
                "run python -m evals.twins unwrap (no provider call)"
            )
        elif fence is Fence.EMPTY:
            reason = (
                "the cached twin is empty or whitespace only; "
                "delete it and run generate again"
            )
        elif fence is Fence.AMBIGUOUS:
            reason = (
                "the cached twin is wrapped in more than one code fence, or in an "
                "empty one; inspect the twin by hand"
            )
        else:
            reason = (
                "the cached twin is not bound to this outline and "
                f"prompt version {PROMPT_VERSION}; run generate again"
            )
        print(f"FAIL {slot['id']}: {reason}", file=sys.stderr)
    if stale:
        return 1
    recorded = 0
    for slot, path in ready:
        text = path.read_text(encoding="utf-8")
        slot["sha256"] = lib.sha256_text(text)
        slot["bytes"] = len(lib.normalise(text).encode())
        slot["words"] = len(text.split())
        slot["status"] = "generated"
        slot["date"] = stamp
        slot["source"]["prompt_version"] = PROMPT_VERSION
        if model:
            slot["source"]["model"] = model
        recorded += 1
    lib.dump_manifest(manifest, out)
    print(f"{recorded} twins recorded")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    parser.add_argument("action", choices=["outline", "generate", "record", "unwrap"])
    parser.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("SLOPVAC_EVALS_CACHE", lib.DEFAULT_CACHE)),
    )
    parser.add_argument("--family")
    parser.add_argument("--provider-cmd", help="command that reads a prompt on stdin")
    parser.add_argument("--model", help="model name to record in the manifest")
    parser.add_argument("--limit", type=int, help="generate at most this many slots")
    parser.add_argument(
        "--max-invocations",
        type=int,
        help="generate: hard cap on provider calls, counted in the family ledger across resumes",
    )
    parser.add_argument(
        "--timeout",
        type=int,
        default=procs.OUTER_TIMEOUT,
        help="seconds for one provider call; the default covers the opencode_model "
        "credential wait and its own call",
    )
    args = parser.parse_args(argv)
    manifest = lib.load_manifest()
    if args.action == "outline":
        return cmd_outline(manifest, args.cache)
    if args.action == "generate":
        if not (args.family and args.provider_cmd and args.max_invocations is not None):
            parser.error("generate needs --family, --provider-cmd and --max-invocations")
        return cmd_generate(
            manifest,
            args.cache,
            args.family,
            args.provider_cmd,
            args.limit,
            args.timeout,
            args.max_invocations,
            args.model,
        )
    if args.action == "unwrap":
        return cmd_unwrap(manifest, args.cache, args.family)
    return cmd_record(manifest, args.cache, args.model)


if __name__ == "__main__":
    raise SystemExit(main())
