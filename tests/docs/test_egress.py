"""The egress deny's install, verify and remove logic against a modelled iptables.

The real commands were also run once against iptables and ip6tables, in a scratch network
namespace and for user ``nobody`` on the host (PR #1657). CI runs them for real in the
docs-site job, where every failure fails the job.
"""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts" / "docs"))

import egress
from fake_firewall import FakeFirewall

UID = 1001


@pytest.fixture
def firewall(monkeypatch: pytest.MonkeyPatch) -> FakeFirewall:
    fake = FakeFirewall()
    monkeypatch.setattr(egress.subprocess, "run", fake)
    monkeypatch.setattr(egress.shutil, "which", lambda tool, path=None: f"/usr/sbin/{tool}")
    return fake


def _tagged(firewall: FakeFirewall, tool: str) -> int:
    return sum(egress.TAG in " ".join(r) for r in firewall.chains[tool])


def test_install_puts_the_tagged_rules_at_the_head_of_both_chains(firewall: FakeFirewall) -> None:
    firewall.chains["iptables"].append(("-j", "ACCEPT"))
    egress.install(UID)
    for tool in egress.TOOLS:
        assert firewall.chains[tool][:3] == [tuple(r) for r in egress.rules(UID)]
    egress.verify(UID)


def test_verify_refuses_a_rule_that_another_rule_precedes(firewall: FakeFirewall) -> None:
    egress.install(UID)
    firewall.chains["iptables"].insert(0, ("-j", "ACCEPT"))
    with pytest.raises(egress.EgressError, match="iptables: the .* rules are not the first"):
        egress.verify(UID)


def test_verify_refuses_a_missing_loopback_rule(firewall: FakeFirewall) -> None:
    egress.install(UID)
    firewall.chains["ip6tables"].remove(tuple(egress.rules(UID)[1]))
    with pytest.raises(egress.EgressError, match="ip6tables: missing -o lo"):
        egress.verify(UID)


def test_a_check_that_errors_is_not_read_as_an_absent_rule(firewall: FakeFirewall) -> None:
    firewall.fail[("iptables", "-C")] = "iptables: Permission denied\n"
    with pytest.raises(egress.EgressError, match="-C failed"):
        egress.verify(UID)


def test_a_missing_firewall_tool_is_an_error(
    firewall: FakeFirewall, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(egress.shutil, "which", lambda tool, path=None: None)
    with pytest.raises(egress.EgressError, match="iptables is not installed"):
        egress.verify(UID)


def test_remove_with_no_rules_succeeds(firewall: FakeFirewall) -> None:
    egress.remove(UID)
    assert not any(c[4] == "-D" for c in firewall.calls)


def test_remove_after_a_partial_setup_deletes_what_is_there(firewall: FakeFirewall) -> None:
    firewall.chains["iptables"] = [tuple(egress.rules(UID)[2])] * 2
    egress.remove(UID)
    assert (_tagged(firewall, "iptables"), _tagged(firewall, "ip6tables")) == (0, 0)


def test_a_failed_deletion_fails_and_still_cleans_the_other_table(firewall: FakeFirewall) -> None:
    egress.install(UID)
    firewall.fail[("iptables", "-D")] = "iptables: Resource temporarily unavailable\n"
    with pytest.raises(egress.EgressError, match="iptables -D failed"):
        egress.remove(UID)
    assert _tagged(firewall, "iptables") == 3
    assert _tagged(firewall, "ip6tables") == 0


def test_a_leftover_tagged_rule_fails_the_removal(firewall: FakeFirewall) -> None:
    firewall.chains["ip6tables"].append(("-m", "comment", "--comment", egress.TAG, "-j", "DROP"))
    with pytest.raises(egress.EgressError, match="ip6tables: a .* rule is still in OUTPUT"):
        egress.remove(UID)


def test_the_cli_reports_a_failure_with_exit_1(
    firewall: FakeFirewall, capsys: pytest.CaptureFixture[str]
) -> None:
    assert egress.main(["verify", "--uid", str(UID)]) == 1
    assert capsys.readouterr().out.startswith("::error::the egress deny is not in place")


@pytest.mark.parametrize(
    ("expect", "opened", "code"),
    [("open", ["tcp 1.1.1.1 443"], 0), ("open", [], 1),
     ("closed", [], 0), ("closed", ["dns 1.1.1.1"], 1)],
)
def test_the_probe_corroborates_in_both_directions(
    expect: str, opened: list[str], code: int, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(egress, "external_open", lambda: opened)
    assert egress.main(["probe", "--expect", expect]) == code
