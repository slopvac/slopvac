//! `slopvac report`: preview an issue report, and file it only on `--gh --yes`.
//!
//! Contract: `docs/contract/policies.md`, section 1.5. The command files nothing unless the caller
//! passes `--gh --yes`, and the body in the file is byte for byte the body it prints.
//!
//! - [`consent`]: `report consent on|off|show` and the per-user record.
//! - [`fields`]: the field definitions. The GitHub issue forms are generated from them.
//! - [`forms`]: the form renderer.
//! - [`issue`]: validation of the `--field` values and the issue body.
//! - `private`: the private copy of the body that `gh` reads in an unattended run.
//! - [`scrub`]: removal of paths, names and secrets from everything that leaves the machine.
//! - [`github`]: the prefilled form URL and the browser.
//! - [`gh`]: the GitHub CLI, which holds the login.

pub mod consent;
pub mod fields;
pub mod forms;
pub mod gate;
pub mod gh;
pub mod github;
pub mod issue;
pub mod messages;
mod private;
pub mod scrub;
pub mod unattended;

use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};

use crate::env::Env;
use crate::errors::CliError;
use crate::exit;

use self::messages::{ReportError, ReportPhrase, ReportText, phrase, say};
use slopvac_messages::Catalog as _;
use slopvac_update::messages::UpdateMessage;

/// The repository that receives reports.
pub const REPOSITORY: &str = "slopvac/slopvac";

/// What a form element asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A single line.
    Input,
    /// Several lines.
    Textarea,
    /// One or more of a fixed set of options.
    Dropdown,
    /// A list of boxes to tick.
    Checkboxes,
}

/// One field of an issue form.
#[derive(Debug, Clone)]
pub struct Field {
    /// The id GitHub uses for prefill and the key of `--field ID=VALUE`.
    pub id: &'static str,
    /// The label.
    pub label: &'static str,
    /// What the field asks for.
    pub kind: Kind,
    /// Whether the form requires a value. Checkbox requirements are per box.
    pub required: bool,
    /// The code-fence language of a rendered textarea.
    pub render: Option<&'static str>,
    /// The help text.
    pub description: Option<&'static str>,
    /// Dropdown options.
    pub options: &'static [&'static str],
    /// Checkbox options with their required flags.
    pub checkbox_options: &'static [(&'static str, bool)],
    /// Whether a dropdown takes several options.
    pub multiple: bool,
}

impl Field {
    /// A required field with no extras.
    #[must_use]
    pub fn new(id: &'static str, label: &'static str, kind: Kind) -> Self {
        Self {
            id,
            label,
            kind,
            required: true,
            render: None,
            description: None,
            options: &[],
            checkbox_options: &[],
            multiple: false,
        }
    }

    /// Make the field optional.
    #[must_use]
    pub fn optional(mut self) -> Self {
        self.required = false;
        self
    }

    /// Render the answer as a fenced block in this language.
    #[must_use]
    pub fn render(mut self, language: &'static str) -> Self {
        self.render = Some(language);
        self
    }

    /// Set the help text.
    #[must_use]
    pub fn describe(mut self, text: &'static str) -> Self {
        self.description = Some(text);
        self
    }

    /// Set the dropdown options.
    #[must_use]
    pub fn options(mut self, options: &'static [&'static str]) -> Self {
        self.options = options;
        self
    }

    /// Let a dropdown take several options.
    #[must_use]
    pub fn multiple(mut self) -> Self {
        self.multiple = true;
        self
    }

    /// Set the checkbox options.
    #[must_use]
    pub fn checks(mut self, options: &'static [(&'static str, bool)]) -> Self {
        self.checkbox_options = options;
        self
    }
}

/// One kind of report and its issue form.
#[derive(Debug, Clone)]
pub struct Category {
    /// The command-line key.
    pub key: &'static str,
    /// The file in `.github/ISSUE_TEMPLATE`.
    pub form_file: &'static str,
    /// The form name.
    pub form_name: &'static str,
    /// The form description.
    pub description: &'static str,
    /// The title prefix.
    pub title_prefix: &'static str,
    /// The labels the form sets.
    pub labels: &'static [&'static str],
    /// When to use this category.
    pub meaning: &'static str,
    /// The fields, in form order.
    pub fields: Vec<Field>,
}

/// Every category.
#[must_use]
pub fn categories() -> Vec<Category> {
    fields::categories()
}

/// The `report` subcommand.
#[must_use]
pub fn command() -> Command {
    let keys: Vec<&'static str> = categories().iter().map(|c| c.key).collect();
    Command::new("report")
        .about(ReportPhrase::About.as_static())
        .args_conflicts_with_subcommands(true)
        .subcommand_negates_reqs(true)
        .subcommand(consent::command())
        .long_about(ReportPhrase::LongAbout.as_static())
        .arg(
            Arg::new("category")
                .value_name("CATEGORY")
                .required(true)
                .value_parser(keys)
                .help(ReportPhrase::CategoryHelp.as_static()),
        )
        .arg(
            Arg::new("title")
                .long("title")
                .value_name("TEXT")
                .required(true)
                .help(ReportPhrase::TitleHelp.as_static()),
        )
        .arg(
            Arg::new("field")
                .long("field")
                .value_name("ID=VALUE")
                .action(ArgAction::Append)
                .help(ReportPhrase::FieldHelp.as_static()),
        )
        .arg(
            Arg::new("include-text")
                .long("include-text")
                .value_name("FILE")
                .value_parser(value_parser!(PathBuf))
                .help(ReportPhrase::IncludeTextHelp.as_static()),
        )
        .arg(
            Arg::new("body-file")
                .long("body-file")
                .value_name("FILE")
                .value_parser(value_parser!(PathBuf))
                .help(ReportPhrase::BodyFileHelp.as_static()),
        )
        .arg(
            Arg::new("gh")
                .long("gh")
                .action(ArgAction::SetTrue)
                .requires("body-file")
                .help(ReportPhrase::GhHelp.as_static()),
        )
        .arg(
            Arg::new("yes")
                .long("yes")
                .action(ArgAction::SetTrue)
                .requires("gh")
                .help(ReportPhrase::YesHelp.as_static()),
        )
        .arg(
            Arg::new("unattended")
                .long("unattended")
                .action(ArgAction::SetTrue)
                .requires("gh")
                .conflicts_with("include-text")
                .help(ReportPhrase::UnattendedHelp.as_static()),
        )
        .arg(
            Arg::new("open")
                .long("open")
                .action(ArgAction::SetTrue)
                .help(ReportPhrase::OpenHelp.as_static()),
        )
}

/// Everything `run` touches outside the process, so tests can stand in for it.
pub struct Deps<'a> {
    /// Environment access.
    pub env: &'a dyn Env,
    /// Offline mode is on.
    pub offline: bool,
    /// Working directory. Redaction removes it from the report.
    pub cwd: PathBuf,
    /// Opens a URL in a browser.
    pub opener: &'a dyn github::Opener,
    /// The GitHub CLI.
    pub gh: &'a dyn gh::Gh,
    /// Whether this build is a release candidate.
    pub channel: unattended::Channel,
    /// `guidance.report` is not `off` in the resolved configuration. The command takes it from
    /// the one snapshot that decided offline mode, and reads no config file itself.
    pub project_reports: bool,
    /// Why the configuration did not resolve. An unattended run reports it at the step that
    /// needs the configuration, after the checks that need none.
    pub config_failure: Option<CliError>,
    /// The time in Unix seconds, or `None` before 1970.
    pub clock: &'a dyn Fn() -> Option<u64>,
}

/// Run `slopvac report`. Writes the preview to `out` and the warnings to `err_out`.
pub fn run(
    m: &ArgMatches,
    deps: &Deps<'_>,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    // Unattended filing: every check that needs no report runs before anything else.
    let armed = if m.get_flag("unattended") {
        Some(unattended::gate(deps)?)
    } else {
        None
    };
    let key = m.get_one::<String>("category").expect("required");
    let category = categories()
        .into_iter()
        .find(|c| c.key == key)
        .expect("clap limits the values to the keys");
    let answers: Vec<String> = m
        .get_many::<String>("field")
        .map(|v| v.cloned().collect())
        .unwrap_or_default();
    let text = m
        .get_one::<PathBuf>("include-text")
        .map(|p| issue::read_sample(p))
        .transpose()?;
    let body_file = m.get_one::<PathBuf>("body-file");
    if body_file.is_some_and(|p| p.as_os_str() == "-") {
        // `gh --body-file -` reads standard input, so the body would be lost.
        return Err(ReportError::BodyFile {
            reason: phrase(ReportPhrase::BodyFileStdin),
        }
        .into());
    }
    // Before anything is written or started: the body file must not be the record of the report
    // settings or its guard file.
    if let (Some(armed), Some(path)) = (&armed, body_file) {
        armed.refuse_state_file(path)?;
    }
    let run_gh = m.get_flag("yes") || armed.is_some();
    // An armed run was refused offline by `unattended::gate`, in the contract's order, so only
    // `--yes` is left to check here.
    if m.get_flag("yes") && deps.offline {
        // The code has one home, in the `slopvac-update` catalog, with the command as a parameter.
        let message = UpdateMessage::OfflineNetworkNeeded {
            command: "report --gh --yes".to_owned(),
        };
        return Err(CliError::new(
            message.code(),
            slopvac_messages::render(&message),
        ));
    }
    let scrubber = scrub::Scrubber::from_env(deps.env, &deps.cwd);
    let report = issue::build(
        &category,
        m.get_one::<String>("title").expect("required"),
        &answers,
        text.as_deref(),
        env!("CARGO_PKG_VERSION"),
        &scrubber,
    )?;

    if let Some(armed) = &armed {
        armed.vet(deps, &report)?;
    }
    let url = github::prefilled_url(&category, &report);
    // An unattended run has no preview: nobody reads it, and the body file stays as it was
    // until the slot of the rate limit is taken.
    if armed.is_none() {
        let mut preview = report.preview();
        preview.push_str("\n---\n");
        write_all(out, preview.as_bytes())?;
    }
    for warning in &report.warnings {
        let line = say(&ReportText::Warning {
            text: warning.clone(),
        });
        write_all(err_out, format!("{line}\n").as_bytes())?;
    }

    if armed.is_none()
        && let Some(path) = body_file
    {
        write_body(path, &report.body)?;
        let line = phrase(ReportPhrase::BodyWritten);
        write_all(out, format!("{line}\n").as_bytes())?;
    }
    if m.get_flag("gh") {
        let path = body_file.expect("clap: --gh requires --body-file");
        let line = gh::command_line(&report.title, path).ok_or_else(|| {
            CliError::from(ReportError::BodyFile {
                reason: phrase(ReportPhrase::BodyFileNotUtf8),
            })
        })?;
        if armed.is_none() {
            let heading = say(&ReportText::GhCommand);
            write_all(out, format!("{heading}\n{line}\n").as_bytes())?;
        }
        if run_gh {
            create_with_gh(deps, &report, path, out, armed.as_ref())?;
        }
    } else {
        write_all(out, footer(&url, category.labels).as_bytes())?;
    }
    if !run_gh {
        open_if_asked(m, deps, &url.url);
    }
    Ok(exit::PASS)
}

/// Check that `gh` exists and is logged in.
fn check_gh(deps: &Deps<'_>) -> Result<(), CliError> {
    deps.gh.check().map_err(|e| match e {
        gh::GhError::Missing => CliError::from(ReportError::GhMissing),
        _ => CliError::from(ReportError::GhNotLoggedIn),
    })
}

/// Run `gh issue create` after the preview. An attended run checks `gh` and its login first.
/// An unattended run did that before. It reserves its slot of the rate limit now, writes the
/// body file, and only then records the slot. A run that loses the last slot, or cannot write the
/// body file, takes no slot and writes nothing.
fn create_with_gh(
    deps: &Deps<'_>,
    report: &issue::Report,
    body_file: &Path,
    out: &mut dyn std::io::Write,
    armed: Option<&unattended::Armed>,
) -> Result<(), CliError> {
    // An unattended run gives `gh` a copy that only this run can write. The file the user named
    // is an output: it can be replaced as soon as the guard lock is gone.
    let private;
    let given: &Path = if let Some(armed) = armed {
        let reservation = armed.reserve(deps)?;
        write_body(body_file, &report.body)?;
        private = private::PrivateBody::create(deps.env, &report.body)?;
        reservation.record()?;
        private.path()
    } else {
        check_gh(deps)?;
        body_file
    };
    let created = deps.gh.create(&report.title, given).map_err(|e| {
        CliError::from(ReportError::GhFailed {
            reason: match e {
                gh::GhError::Failed(Some(code)) => say(&ReportText::GhExit {
                    code: code.to_string(),
                }),
                _ => phrase(ReportPhrase::GhTimedOut),
            },
        })
    })?;
    let heading = say(&ReportText::Created);
    write_all(out, format!("{heading} {created}\n").as_bytes())
}

/// Replace `path` with `body` in one step: a temporary file in the same directory, then a rename.
fn write_body(path: &Path, body: &str) -> Result<(), CliError> {
    let fail = |why: ReportPhrase| {
        CliError::from(ReportError::BodyFile {
            reason: phrase(why),
        })
    };
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::Builder::new()
        .prefix(".slopvac-report-")
        .tempfile_in(dir)
        .map_err(|_| fail(ReportPhrase::BodyFileCreate))?;
    std::io::Write::write_all(&mut tmp, body.as_bytes())
        .map_err(|_| fail(ReportPhrase::BodyFileWrite))?;
    tmp.persist(path)
        .map_err(|_| fail(ReportPhrase::BodyFileReplace))?;
    Ok(())
}

/// `labels` are the form's own, the ones its issue template sets. `agent-reported` is not among
/// them: the form never adds it.
fn footer(url: &github::FormUrl, labels: &[&str]) -> String {
    let mut text = phrase(ReportPhrase::FooterNotPosted);
    text.push('\n');
    text.push_str(&say(&ReportText::FooterUrl));
    text.push(' ');
    text.push_str(&url.url);
    text.push('\n');
    let lines = [
        Some(ReportText::FooterLabels {
            labels: labels.join(", "),
        }),
        (!url.omitted.is_empty()).then(|| ReportText::FooterOmitted {
            fields: url.omitted.join(", "),
        }),
    ];
    for line in lines.iter().flatten() {
        text.push_str(&say(line));
        text.push('\n');
    }
    text
}

fn open_if_asked(m: &ArgMatches, deps: &Deps<'_>, url: &str) {
    // Offline mode opens no remote page either: the URL is printed for the user to use.
    if m.get_flag("open") && !deps.offline {
        // A failure to start a browser is not a failure of the report: the URL is printed.
        let _ = deps.opener.open(url);
    }
}

fn write_all(out: &mut dyn std::io::Write, bytes: &[u8]) -> Result<(), CliError> {
    out.write_all(bytes)
        .and_then(|()| out.flush())
        .map_err(|e| {
            CliError::new(
                "output-failed",
                say(&ReportText::OutputFailed {
                    kind: e.kind().to_string(),
                }),
            )
        })
}
