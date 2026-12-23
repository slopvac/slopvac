"""A stand-in for ``sudo -n iptables|ip6tables -w ...`` that keeps an OUTPUT chain per tool.

It answers ``-C``, ``-I OUTPUT 1``, ``-D`` and ``-S`` the way iptables does, so the tests run
the real ``egress`` checks against a modelled policy. ``fail`` maps ``(tool, flag)`` to a
stderr text: that command then exits 4, like a failed iptables call. Any other argv goes to
``other``.
"""

from __future__ import annotations

import subprocess
from collections.abc import Callable

_ABSENT = "iptables: Bad rule (does a matching rule exist in that chain?).\n"


class FakeFirewall:
    def __init__(self, other: Callable[..., subprocess.CompletedProcess] | None = None) -> None:
        self.chains: dict[str, list[tuple[str, ...]]] = {"iptables": [], "ip6tables": []}
        self.fail: dict[tuple[str, str], str] = {}
        self.calls: list[list[str]] = []
        self.other = other

    def __call__(self, argv, **kwargs):
        argv = list(argv)
        if argv[:2] != ["sudo", "-n"] or argv[2] not in self.chains:
            if self.other is None:
                raise AssertionError(f"unexpected command {argv}")
            return self.other(argv, **kwargs)
        self.calls.append(argv)
        tool, flag, rest = argv[2], argv[4], argv[5:]
        if (tool, flag) in self.fail:
            return subprocess.CompletedProcess(argv, 4, "", self.fail[(tool, flag)])
        chain = self.chains[tool]
        if flag == "-S":
            out = "-P OUTPUT ACCEPT\n" + "".join(f"-A OUTPUT {' '.join(r)}\n" for r in chain)
            return subprocess.CompletedProcess(argv, 0, out, "")
        if flag == "-I":
            chain.insert(0, tuple(rest[2:]))
            return subprocess.CompletedProcess(argv, 0, "", "")
        spec = tuple(rest[1:])
        if spec not in chain:
            return subprocess.CompletedProcess(argv, 1, "", _ABSENT)
        if flag == "-D":
            chain.remove(spec)
        return subprocess.CompletedProcess(argv, 0, "", "")
