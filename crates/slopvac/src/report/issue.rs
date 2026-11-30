//! Validate `--field` answers and build the issue.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use super::messages::{ReportError, ReportPhrase, ReportText, phrase, say};
use super::scrub::Scrubber;
use super::{Category, Field, Kind, REPOSITORY};
use crate::errors::CliError;

/// Largest sample `--include-text` reads.
pub const MAX_SAMPLE_BYTES: u64 = 256 * 1024;
/// Longest summary `--title` takes. GitHub caps a whole title at 256 characters.
pub const MAX_TITLE_CHARS: usize = 200;
/// The field that holds document text.
const TEXT_FIELD: &str = "input";

/// Read the document sample for `--include-text`.
///
/// The file must be a regular file of valid UTF-8 within [`MAX_SAMPLE_BYTES`]. The error does not
/// name the path.
pub fn read_sample(path: &Path) -> Result<String, CliError> {
    let fail = |why: ReportPhrase| {
        CliError::from(ReportError::SampleUnreadable {
            reason: phrase(why),
        })
    };
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A FIFO with no writer would block an ordinary open.
        opts.custom_flags(i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).unwrap_or_default());
    }
    let file = opts
        .open(path)
        .map_err(|_| fail(ReportPhrase::SampleOpen))?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(fail(ReportPhrase::SampleNotRegular));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SAMPLE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| fail(ReportPhrase::SampleRead))?;
    if bytes.len() as u64 > MAX_SAMPLE_BYTES {
        return Err(fail(ReportPhrase::SampleTooLarge));
    }
    String::from_utf8(bytes).map_err(|_| fail(ReportPhrase::SampleNotUtf8))
}

/// A checked and cleaned report, ready to preview.
#[derive(Debug, Clone)]
pub struct Report {
    /// The full title: prefix plus summary.
    pub title: String,
    /// The issue body in GitHub's form layout.
    pub body: String,
    /// The cleaned answers by field id, for the prefilled URL.
    pub answers: BTreeMap<&'static str, Vec<String>>,
    /// Warnings about text that may hold a credential or private data.
    pub warnings: Vec<String>,
    /// Each finding behind the warnings as a kind and a field id, never the text.
    pub hits: Vec<String>,
}

impl Report {
    /// The text printed before anything is sent.
    #[must_use]
    pub fn preview(&self) -> String {
        let heading = say(&ReportText::Preview {
            repository: REPOSITORY.to_owned(),
        });
        format!("{heading} {}\n\n{}\n", self.title, self.body)
    }
}

fn error(detail: impl Into<String>) -> CliError {
    ReportError::Invalid {
        detail: detail.into(),
    }
    .into()
}

fn refuse(phrase_id: ReportPhrase) -> CliError {
    error(phrase(phrase_id))
}

fn refuse_text(text: &ReportText) -> CliError {
    error(say(text))
}

/// Collects the warnings for text that looks like a credential or private data. The scrub is a
/// best-effort layer, so a warning asks the reader to look before posting; it never stops the run
/// and never quotes the text.
#[derive(Debug, Default)]
struct Warnings {
    texts: Vec<String>,
    hits: Vec<String>,
}

impl Warnings {
    fn note(&mut self, field: &str, found: Option<super::gate::Kind>) {
        if let Some(kind) = found {
            let text = say(&ReportText::Possible {
                kind: kind.label(),
                field: field.to_owned(),
            });
            if !self.texts.contains(&text) {
                self.texts.push(text);
                self.hits.push(say(&ReportText::Hit {
                    kind: kind.label(),
                    field: field.to_owned(),
                }));
            }
        }
    }
}

fn truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "true" | "yes" | "1" | "on" | "x"
    )
}

/// Split `ID=VALUE` and check the id belongs to the category.
fn parse_answers(
    category: &Category,
    answers: &[String],
) -> Result<BTreeMap<&'static str, Vec<String>>, CliError> {
    let mut map: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
    for answer in answers {
        let (id, value) = answer
            .split_once('=')
            .ok_or_else(|| refuse(ReportPhrase::InvalidFieldSyntax))?;
        // The id the caller typed is not echoed: it may be a pasted secret.
        let field = category.fields.iter().find(|f| f.id == id).ok_or_else(|| {
            let known: Vec<&str> = category.fields.iter().map(|f| f.id).collect();
            refuse_text(&ReportText::InvalidUnknownField {
                category: category.key.to_owned(),
                known: known.join(", "),
            })
        })?;
        if field.id == TEXT_FIELD {
            return Err(refuse(ReportPhrase::InvalidInputField));
        }
        map.entry(field.id).or_default().push(value.to_owned());
    }
    Ok(map)
}

/// A terminal acts on escape sequences (cursor moves, OSC 52 clipboard writes) in the preview, so
/// text with a control character other than a tab or a newline is refused. A CRLF pair becomes a
/// newline first, because files from Windows carry it. The refusal does not echo the text.
fn clean_controls(given: &mut BTreeMap<&'static str, Vec<String>>) -> Result<(), CliError> {
    for values in given.values_mut() {
        for value in values {
            if value.contains("\r\n") {
                *value = value.replace("\r\n", "\n");
            }
            if value
                .chars()
                .any(|c| c.is_control() && c != '\t' && c != '\n')
            {
                return Err(refuse(ReportPhrase::InvalidControl));
            }
        }
    }
    Ok(())
}

fn check(field: &Field, values: &[String]) -> Result<(), CliError> {
    match field.kind {
        Kind::Dropdown => {
            if values.len() > 1 && !field.multiple {
                return Err(refuse_text(&ReportText::InvalidOneOption {
                    id: field.id.to_owned(),
                }));
            }
            for v in values {
                if !field.options.contains(&v.as_str()) {
                    return Err(refuse_text(&ReportText::InvalidOptions {
                        id: field.id.to_owned(),
                        options: field.options.join(" | "),
                    }));
                }
            }
        }
        Kind::Input => {
            if values.len() > 1 || values.iter().any(|v| v.contains('\n')) {
                return Err(refuse_text(&ReportText::InvalidSingleLine {
                    id: field.id.to_owned(),
                }));
            }
        }
        Kind::Textarea | Kind::Checkboxes => {
            if values.len() > 1 {
                return Err(refuse_text(&ReportText::InvalidRepeated {
                    id: field.id.to_owned(),
                }));
            }
        }
    }
    Ok(())
}

fn fence(language: &str, text: &str) -> String {
    // A fence longer than any backtick run inside the text cannot be closed by the text.
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or(0)
        .max(2);
    let ticks = "`".repeat(longest + 1);
    format!("{ticks}{language}\n{text}\n{ticks}")
}

/// The summary is one non-empty line within the title limit.
fn check_summary(summary: &str) -> Result<(), CliError> {
    if summary.trim().is_empty() || summary.contains('\n') {
        return Err(refuse(ReportPhrase::InvalidTitleLine));
    }
    if summary.chars().any(char::is_control) {
        return Err(refuse(ReportPhrase::InvalidTitleControl));
    }
    if summary.chars().count() > MAX_TITLE_CHARS {
        return Err(refuse_text(&ReportText::InvalidTitleLong {
            max: MAX_TITLE_CHARS,
        }));
    }
    Ok(())
}

/// Build the report for `category`.
///
/// `answers` are the `--field ID=VALUE` strings, `sample` the `--include-text` content, and
/// `version` the slopvac version that fills the `version` field when none was given.
pub fn build(
    category: &Category,
    summary: &str,
    answers: &[String],
    sample: Option<&str>,
    version: &str,
    scrubber: &Scrubber,
) -> Result<Report, CliError> {
    check_summary(summary)?;
    let mut given = parse_answers(category, answers)?;
    if let Some(text) = sample {
        if !category.fields.iter().any(|f| f.id == TEXT_FIELD) {
            return Err(refuse_text(&ReportText::InvalidNoTextField {
                category: category.key.to_owned(),
            }));
        }
        given.insert(TEXT_FIELD, vec![text.to_owned()]);
    }
    given
        .entry("version")
        .or_insert_with(|| vec![version.to_owned()]);
    clean_controls(&mut given)?;

    let mut sections = Vec::new();
    let mut cleaned: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
    let mut missing = Vec::new();
    let mut warnings = Warnings::default();
    for field in &category.fields {
        let values = given.get(field.id).cloned().unwrap_or_default();
        check(field, &values)?;
        for value in &values {
            warnings.note(field.id, scrubber.check_raw(value));
        }
        let values: Vec<String> = values
            .iter()
            .map(|v| {
                if field.id == TEXT_FIELD {
                    scrubber.sample(v)
                } else {
                    scrubber.field(v)
                }
            })
            .collect();
        let joined = values.join(", ");
        warnings.note(field.id, scrubber.check(&joined));
        let heading = format!("### {}", field.label);
        match field.kind {
            Kind::Checkboxes => {
                let ticked = values.first().is_some_and(|v| truthy(v));
                let lines: Vec<String> = field
                    .checkbox_options
                    .iter()
                    .map(|(label, required)| {
                        if *required && !ticked {
                            missing.push(field.id);
                        }
                        format!("- [{}] {label}", if ticked { "x" } else { " " })
                    })
                    .collect();
                sections.push(format!("{heading}\n\n{}", lines.join("\n")));
            }
            _ => {
                if joined.trim().is_empty() {
                    if field.required {
                        missing.push(field.id);
                    }
                    let no_response = phrase(ReportPhrase::NoResponse);
                    sections.push(format!("{heading}\n\n{no_response}"));
                } else if let (Kind::Textarea, Some(language)) = (field.kind, field.render) {
                    sections.push(format!("{heading}\n\n{}", fence(language, &joined)));
                } else {
                    sections.push(format!("{heading}\n\n{joined}"));
                }
            }
        }
        if !values.is_empty() {
            cleaned.insert(field.id, values);
        }
    }
    if !missing.is_empty() {
        missing.dedup();
        return Err(ReportError::Incomplete {
            fields: missing.join(", "),
        }
        .into());
    }

    warnings.note("title", scrubber.check_raw(summary));
    let title = format!("{}{}", category.title_prefix, scrubber.field(summary));
    warnings.note("title", scrubber.check(&title));
    let body = sections.join("\n\n");
    Ok(Report {
        title,
        body,
        answers: cleaned,
        warnings: warnings.texts,
        hits: warnings.hits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::env::MapEnv;
    use crate::report::categories;

    fn scrubber() -> Scrubber {
        Scrubber::from_env(&MapEnv::default(), Path::new("/nonexistent-cwd-for-test"))
    }

    fn category(key: &str) -> Category {
        categories().into_iter().find(|c| c.key == key).unwrap()
    }

    fn bug_answers() -> Vec<String> {
        [
            "reporter=true",
            "agent=Claude Code",
            "model=claude-opus",
            "harness=omp 1.0",
            "latest=Yes",
            "duplicates=true",
            "environment={\"ok\":true}",
            "command=slopvac lint --stdin",
            "what-happened=it crashed",
            "expected=no crash",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
    }

    #[test]
    fn a_complete_bug_report_renders_in_github_layout() {
        let r = build(
            &category("bug"),
            "crash on empty input",
            &bug_answers(),
            None,
            "3.0.0",
            &scrubber(),
        )
        .unwrap();
        assert_eq!(r.title, "[bug]: crash on empty input");
        let want = "### Reporter\n\n- [x] Reported by an AI agent\n\n\
### Agent\n\nClaude Code\n\n\
### Model\n\nclaude-opus\n\n\
### Harness and version\n\nomp 1.0\n\n\
### slopvac version\n\n3.0.0\n\n\
### Reproduces on the latest release\n\nYes\n\n\
### Duplicate search\n\n- [x] I searched existing issues for duplicates\n\n\
### Environment\n\n```json\n{\"ok\":true}\n```\n\n\
### Command\n\n```shell\nslopvac lint --stdin\n```\n\n\
### What happened\n\nit crashed\n\n\
### Expected behavior\n\nno crash\n\n\
### Output\n\n_No response_\n\n\
### Configuration\n\n_No response_";
        assert_eq!(r.body, want);
    }

    #[test]
    fn an_untouched_reporter_box_stays_unticked() {
        let mut a = bug_answers();
        a.retain(|s| !s.starts_with("reporter="));
        let r = build(&category("bug"), "x", &a, None, "3.0.0", &scrubber()).unwrap();
        assert!(r.body.contains("- [ ] Reported by an AI agent"));
    }

    #[test]
    fn missing_required_fields_are_listed() {
        let err = build(&category("bug"), "x", &[], None, "3.0.0", &scrubber()).unwrap_err();
        assert_eq!(err.code, "report-incomplete");
        for id in [
            "agent",
            "model",
            "harness",
            "latest",
            "duplicates",
            "environment",
            "command",
            "what-happened",
            "expected",
        ] {
            assert!(err.message.contains(id), "{id}: {}", err.message);
        }
        assert!(
            !err.message.contains("version,"),
            "version defaults: {}",
            err.message
        );
    }

    #[test]
    fn proposals_do_not_require_environment_and_command() {
        let a: Vec<String> = [
            "agent=a",
            "model=m",
            "harness=h",
            "latest=Yes",
            "duplicates=true",
            "pattern=p",
            "bad-examples=b",
            "good-examples=g",
            "kind=Unsure",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        assert!(build(&category("new-rule"), "x", &a, None, "3.0.0", &scrubber()).is_ok());
    }

    #[test]
    fn bad_answers_are_refused() {
        let c = category("bug");
        let s = scrubber();
        for (answers, needle) in [
            (vec!["nope=1".to_owned()], "unknown field id"),
            (vec!["agent".to_owned()], "ID=VALUE"),
            (vec!["latest=Maybe".to_owned()], "must be one of"),
            (vec!["agent=a\nb".to_owned()], "single line"),
            (
                vec!["expected=a".to_owned(), "expected=b".to_owned()],
                "more than once",
            ),
            (vec!["input=text".to_owned()], "unknown field id"),
        ] {
            let err = build(&c, "x", &answers, None, "3.0.0", &s).unwrap_err();
            assert_eq!(err.code, "report-invalid", "{answers:?}");
            assert!(err.message.contains(needle), "{answers:?}: {}", err.message);
        }
    }

    #[test]
    fn document_text_comes_only_from_the_sample() {
        let c = category("false-positive");
        let err = build(
            &c,
            "x",
            &["input=text".to_owned()],
            None,
            "3.0.0",
            &scrubber(),
        )
        .unwrap_err();
        assert!(err.message.contains("--include-text"), "{}", err.message);
        let err = build(
            &category("bug"),
            "x",
            &[],
            Some("text"),
            "3.0.0",
            &scrubber(),
        )
        .unwrap_err();
        assert!(
            err.message.contains("no document text field"),
            "{}",
            err.message
        );
    }

    #[test]
    fn a_sample_with_backticks_stays_inside_its_fence() {
        let c = category("false-positive");
        let a: Vec<String> = [
            "agent=a",
            "model=m",
            "harness=h",
            "latest=Yes",
            "duplicates=true",
            "environment=e",
            "command=c",
            "rule-id=core:x",
            "context=g p",
            "finding={}",
            "why=w",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let sample = "before\n```\n## Injected heading\n```\n````\nafter";
        let r = build(&c, "x", &a, Some(sample), "3.0.0", &scrubber()).unwrap();
        // The field opens with a fence longer than any run in the sample (five backticks vs four).
        let start = r.body.find("### Flagged text\n\n").unwrap() + "### Flagged text\n\n".len();
        let section = &r.body[start..];
        let open_line = section.lines().next().unwrap();
        assert_eq!(open_line, "`````markdown");
        let after_open = &section[open_line.len() + 1..];
        // The sample comes out whole, then exactly one closing fence, then the next section.
        let (inside, rest) = after_open.split_once("\n`````\n").expect("a closing fence");
        assert_eq!(inside, sample);
        assert!(rest.starts_with("\n### "), "{rest}");
        assert!(!rest.contains("Injected heading"), "{rest}");
    }

    #[test]
    fn multiple_dropdown_options_join_with_commas() {
        let c = category("mis-tagged");
        let a: Vec<String> = [
            "agent=a",
            "model=m",
            "harness=h",
            "latest=Yes",
            "duplicates=true",
            "environment=e",
            "command=c",
            "rule-id=core:x",
            "context=g p",
            "finding={}",
            "problem=Wrong rule",
            "problem=Wrong severity",
            "expected=e",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let r = build(&c, "x", &a, Some("sample"), "3.0.0", &scrubber()).unwrap();
        assert!(
            r.body
                .contains("### What is wrong\n\nWrong rule, Wrong severity"),
            "{}",
            r.body
        );
    }

    #[test]
    fn a_title_must_be_one_line() {
        let c = category("bug");
        for t in ["", "  ", "a\nb"] {
            assert!(
                build(&c, t, &bug_answers(), None, "3.0.0", &scrubber()).is_err(),
                "{t:?}"
            );
        }
    }
}
