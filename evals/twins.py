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
   `generated`. `generate` unwraps an output that arrives inside one code
   fence, and a cached twin in that state counts as stale. `unwrap` repairs
   such cached twins without a provider call. Each twin has a `.binding.json`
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
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

from . import corpuslib as lib
from . import models, procs
from .textops import outline_for

PROMPT_VERSION = "1"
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
    done = subprocess.run(
        shlex.split(command),
        input=prompt,
        capture_output=True,
        text=True,
        timeout=timeout,
        check=False,
    )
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


def unwrap_fence(output: str, parent: str) -> str:
    """Strip the code fences that wrap a whole provider output.

    Some models return the document inside a single ```markdown fence, which
    the runner would lint as one code block. `_fenced_inner` states the fence
    rules. The rule here is a fixpoint: unless the parent is itself wrapped
    whole (then a fence is part of the document and the output is untouched),
    a twin is never one code block, so whole-document fences are stripped
    repeatedly until the text is not wrapped whole. A four-backtick wrapper
    around a whole three-backtick block therefore ends as the bare inner text.
    The result is a fixed point: `unwrap_fence` is idempotent, and `bound`
    accepts exactly the texts it leaves unchanged.
    """
    if _fenced_inner(parent) is not None:
        return output
    text = lib.normalise(output)
    inner = _fenced_inner(text)
    if inner is None:
        return output
    while (deeper := _fenced_inner(inner)) is not None:
        inner = deeper
    return inner


def twin_bytes(output: str, parent: str) -> str:
    """The file text for a provider output: unwrapped, normalised, one final newline.

    A wrapped output keeps its inner lines as they are; any other output loses
    only its surrounding whitespace.
    """
    text = lib.normalise(output)
    unwrapped = unwrap_fence(text, parent)
    return (text.strip() if unwrapped == text else unwrapped) + "\n"


def binding_matches(twin: Path, slot: dict[str, Any]) -> bool:
    """Whether the twin has a sidecar that matches the slot's outline and prompt."""
    sidecar = binding_path(twin)
    if not (twin.is_file() and sidecar.is_file()):
        return False
    try:
        return json.loads(sidecar.read_text("utf-8")) == binding(slot)
    except json.JSONDecodeError:
        return False


def bound(twin: Path, slot: dict[str, Any], parent: str) -> bool:
    """Whether a cached twin was written from the slot's outline and this prompt.

    A twin that `unwrap_fence` would change is not bound: it predates the unwrap.
    """
    if not binding_matches(twin, slot):
        return False
    text = twin.read_text(encoding="utf-8")
    return unwrap_fence(text, parent) == text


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
    refuses to start when twins exist without their ledger. An unknown family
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
    except models.ModelEvalError as exc:
        print(f"evals.twins generate: {exc}", file=sys.stderr)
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
        # Reserved on disk before the provider starts.
        output = budget.charged(
            functools.partial(run_provider, provider, prompt, timeout), model
        )
        text = twin_bytes(output, parent_doc)
        if not text.strip():
            print(f"FAIL {slot['id']}: provider returned no text", file=sys.stderr)
            return None
        target.parent.mkdir(parents=True, exist_ok=True)
        binding_path(target).unlink(missing_ok=True)  # never a stale binding
        target.write_text(text, encoding="utf-8")
        binding_path(target).write_text(
            json.dumps(binding(slot), sort_keys=True) + "\n", encoding="utf-8"
        )
        done += 1
    return done


def _replace_text(path: Path, text: str) -> None:
    """Atomically replace `path` through a unique temp file in its directory."""
    with tempfile.NamedTemporaryFile(
        "w", encoding="utf-8", dir=path.parent, prefix=path.name + ".",
        suffix=".tmp", delete=False,
    ) as handle:
        temp = Path(handle.name)
        try:
            handle.write(text)
        except BaseException:
            temp.unlink(missing_ok=True)
            raise
    try:
        os.replace(temp, path)
    except BaseException:
        temp.unlink(missing_ok=True)
        raise


def cmd_unwrap(
    manifest: dict[str, Any], cache: Path, family: str | None = None
) -> int:
    """Rewrite each bound, fenced twin of a pending slot without a provider call.

    Only a twin whose sidecar matches `binding(slot)` is touched, and only when
    `unwrap_fence` would change it. The new bytes are those `generate` writes
    (`twin_bytes`), replaced atomically; the sidecar stays. No ledger, lock or
    manifest is opened. An unknown family exits 2 before any cache I/O.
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
    for slot in slots(manifest, family):
        path = cache / "twins" / f"{slot['id']}.txt"
        if slot["status"] != "pending" or not binding_matches(path, slot):
            continue
        parent = parent_text(by_id[slot["source"]["outline_of"]], cache)
        text = path.read_text(encoding="utf-8")
        if unwrap_fence(text, parent) == text:
            continue
        _replace_text(path, twin_bytes(text, parent))
        done += 1
    print(f"{done} twins unwrapped" + (f" for family {family}" if family else ""))
    return 0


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
    sits inside one code fence (`unwrap_fence`).
    """
    by_id = {d["id"]: d for d in manifest["documents"]}
    stamp = today or datetime.now(UTC).date().isoformat()
    ready = []
    stale = []
    for slot in slots(manifest):
        path = cache / "twins" / f"{slot['id']}.txt"
        if slot["status"] != "pending" or not path.exists():
            continue
        parent = by_id[slot["source"]["outline_of"]]
        is_bound = bound(path, slot, parent_text(parent, cache))
        (ready if is_bound else stale).append((slot, path))
    for slot, path in stale:
        if binding_matches(path, slot):
            print(
                f"FAIL {slot['id']}: the cached twin sits inside a code fence; "
                "run python -m evals.twins unwrap (no provider call)",
                file=sys.stderr,
            )
            continue
        print(
            f"FAIL {slot['id']}: the cached twin is not bound to this outline and "
            f"prompt version {PROMPT_VERSION}; run generate again",
            file=sys.stderr,
        )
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
    parser.add_argument("--timeout", type=int, default=300)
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
