"""The egress deny that a docs scenario running a code plugin needs: install, verify, remove.

A scenario that runs a code plugin cannot use a network namespace (bead slopvac-8l4.23.201),
so it runs as the runner user behind iptables and ip6tables OUTPUT rules scoped to that UID:
replies on connections that already exist pass, loopback passes, and every other packet the
user starts is rejected. Each rule carries the comment ``TAG``, so removal touches only these
rules. ``verify`` is the authorization: ``scenarios.require_egress_deny`` launches a plugin only
after it finds every rule, in order, at the head of OUTPUT in both tables. The TCP and DNS
``probe`` only corroborates the policy; it never authorizes a launch.

Usage (``docs-site.yml``)::

    python3 scripts/docs/egress.py probe --expect open
    python3 scripts/docs/egress.py install
    python3 scripts/docs/egress.py probe --expect closed
    python3 scripts/docs/egress.py remove
"""

from __future__ import annotations

import argparse
import os
import shutil
import socket
import subprocess
import sys

TAG = "slopvac-docs-egress"
TOOLS = ("iptables", "ip6tables")
_SBIN = "/usr/sbin:/sbin"
# iptables -C exits 1 with this message when no rule matches; any other failure is an error.
_ABSENT = "does a matching rule exist"
_MAX_DELETES = 16  # copies of one rule that a repeated or partial setup could leave behind
_TCP_PROBES = (("1.1.1.1", 443), ("2606:4700:4700::1111", 443))
_DNS_PROBE = ("1.1.1.1", 53)


class EgressError(Exception):
    """The policy is missing, incomplete, or a firewall command failed."""


def rules(uid: int) -> list[list[str]]:
    """The rule specs, in the order they must hold at the head of OUTPUT."""
    owner = ["-m", "owner", "--uid-owner", str(uid)]
    tag = ["-m", "comment", "--comment", TAG]
    return [
        ["-m", "conntrack", "--ctstate", "ESTABLISHED,RELATED", *owner, *tag, "-j", "ACCEPT"],
        ["-o", "lo", *owner, *tag, "-j", "ACCEPT"],
        ["!", "-o", "lo", *owner, *tag, "-j", "REJECT"],
    ]


def _run(tool: str, *args: str) -> subprocess.CompletedProcess[str]:
    path = os.environ.get("PATH", "") + ":" + _SBIN
    if shutil.which(tool, path=path) is None:
        raise EgressError(f"{tool} is not installed, so the egress deny cannot be checked")
    return subprocess.run(
        ["sudo", "-n", tool, "-w", *args], capture_output=True, text=True, check=False
    )


def _present(tool: str, spec: list[str]) -> bool:
    done = _run(tool, "-C", "OUTPUT", *spec)
    if done.returncode == 0:
        return True
    if done.returncode == 1 and _ABSENT in done.stderr:
        return False
    raise EgressError(f"{tool} -C failed (exit {done.returncode}): {done.stderr.strip()}")


def _tagged_head(tool: str) -> list[bool]:
    """For each rule of OUTPUT in order, whether it carries ``TAG``."""
    done = _run(tool, "-S", "OUTPUT")
    if done.returncode != 0:
        raise EgressError(f"{tool} -S failed (exit {done.returncode}): {done.stderr.strip()}")
    return [TAG in line for line in done.stdout.splitlines() if line.startswith("-A OUTPUT")]


def verify(uid: int) -> None:
    """Raise unless every rule exists in both tables and the tagged rules head OUTPUT."""
    problems = []
    for tool in TOOLS:
        specs = rules(uid)
        missing = [" ".join(s) for s in specs if not _present(tool, s)]
        if missing:
            problems.append(f"{tool}: missing {'; '.join(missing)}")
        elif _tagged_head(tool)[: len(specs)] != [True] * len(specs):
            problems.append(f"{tool}: the {TAG} rules are not the first rules of OUTPUT")
    if problems:
        raise EgressError("the egress deny is not in place: " + " | ".join(problems))


def install(uid: int) -> None:
    for tool in TOOLS:
        for spec in reversed(rules(uid)):
            done = _run(tool, "-I", "OUTPUT", "1", *spec)
            if done.returncode != 0:
                raise EgressError(
                    f"{tool} -I failed (exit {done.returncode}): {done.stderr.strip()}"
                )
    verify(uid)


def remove(uid: int) -> None:
    """Delete every tagged rule; an absent rule is fine, a failed deletion is an error.

    Runs after a partial or failed setup too, and checks that no tagged rule is left.
    """
    problems = []
    for tool in TOOLS:
        try:
            for spec in rules(uid):
                for _ in range(_MAX_DELETES):
                    if not _present(tool, spec):
                        break
                    done = _run(tool, "-D", "OUTPUT", *spec)
                    if done.returncode != 0:
                        raise EgressError(
                            f"{tool} -D failed (exit {done.returncode}): {done.stderr.strip()}"
                        )
            if any(_tagged_head(tool)):
                problems.append(f"{tool}: a {TAG} rule is still in OUTPUT")
        except EgressError as err:
            problems.append(str(err))
    if problems:
        raise EgressError(" | ".join(problems))


def _tcp_open(address: tuple[str, int]) -> bool:
    try:
        socket.create_connection(address, timeout=3).close()
    except OSError:
        return False
    return True


def _dns_open(address: tuple[str, int] = _DNS_PROBE) -> bool:
    """Whether a UDP DNS query for ``example.com`` to an external resolver gets a reply."""
    query = bytes.fromhex("1a2b01000001000000000000076578616d706c6503636f6d0000010001")
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.settimeout(3)
            sock.connect(address)
            sock.send(query)
            return sock.recv(512)[:2] == query[:2]
    except OSError:
        return False


def external_open() -> list[str]:
    """The external probes that got through: TCP over IPv4 and IPv6, and DNS over UDP."""
    opened = [f"tcp {host} {port}" for host, port in _TCP_PROBES if _tcp_open((host, port))]
    if _dns_open():
        opened.append(f"dns {_DNS_PROBE[0]}")
    return opened


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Install, verify or remove the docs egress deny.")
    parser.add_argument("action", choices=["install", "verify", "remove", "probe"])
    parser.add_argument("--uid", type=int, default=os.getuid())
    parser.add_argument("--expect", choices=["open", "closed"], help="probe: the outcome")
    args = parser.parse_args(argv)
    if args.action == "probe":
        opened = external_open()
        print("external probes that got through:", ", ".join(opened) or "none")
        # Before the deny, IPv4 TCP must get through, or a closed result later proves nothing;
        # DNS and IPv6 may be blocked upstream. After it, no probe may get through.
        if args.expect == "open" and "tcp 1.1.1.1 443" not in opened:
            print("::error::the probes cannot reach the network, so they corroborate nothing")
            return 1
        if args.expect == "closed" and opened:
            print("::error::an external probe got through the egress deny")
            return 1
        return 0
    try:
        {"install": install, "verify": verify, "remove": remove}[args.action](args.uid)
    except EgressError as err:
        print(f"::error::{err}")
        return 1
    print(f"egress deny {args.action}: done for uid {args.uid}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
