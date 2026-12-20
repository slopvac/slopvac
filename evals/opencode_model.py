"""Model command for `evals models`: one prompt on stdin, one answer on stdout.

    python -m evals.opencode_model --model amazon-bedrock/global.anthropic.claude-haiku-5-5 \
        --aws-profile <profile> --aws-region <region>

It runs `opencode run` in an empty temporary project with a bare agent that has
no tools and a one-line system prompt, so repository rules, plugins and tool
schemas do not change what the model answers.

Isolation is by construction, not by trust in the caller's environment:

- `HOME`, the XDG directories, `TMPDIR` and `PWD` all point inside the temporary
  project, which holds only the bare config. The user's `~/.config/opencode`,
  `~/.opencode`, plugins, rules and auth never load.
- The child gets an allow-listed environment. No `OPENCODE_*` or caller `XDG_*`
  variable reaches it.
- AWS credentials are resolved up front with `aws configure export-credentials`
  for the chosen profile and handed over as the three standard variables. The
  child has no AWS profile files to read. The adapter never prints a credential.
- `opencode` stays in the adapter's process group, so the harness's group kill
  reaches it. On its own timeout the adapter kills `opencode` and everything
  below it.

Token usage goes out on a side channel. stdout carries the answer and nothing
else. After the answer, the adapter writes one final stderr line, `slopvac-usage `
followed by a JSON object (see `procs.format_usage_line`). Its keys are `input`,
`output`, `reasoning`, `cache_read` and `cache_write`, each present only when
opencode reported it. The harness takes that line and drops it from error text.
opencode reports usage in each `step_finish` event of `--format json`, as
`part.tokens` = {input, output, reasoning, cache: {read, write}}; the adapter
sums the steps. With no `step_finish` tokens the line is left out.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from collections.abc import Callable, Mapping
from pathlib import Path
from typing import NamedTuple

from . import procs

AGENT = "evalbare"
# Variables copied from the caller. HOME is not among them.
ALLOWED_ENV = ("PATH", "USER", "LANG", "LC_ALL", "AWS_REGION", "AWS_DEFAULT_REGION")
# Used only to run `aws configure export-credentials`, never given to opencode.
CREDENTIAL_ENV = (
    "PATH",
    "HOME",
    "USER",
    "LANG",
    "LC_ALL",
    "AWS_CONFIG_FILE",
    "AWS_SHARED_CREDENTIALS_FILE",
    "AWS_PROFILE",
    "AWS_REGION",
    "AWS_DEFAULT_REGION",
)
CREDENTIAL_TIMEOUT = 60
MIN_LIFETIME = 600  # seconds a credential must still be valid when an attempt starts
CREDENTIAL_WAIT = 330  # longest wait for the CLI to hand out fresh credentials
CREDENTIAL_POLL = 20
# Pauses between tries when the credential process fails: 3 tries over ~90s.
# They draw on the same CREDENTIAL_WAIT deadline as the short-lifetime wait.
CREDENTIAL_RETRY_DELAYS = (30, 60)
CREDENTIAL_KEYS = {
    "AccessKeyId": "AWS_ACCESS_KEY_ID",
    "SecretAccessKey": "AWS_SECRET_ACCESS_KEY",
    "SessionToken": "AWS_SESSION_TOKEN",
}


class ModelCallError(Exception):
    def __init__(self, message: str, usage: dict[str, int] | None = None) -> None:
        super().__init__(message)
        self.usage = usage


class CredentialError(ModelCallError):
    """No usable credentials. The adapter exits with `procs.CREDENTIAL_EXIT`."""


class CredentialResolutionError(CredentialError):
    """The credential process failed; a later try may succeed."""


class MissingAwsConfig(ModelCallError):
    """A usage error: neither an AWS profile nor a region was given."""


def build_config(region: str | None) -> dict:
    config: dict = {
        "$schema": "https://opencode.ai/config.json",
        "agent": {
            AGENT: {
                "mode": "primary",
                "description": "Bare agent for model evals",
                "prompt": "Follow the user instruction exactly. Output only what is asked.",
                "tools": {"*": False},
            }
        },
    }
    if region:
        config["provider"] = {"amazon-bedrock": {"options": {"region": region}}}
    return config


def isolated_env(
    tmp: Path,
    parent: Mapping[str, str],
    region: str | None,
    credentials: Mapping[str, str] | None = None,
) -> dict[str, str]:
    """The only environment the child sees. Its HOME is an empty directory."""
    env = {k: parent[k] for k in ALLOWED_ENV if k in parent}
    if region:
        env["AWS_REGION"] = region
    env.update(credentials or {})
    home = tmp / "home"
    env.update(
        HOME=str(home),
        PWD=str(tmp),
        TMPDIR=str(tmp),
        XDG_CONFIG_HOME=str(tmp / "xdg-config"),
        XDG_DATA_HOME=str(tmp / "xdg-data"),
        XDG_STATE_HOME=str(tmp / "xdg-state"),
        XDG_CACHE_HOME=str(tmp / "xdg-cache"),
    )
    return env


def export_credentials(
    profile: str, parent: Mapping[str, str]
) -> tuple[dict[str, str], dt.datetime | None]:
    """Resolve an AWS profile to the three credential variables and their expiry.

    The helper stays in the caller's process group (`own_group=False`), so the
    harness's group kill reaches it when a run is cancelled. Nothing is printed.
    """
    env = {k: parent[k] for k in CREDENTIAL_ENV if k in parent}
    try:
        proc = procs.run_group(
            [
                "aws",
                "configure",
                "export-credentials",
                "--profile",
                profile,
                "--format",
                "process",
            ],
            timeout=CREDENTIAL_TIMEOUT,
            env=env,
            own_group=False,
        )
    except FileNotFoundError:
        raise CredentialError("the aws CLI is required to resolve credentials") from None
    except subprocess.TimeoutExpired:
        raise CredentialResolutionError(
            f"resolving credentials for profile {profile!r} ran past {CREDENTIAL_TIMEOUT} s"
        ) from None
    except UnicodeDecodeError:
        raise CredentialResolutionError(
            f"could not resolve credentials for profile {profile!r}"
        ) from None
    try:
        data = json.loads(proc.stdout)
    except json.JSONDecodeError:
        data = {}
    if proc.returncode != 0 or "AccessKeyId" not in data:
        raise CredentialResolutionError(
            f"could not resolve credentials for profile {profile!r}"
        )
    expiry = None
    if data.get("Expiration"):
        expiry = dt.datetime.fromisoformat(str(data["Expiration"]))
    return (
        {
            env_name: data[key]
            for key, env_name in CREDENTIAL_KEYS.items()
            if key in data
        },
        expiry,
    )


def fresh_credentials(
    profile: str,
    parent: Mapping[str, str],
    now: Callable[[], dt.datetime] = lambda: dt.datetime.now(dt.UTC),
    sleep: Callable[[float], None] = time.sleep,
    clock: Callable[[], float] = time.monotonic,
) -> dict[str, str]:
    """Credentials with at least MIN_LIFETIME seconds left.

    The AWS CLI serves cached credentials until shortly before they expire and
    only then fetches new ones. When the cached ones are short-lived, wait inside
    this one attempt and export again, instead of failing and burning a retry.
    The wait is measured on a monotonic clock and bounded, so the attempt still
    ends before the harness timeout.

    A failing credential process is tried again after each pause in
    CREDENTIAL_RETRY_DELAYS, within the same deadline, before the failure is raised.
    A pause that would not end before the deadline is not taken. A timed-out
    export counts as a failing one.
    """
    deadline = clock() + CREDENTIAL_WAIT
    retries = list(CREDENTIAL_RETRY_DELAYS)
    while True:
        try:
            credentials, expiry = export_credentials(profile, parent)
        except CredentialResolutionError:
            # Pause the full delay or give up: a shortened pause would retry
            # before the credential source had time to recover.
            if not retries or deadline - clock() <= retries[0]:
                raise
            sleep(retries.pop(0))
            if deadline - clock() <= 0:
                raise
            continue
        if expiry is None or (expiry - now()).total_seconds() >= MIN_LIFETIME:
            return credentials
        remaining = deadline - clock()
        if remaining <= 0:
            raise CredentialError(
                f"credentials for profile {profile!r} expire in under "
                f"{MIN_LIFETIME // 60} minutes after waiting {CREDENTIAL_WAIT}s for fresh ones"
            )
        sleep(min(CREDENTIAL_POLL, remaining))


def parse_events(stdout: str, *, redacted: bool = True) -> str:
    """Join the text parts of an `opencode run --format json` stream.

    The text is redacted unless `redacted` is false, which only the private channel
    to the scorer uses (see `procs.ORIGINAL_FD_ENV`).
    """
    parts: list[str] = []
    for line in stdout.splitlines():
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if event.get("type") == "error":
            message = (event.get("error") or {}).get("message", "unknown error")
            raise ModelCallError(procs.redact(str(message))[:300])
        if event.get("type") == "text":
            parts.append(event["part"].get("text", ""))
    text = "".join(parts)
    return procs.redact_credentials(text) if redacted else text


class Answer(NamedTuple):
    text: str
    usage: dict[str, int] | None


def parse_usage(stdout: str) -> dict[str, int] | None:
    """Sum the tokens of every `step_finish` event, keeping the fields that exist."""
    total: dict[str, int] = {}
    for line in stdout.splitlines():
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if not isinstance(event, dict) or event.get("type") != "step_finish":
            continue
        part = event.get("part")
        tokens = part.get("tokens") if isinstance(part, dict) else None
        if not isinstance(tokens, dict):
            continue
        cache = tokens.get("cache")
        cache = cache if isinstance(cache, dict) else {}
        fields = {
            "input": tokens.get("input"),
            "output": tokens.get("output"),
            "reasoning": tokens.get("reasoning"),
            "cache_read": cache.get("read"),
            "cache_write": cache.get("write"),
        }
        for key, value in fields.items():
            if isinstance(value, int) and not isinstance(value, bool) and value >= 0:
                total[key] = total.get(key, 0) + value
    return total or None


def call(
    model: str, prompt: str, timeout: int = procs.ADAPTER_TIMEOUT, **kwargs
) -> str:
    """Ask `model` once and return the answer text. See `run` for the arguments."""
    return run(model, prompt, timeout, **kwargs).text


def run(
    model: str,
    prompt: str,
    timeout: int = procs.ADAPTER_TIMEOUT,
    *,
    region: str | None = None,
    profile: str | None = None,
    parent_env: Mapping[str, str] | None = None,
    keep: Path | None = None,
    credentials: Mapping[str, str] | None = None,
    redacted: bool = True,
) -> Answer:
    """Ask `model` once. `keep` names a directory to copy the temp project into, for audits.

    `redacted=False` returns the answer as the model wrote it, for `main` to pass to
    the scorer over `procs.ORIGINAL_FD_ENV`; nothing else should ask for it.
    """
    parent = os.environ if parent_env is None else parent_env
    region = region or parent.get("AWS_REGION") or parent.get("AWS_DEFAULT_REGION")
    profile = profile or parent.get("AWS_PROFILE")
    if credentials is None and not profile and not region:
        raise MissingAwsConfig(
            "no AWS profile and no AWS region resolved; pass --aws-profile and "
            "--aws-region, or set AWS_PROFILE and AWS_REGION"
        )
    if credentials is None and profile:
        credentials = fresh_credentials(profile, parent)
    with tempfile.TemporaryDirectory(prefix="slopvac-model-eval-") as raw:
        tmp = Path(raw).resolve()
        (tmp / "home").mkdir()
        (tmp / "opencode.json").write_text(
            json.dumps(build_config(region)), encoding="utf-8"
        )
        try:
            proc = procs.run_group(
                [
                    "opencode",
                    "run",
                    "-m",
                    model,
                    "--agent",
                    AGENT,
                    "--archived",
                    "--format",
                    "json",
                ],
                input=prompt,
                timeout=timeout,
                cwd=tmp,
                env=isolated_env(tmp, parent, region, credentials),
                own_group=False,
            )
        except UnicodeDecodeError:
            raise ModelCallError("opencode output was not valid UTF-8", None) from None
        finally:
            if keep:
                shutil.copytree(
                    tmp, keep, dirs_exist_ok=True, ignore_dangling_symlinks=True
                )
    # Tokens were spent whether or not the call worked, so read them first.
    usage = parse_usage(proc.stdout)
    try:
        answer = parse_events(proc.stdout, redacted=redacted)
    except ModelCallError as exc:
        exc.usage = usage
        raise
    if proc.returncode != 0 or not answer:
        raise ModelCallError(f"opencode exited {proc.returncode} with no answer", usage)
    return Answer(answer, usage)


def send_original(text: str) -> None:
    """Write `text` to the pipe the harness named in `procs.ORIGINAL_FD_ENV`, if any.

    The variable holds a descriptor number that only `procs.run_group` sets. Without
    it, or with a descriptor that is not open for writing, nothing is sent and the
    harness scores stdout instead.
    """
    fd = os.environ.pop(procs.ORIGINAL_FD_ENV, "")
    if not fd.isdigit():
        return
    try:
        with open(int(fd), "w", encoding="utf-8") as pipe:
            pipe.write(text)
    except OSError:
        pass


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--model", required=True, help="provider/model as `opencode models` lists it"
    )
    parser.add_argument("--timeout", type=int, default=procs.ADAPTER_TIMEOUT)
    parser.add_argument("--aws-region")
    parser.add_argument("--aws-profile")
    parser.add_argument(
        "--keep-dir", type=Path, help="copy the temp project here for an audit"
    )
    args = parser.parse_args(argv)
    if args.timeout >= procs.OUTER_TIMEOUT:
        parser.error(
            f"--timeout must be below the harness timeout of {procs.OUTER_TIMEOUT}s"
        )
    try:
        answer = run(
            args.model,
            sys.stdin.read(),
            args.timeout,
            region=args.aws_region,
            profile=args.aws_profile,
            keep=args.keep_dir,
            redacted=False,
        )
        # Only the redacted copy goes to stdout. The harness scores the original,
        # which it reads from a pipe it opened for this run (see `send_original`).
        send_original(answer.text)
        sys.stdout.write(procs.redact_credentials(answer.text))
        sys.stdout.flush()
        if answer.usage:
            print(procs.format_usage_line(answer.usage), file=sys.stderr)
    except MissingAwsConfig as exc:
        print(f"opencode_model: {exc}", file=sys.stderr)
        return 2
    except (ModelCallError, subprocess.TimeoutExpired) as exc:
        message = procs.one_line(procs.redact(str(exc)))
        print(f"opencode_model: {message}", file=sys.stderr)
        if usage := getattr(exc, "usage", None):
            print(procs.format_usage_line(usage), file=sys.stderr)
        return procs.CREDENTIAL_EXIT if isinstance(exc, CredentialError) else 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
