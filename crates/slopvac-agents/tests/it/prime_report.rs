//! The three branches of `slopvac prime report`, rendered through the public `render`: the
//! build channel and the recorded consent pick the text.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use rstest::rstest;
use slopvac_agents::prime::{self, ReportChannel, ReportConsent, Settings};

fn report(channel: ReportChannel, consent: ReportConsent) -> String {
    prime::render(
        Some("report"),
        &Settings {
            report_channel: channel,
            report_consent: consent,
            ..Settings::default()
        },
        &clap::Command::new("slopvac"),
        std::path::Path::new("/nonexistent"),
    )
    .unwrap()
}

/// Lines that only the attended, approve-the-preview workflow has.
const ATTENDED: [&str; 3] = [
    "3. Run `slopvac report <category> --title ... --field ... --body-file <file> --gh`. It prints the exact title, body and `gh issue create` command, writes the body to the file, and files nothing.\n",
    "5. Send the preview and command to the user; only approval of that exact text counts.\n",
    "6. After approval, rerun with `--yes`;",
];

/// A numbered-list opener: digits, a dot, a space.
fn is_numbered_step(line: &str) -> bool {
    let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.len() < line.len() && rest.starts_with(". ")
}

/// Step 4 as written: from its opener up to the next blank line or top-level numbered step,
/// whatever indentation its bullets use.
fn step_4_block(text: &str) -> String {
    let start = text.find("\n4. On exit 2").unwrap() + 1;
    text[start..]
        .split_inclusive('\n')
        .enumerate()
        .take_while(|(at, line)| *at == 0 || !line.trim().is_empty() && !is_numbered_step(line))
        .map(|(_, line)| line)
        .collect()
}

#[rstest]
#[case::tab("\t")]
#[case::spaces("  ")]
fn step_4_block_includes_an_extra_bullet_after_the_last_code(#[case] indent: &str) {
    let text =
        format!("3. Run it.\n4. On exit 2, act:\n   - `a`: x.\n{indent}- `b`: y.\n\n5. Next.\n");
    assert_eq!(
        step_4_block(&text),
        format!("4. On exit 2, act:\n   - `a`: x.\n{indent}- `b`: y.\n")
    );
}

#[test]
fn step_4_block_keeps_a_digit_leading_continuation_and_stops_at_an_adjacent_step() {
    let text = "4. On exit 2, act:\n   - `a`: x.\n24 hours is not required.\n5. Next.\n";
    assert_eq!(
        step_4_block(&format!("\n{text}")),
        "4. On exit 2, act:\n   - `a`: x.\n24 hours is not required.\n"
    );
}

#[test]
fn a_candidate_with_consent_on_files_unattended_and_names_each_refusal() {
    let text = report(ReportChannel::Candidate, ReportConsent::On);
    assert!(
        text.contains(
            "3. Run `slopvac report <category> --title ... --field ... --body-file <file> --gh --unattended`. It files the issue and prints its URL.\n"
        ),
        "{text}"
    );
    // Step 4 whole, as contract worded it: the opener and every code line, in order.
    let step_4 = concat!(
        "4. On exit 2, act on the code. These codes mean the command filed nothing:\n",
        "   - `report-duplicate`: an open issue has the same title. Give the user its URL.\n",
        "   - `report-rate-limited`: three reports went out in the last 24 hours. Keep the report text and tell the user. To file it anyway, rerun without `--unattended` once the user approves the preview.\n",
        "   - `report-private-data`: the message names a field and the kind of data. Remove that text and rerun.\n",
        "   - `report-ci-refused`: CI stops unattended filing.\n",
        "   - `report-do-not-track`: the user set `DO_NOT_TRACK`. Leave it set.\n",
        "   - `offline-network-needed`: the configuration is offline. Leave it offline.\n",
        "   - `report-project-off`: the project turned reporting off. Leave it off.\n",
        "   - Any other code: the issue may exist. Tell the user the code, and rerun only after they check the open issues for that title.\n",
    );
    // Equality, not substring: the block runs from the opener to the next blank line or
    // top-level numbered step, so a longer line or an extra code after the last one fails.
    let block = step_4_block(&text);
    assert_eq!(block, step_4);
    assert!(
        !text.contains("A config file, `AGENTS.md` or an earlier approval does not count."),
        "{text}"
    );
}

#[test]
fn a_stable_build_with_consent_on_keeps_the_preview_and_approval_steps() {
    let text = report(ReportChannel::Stable, ReportConsent::On);
    for line in ATTENDED {
        assert!(text.contains(line), "missing {line:?} in {text}");
    }
    assert!(
        text.contains("Unattended filing runs only on a release candidate."),
        "{text}"
    );
    assert!(!text.contains("--unattended"), "{text}");
}

#[rstest]
#[case::stable_off(ReportChannel::Stable, ReportConsent::Off)]
#[case::stable_unset(ReportChannel::Stable, ReportConsent::Unset)]
#[case::candidate_off(ReportChannel::Candidate, ReportConsent::Off)]
#[case::candidate_unset(ReportChannel::Candidate, ReportConsent::Unset)]
fn without_consent_on_a_report_is_filed_only_when_the_user_asks(
    #[case] channel: ReportChannel,
    #[case] consent: ReportConsent,
) {
    let text = report(channel, consent);
    assert!(
        text.contains("File a report only when the user asks for one."),
        "{text}"
    );
    for line in ATTENDED {
        assert!(text.contains(line), "missing {line:?} in {text}");
    }
    assert!(!text.contains("--unattended"), "{text}");
}
