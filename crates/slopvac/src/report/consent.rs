//! `slopvac report consent on|off|show` and the per-user record behind it. The record also holds
//! the times of the unattended filings, which `report --unattended` reads and writes through
//! `Store`.
//!
//! Contract: `docs/contract/policies.md`, sections 1.4, 1.5 and 1.8. The record is
//! `reporting.json` in the state directory, mode 0600, at most 64 KiB. Only `consent on` and
//! `consent off` write it, under the guard file `reporting.json.lock`. A record that cannot be
//! read is never rewritten: the command exits 2 with `report-state-failed`, and the user
//! repairs the file by hand. Nothing tells the user to delete it, because that would reset the
//! unattended rate limit.

use std::ffi::OsStr;
use std::fs::{DirBuilder, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use cap_std::fs::Dir;
use clap::{ArgMatches, Command};
use serde::{Deserialize, Serialize};
use slopvac_agents::prime::ReportConsent;
use slopvac_fs::{InputKind, ReadOptions, WriteOptions};
use slopvac_messages::Catalog;

use super::messages::{ReportError, ReportPhrase};
use crate::env::Env;
use crate::errors::CliError;
use crate::exit;

/// The record file in the state directory.
const RECORD_FILE: &str = "reporting.json";
/// The guard file that serialises writers.
const LOCK_FILE: &str = "reporting.json.lock";
/// The most bytes of the record that are read. A larger file is damaged.
const MAX_RECORD_BYTES: u64 = 64 * 1024;
/// The only schema version this build reads and writes.
const SCHEMA: u32 = 1;

/// The user's answer to "may agents report slopvac problems for me".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Consent {
    On,
    Off,
}

impl Consent {
    const fn word(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

/// The content of `reporting.json`. Every field is required, and an unknown one is refused.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema: u32,
    consent: Consent,
    /// When the consent was recorded, in Unix seconds.
    recorded: u64,
    /// Unix seconds of earlier unattended filings. `consent on|off` keeps them as they are.
    unattended: Vec<u64>,
}

/// Why the record cannot be used. Each variant is a fixed phrase for the `reason` of
/// `report-state-failed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Catalog)]
pub(super) enum StateProblem {
    /// The record does not parse, or it lacks the shape of schema 1.
    #[code("report-state-damaged")]
    #[text("it is damaged")]
    Damaged,
    /// The record is over the cap.
    #[code("report-state-too-large")]
    #[text("it is larger than 64 KiB")]
    TooLarge,
    /// The new record would be over the cap.
    #[code("report-state-rewrite-too-large")]
    #[text("the new record would be larger than 64 KiB")]
    WouldExceed,
    /// The path is a link, a directory or another special file.
    #[code("report-state-not-regular")]
    #[text("it is not a regular file")]
    NotRegular,
    /// The record could not be read.
    #[code("report-state-unreadable")]
    #[text("it cannot be read")]
    Unreadable,
    /// The record could not be written.
    #[code("report-state-unwritable")]
    #[text("it cannot be written")]
    Unwritable,
    /// Another process changed the record while the command ran.
    #[code("report-state-changed")]
    #[text("it changed while the command ran")]
    Changed,
    /// The state directory is not known.
    #[code("report-state-no-directory")]
    #[text("the state directory cannot be found")]
    Directory,
    /// The clock cannot give a time.
    #[code("report-state-clock")]
    #[text("the clock is set before 1970")]
    Clock,
}

impl From<StateProblem> for CliError {
    fn from(problem: StateProblem) -> Self {
        ReportError::StateFailed {
            reason: slopvac_messages::render(&problem),
        }
        .into()
    }
}

/// Why a slot could not be recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlotError {
    /// The record cannot be used, and it was left as it was.
    Problem(StateProblem),
    /// A write replaced the record, and putting the old one back could not be confirmed.
    Unknown,
}

impl From<StateProblem> for SlotError {
    fn from(problem: StateProblem) -> Self {
        Self::Problem(problem)
    }
}

impl From<SlotError> for CliError {
    fn from(error: SlotError) -> Self {
        match error {
            SlotError::Problem(problem) => problem.into(),
            SlotError::Unknown => ReportError::StateUnknown.into(),
        }
    }
}

/// The catalog entries of the reasons `report-state-failed` gives, for the message registry.
#[must_use]
pub fn state_entries() -> &'static [slopvac_messages::Entry] {
    StateProblem::entries()
}

/// What `show` and `on|off` print.
#[derive(Debug, Catalog)]
enum ConsentText {
    /// No consent is recorded.
    #[code("report-consent-unset")]
    #[text("Issue reporting consent: unset.")]
    Unset,
    /// The recorded consent and when it was recorded.
    #[code("report-consent-recorded")]
    #[text("Issue reporting consent: {value}, recorded at Unix time {recorded}.")]
    Recorded {
        /// `on` or `off`.
        value: String,
        /// Unix seconds, as digits.
        recorded: String,
    },
    /// A new consent was recorded.
    #[code("report-consent-set")]
    #[text("Issue reporting consent is now {value}.")]
    Set {
        /// `on` or `off`.
        value: String,
    },
}

/// The catalog entries of the text `consent` prints, for the message registry.
#[must_use]
pub fn text_entries() -> &'static [slopvac_messages::Entry] {
    ConsentText::entries()
}

/// The `consent` subcommand of `report`.
#[must_use]
pub fn command() -> Command {
    Command::new("consent")
        .about(ReportPhrase::ConsentAbout.as_static())
        .long_about(ReportPhrase::ConsentLongAbout.as_static())
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(Command::new("on").about(ReportPhrase::ConsentOnAbout.as_static()))
        .subcommand(Command::new("off").about(ReportPhrase::ConsentOffAbout.as_static()))
        .subcommand(Command::new("show").about(ReportPhrase::ConsentShowAbout.as_static()))
}

/// Whether the process runs in CI. `CI` counts with any value, the same test as the update
/// check (`silenced` in `slopvac-update/src/notice.rs`), and a value that is not UTF-8 counts
/// too. `GITHUB_ACTIONS` counts the same way: a workflow can override `CI`, but not `GITHUB_*`.
pub(super) fn in_ci(env: &dyn Env) -> bool {
    env.var_is_set("CI") || env.var_is_set("GITHUB_ACTIONS")
}

/// The refusal for a `report consent on` or `off` in CI, found in the parsed command line.
///
/// The caller runs this before it reads any project file, so the refusal never depends on one.
#[must_use]
pub fn ci_refusal(root: &ArgMatches, env: &dyn Env) -> Option<CliError> {
    let consent = root
        .subcommand_matches("report")?
        .subcommand_matches("consent")?;
    (matches!(consent.subcommand_name(), Some("on" | "off")) && in_ci(env))
        .then(|| ReportError::CiRefused.into())
}

/// Run `report consent`. `clock` gives the time in Unix seconds, or `None` before 1970.
///
/// # Errors
/// `report-ci-refused` for `on` or `off` in CI, and `report-state-failed` when the record cannot
/// be used.
pub fn run(
    m: &ArgMatches,
    env: &dyn Env,
    clock: &dyn Fn() -> Option<u64>,
    out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    let wanted = match m.subcommand_name() {
        Some("on") => Some(Consent::On),
        Some("off") => Some(Consent::Off),
        _ => None,
    };
    if wanted.is_some() && in_ci(env) {
        // Before anything touches the state directory.
        return Err(ReportError::CiRefused.into());
    }
    let store = Store::of(env)?;
    let text = if let Some(consent) = wanted {
        let now = clock().ok_or(StateProblem::Clock)?;
        store.set(consent, now)?;
        ConsentText::Set {
            value: consent.word().to_owned(),
        }
    } else {
        match store.read()? {
            None => ConsentText::Unset,
            Some(record) => ConsentText::Recorded {
                value: record.consent.word().to_owned(),
                recorded: record.recorded.to_string(),
            },
        }
    };
    super::write_all(
        out,
        format!("{}\n", slopvac_messages::render(&text)).as_bytes(),
    )?;
    Ok(exit::PASS)
}

/// The state directory of `env`.
///
/// # Errors
/// `report-state-failed`: its reason names a variable that is not UTF-8, or says that the
/// directory cannot be found.
fn state_dir(env: &dyn Env) -> Result<PathBuf, CliError> {
    let lookup = |name: &str| env.lookup(name);
    slopvac_fs::state_dir_with(&lookup, &std::env::home_dir).map_err(|e| {
        tracing::debug!(error = %e, "the state directory cannot be resolved");
        match e {
            slopvac_fs::Error::NotUtf8Env { .. } => {
                let error = ReportError::StateFailed {
                    reason: crate::cli_messages::IoMessage::dir_failed(&e),
                };
                CliError::escaping(error.code(), &slopvac_messages::render(&error))
            }
            _ => StateProblem::Directory.into(),
        }
    })
}

/// Log a failure without a path and map it to [`StateProblem::Unwritable`].
fn unwritable<E: std::fmt::Display>(what: &'static str) -> impl FnOnce(E) -> StateProblem {
    move |e| {
        tracing::debug!(error = %e, "{what}");
        StateProblem::Unwritable
    }
}

/// Map a failed confined read: a missing file is `Ok(None)` for the caller to handle.
fn classify(e: &slopvac_fs::Error) -> Option<StateProblem> {
    match e.input_kind() {
        Some(InputKind::NotFound) => None,
        Some(InputKind::TooLarge) => Some(StateProblem::TooLarge),
        Some(InputKind::Symlink | InputKind::NotRegular | InputKind::MultiplyLinked) => {
            Some(StateProblem::NotRegular)
        }
        _ => {
            tracing::debug!(error = %e, "the reporting record cannot be read");
            Some(StateProblem::Unreadable)
        }
    }
}

/// Parse the bytes of a record. The log gets the kind of failure and its position, never the
/// text of the record: a parse error quotes the value it stopped at.
fn parse(bytes: &[u8]) -> Result<Record, StateProblem> {
    // A struct also reads from a JSON array, so the top level is checked on its own.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(StateProblem::Damaged);
    }
    let record: Record = serde_json::from_slice(bytes).map_err(|e| {
        tracing::debug!(
            category = ?e.classify(),
            line = e.line(),
            column = e.column(),
            "the reporting record does not parse"
        );
        StateProblem::Damaged
    })?;
    if record.schema == SCHEMA {
        Ok(record)
    } else {
        Err(StateProblem::Damaged)
    }
}

/// Whether the record at `name` still holds exactly the bytes that were validated.
fn unchanged(dir: &Dir, name: &OsStr, seen: Option<&[u8]>) -> bool {
    match slopvac_fs::read_capped_regular_in(dir, Path::new(name), MAX_RECORD_BYTES) {
        Ok(now) => seen == Some(now.as_slice()),
        Err(e) if e.input_kind() == Some(InputKind::NotFound) => seen.is_none(),
        Err(_) => false,
    }
}

/// The consent in the record of `env`, for the text of `slopvac prime report`. It reads the
/// record and nothing else: it creates no directory, takes no lock and writes nothing. A record
/// that is missing, cannot be found or cannot be read is [`ReportConsent::Unset`], so a doubt
/// never shows the unattended steps.
pub(crate) fn for_prime(env: &dyn Env) -> ReportConsent {
    let Ok(store) = Store::of(env) else {
        return ReportConsent::Unset;
    };
    match store.read() {
        Ok(Some(Record {
            consent: Consent::On,
            ..
        })) => ReportConsent::On,
        Ok(Some(Record {
            consent: Consent::Off,
            ..
        })) => ReportConsent::Off,
        Ok(None) | Err(_) => ReportConsent::Unset,
    }
}

/// The most unattended filings in any rolling 24 hours. A constant: no key or variable changes it.
pub(super) const UNATTENDED_LIMIT: usize = 3;
/// The length of the rolling window of [`UNATTENDED_LIMIT`], in seconds.
const WINDOW_SECONDS: u64 = 24 * 60 * 60;

/// Whether a filing at `at` still counts at `now`. A time in the future counts too, so a clock
/// that was set back never frees a slot.
const fn counts(at: u64, now: u64) -> bool {
    now.saturating_sub(at) < WINDOW_SECONDS
}

/// Why a slot of the rate limit could not be taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClaimError {
    /// The record cannot be used.
    Problem(StateProblem),
    /// The record holds no consent `on` any more.
    NoConsent,
    /// The window already holds [`UNATTENDED_LIMIT`] filings.
    Limited,
}

impl From<StateProblem> for ClaimError {
    fn from(problem: StateProblem) -> Self {
        Self::Problem(problem)
    }
}

/// Whether two paths name one file. Two files that exist are compared by device and inode, which
/// sees through links and `..`. When one does not exist, the comparison is by file name in the
/// resolved directory.
fn same_file(a: &Path, b: &Path) -> bool {
    if let (Ok(x), Ok(y)) = (std::fs::metadata(a), std::fs::metadata(b)) {
        return slopvac_fs::same_file(&x, &y);
    }
    let resolved = |p: &Path| {
        let parent = p
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        Some((
            std::fs::canonicalize(parent).ok()?,
            p.file_name()?.to_owned(),
        ))
    };
    matches!((resolved(a), resolved(b)), (Some(x), Some(y)) if x == y)
}

/// The clock of a run: the time in Unix seconds, or `None` before 1970.
pub(super) type Clock<'a> = dyn Fn() -> Option<u64> + 'a;

/// A slot of the rate limit that holds the guard lock until it is recorded. Dropping it records
/// nothing and releases the lock.
pub(super) struct Reservation {
    locked: Locked,
    record: Record,
}

impl Reservation {
    /// Write the slot into the record.
    ///
    /// A write that fails after the rename has already shown the slot, although no filing has
    /// run yet. The old record goes back under the same guard lock, so a refusal before
    /// `gh issue create` takes no slot. When that fails too, the state is [`SlotError::Unknown`].
    pub(super) fn record(self) -> Result<(), SlotError> {
        self.locked.commit_slot(&self.record)
    }
}

/// The record in one state directory.
pub(super) struct Store {
    dir: PathBuf,
}

/// The record as it was read under the guard lock, with the handle that replaces it.
struct Locked {
    dir: Dir,
    seen: Option<Vec<u8>>,
    _guard: File,
}

impl Locked {
    /// The record, or `None` when no file exists. A damaged one is refused.
    fn record(&self) -> Result<Option<Record>, StateProblem> {
        self.seen.as_deref().map(parse).transpose()
    }

    /// Replace the record, only if it still holds the bytes that were read.
    fn commit(&self, record: &Record) -> Result<(), StateProblem> {
        let bytes = encode(record)?;
        self.write(&bytes, self.seen.as_deref())
            .map_err(write_problem)
    }

    /// [`commit`](Self::commit) for a slot: when the failure came after the rename, the new
    /// record is visible, so put the bytes that were read back.
    fn commit_slot(&self, record: &Record) -> Result<(), SlotError> {
        let bytes = encode(record)?;
        match self.write(&bytes, self.seen.as_deref()) {
            Err(e) if e.replaced() => {
                // `Debug` of the filesystem error is path-free: the operation, the I/O kind and the OS code.
                tracing::debug!(error = ?e, "the slot was written but not synced");
                Err(self.restore(&bytes))
            }
            other => other.map_err(|e| write_problem(e).into()),
        }
    }

    /// Put the bytes that were read back over `current`, which a failed write left in place.
    /// The slot was not taken, so a restore that works still reports the failed write.
    fn restore(&self, current: &[u8]) -> SlotError {
        let Some(old) = self.seen.as_deref() else {
            return SlotError::Unknown;
        };
        match self.write(old, Some(current)) {
            Ok(()) => SlotError::Problem(StateProblem::Unwritable),
            Err(e) => {
                // A restore whose own sync failed shows the old record, but nothing confirms it.
                tracing::debug!(error = ?e, "the old record could not be put back");
                SlotError::Unknown
            }
        }
    }

    /// Replace the record with `bytes`, only if it holds `expected` (or is absent).
    fn write(&self, bytes: &[u8], expected: Option<&[u8]>) -> Result<(), slopvac_fs::Error> {
        slopvac_fs::write_atomic_if(
            &self.dir,
            Path::new(RECORD_FILE),
            bytes,
            WriteOptions::new().forced_mode(0o600),
            |d, file| Ok(unchanged(d, file, expected)),
        )
    }
}

/// The record as bytes: one JSON line, within the cap.
fn encode(record: &Record) -> Result<Vec<u8>, StateProblem> {
    let mut bytes =
        serde_json::to_vec(record).map_err(unwritable("the record cannot be encoded"))?;
    bytes.push(b'\n');
    if u64::try_from(bytes.len()).map_or(true, |n| n > MAX_RECORD_BYTES) {
        return Err(StateProblem::WouldExceed);
    }
    Ok(bytes)
}

/// The problem a failed write reports.
fn write_problem(e: slopvac_fs::Error) -> StateProblem {
    match e {
        slopvac_fs::Error::Precondition { .. } => StateProblem::Changed,
        other => unwritable("the record cannot be written")(other),
    }
}

impl Store {
    const fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The record in the state directory of `env`.
    pub(super) fn of(env: &dyn Env) -> Result<Self, CliError> {
        state_dir(env).map(Self::new)
    }

    /// The record, or `None` when no file exists. Creates nothing.
    fn read(&self) -> Result<Option<Record>, StateProblem> {
        let path = self.dir.join(RECORD_FILE);
        let opts = ReadOptions::new().reject_multiply_linked(true);
        match slopvac_fs::read_capped_regular(&path, MAX_RECORD_BYTES, opts) {
            Ok(bytes) => parse(&bytes).map(Some),
            Err(e) => classify(&e).map_or(Ok(None), Err),
        }
    }

    /// Whether the record says `on`. A missing record says no. Creates nothing.
    pub(super) fn is_on(&self) -> Result<bool, StateProblem> {
        Ok(self.read()?.is_some_and(|r| r.consent == Consent::On))
    }

    /// How many unattended filings still count at `now`. Creates nothing.
    pub(super) fn recent(&self, now: u64) -> Result<usize, StateProblem> {
        Ok(self.read()?.map_or(0, |r| {
            r.unattended.iter().filter(|t| counts(**t, now)).count()
        }))
    }

    /// Whether `path` is the record or its guard file: by name, through a symlink, through a
    /// hard link (the same device and inode) or through `..`. A file that does not exist yet
    /// counts by its name in the directory it would be created in.
    pub(super) fn is_state_file(&self, path: &Path) -> bool {
        [RECORD_FILE, LOCK_FILE]
            .iter()
            .any(|name| same_file(path, &self.dir.join(name)))
    }

    /// Reserve one slot of the rate limit, under the guard lock: read the clock, drop the
    /// entries that no longer count, and refuse at [`UNATTENDED_LIMIT`]. The caller records the
    /// slot with `Reservation::record` once nothing else can stop the filing. Nothing is
    /// written before that, and a refusal writes nothing.
    pub(super) fn reserve(&self, clock: &Clock<'_>) -> Result<Reservation, ClaimError> {
        let locked = self.lock_and_read()?;
        let now = clock().ok_or(StateProblem::Clock)?;
        let record = locked.record()?.ok_or(ClaimError::NoConsent)?;
        if record.consent != Consent::On {
            return Err(ClaimError::NoConsent);
        }
        let mut unattended: Vec<u64> = record
            .unattended
            .iter()
            .copied()
            .filter(|t| counts(*t, now))
            .collect();
        if unattended.len() >= UNATTENDED_LIMIT {
            return Err(ClaimError::Limited);
        }
        unattended.push(now);
        Ok(Reservation {
            locked,
            record: Record {
                unattended,
                ..record
            },
        })
    }

    /// Record `consent` at `now`, keeping the `unattended` entries of the current record.
    ///
    /// Under the guard lock: read the record through one directory handle, refuse a damaged
    /// one, then replace it only if it still holds the bytes that were read.
    fn set(&self, consent: Consent, now: u64) -> Result<(), StateProblem> {
        let locked = self.lock_and_read()?;
        let unattended = locked.record()?.map(|r| r.unattended).unwrap_or_default();
        locked.commit(&Record {
            schema: SCHEMA,
            consent,
            recorded: now,
            unattended,
        })
    }

    /// Create the state directory, take the guard lock and read the record bytes.
    fn lock_and_read(&self) -> Result<Locked, StateProblem> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .map_err(unwritable("the state directory cannot be created"))?;
        let guard = self
            .lock()
            .map_err(unwritable("the guard file cannot be locked"))?;
        let dir = Dir::open_ambient_dir(&self.dir, cap_std::ambient_authority())
            .map_err(unwritable("the state directory cannot be opened"))?;
        let name = Path::new(RECORD_FILE);
        let seen = match slopvac_fs::read_capped_regular_in(&dir, name, MAX_RECORD_BYTES) {
            Ok(bytes) => Some(bytes),
            Err(e) => match classify(&e) {
                None => None,
                Some(problem) => return Err(problem),
            },
        };
        Ok(Locked {
            dir,
            seen,
            _guard: guard,
        })
    }

    /// Take the exclusive guard lock. It is released when the returned file drops.
    fn lock(&self) -> std::io::Result<File> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.dir.join(LOCK_FILE))?;
        file.lock()?;
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn the_slot_reads_the_clock_while_it_holds_the_guard_lock() {
        let dir = tempfile::tempdir().unwrap();
        let record = r#"{"schema":1,"consent":"on","recorded":5,"unattended":[]}"#;
        std::fs::write(dir.path().join(RECORD_FILE), record).unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let lock_path = dir.path().join(LOCK_FILE);
        let held = Cell::new(None);
        let clock = || {
            // A second open of the guard file cannot lock it while the claim holds it.
            let probe = OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&lock_path)
                .unwrap();
            held.set(Some(probe.try_lock().is_err()));
            Some(100)
        };
        store.reserve(&clock).unwrap().record().unwrap();
        assert_eq!(
            held.get(),
            Some(true),
            "the clock was read without the guard lock"
        );
        let written = std::fs::read_to_string(dir.path().join(RECORD_FILE)).unwrap();
        assert!(written.contains("\"unattended\":[100]"), "{written}");
    }

    #[test]
    fn a_slot_that_waits_for_the_guard_lock_records_the_time_after_the_wait() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
        use std::time::{Duration, Instant};

        let dir = tempfile::tempdir().unwrap();
        let record = r#"{"schema":1,"consent":"on","recorded":5,"unattended":[]}"#;
        std::fs::write(dir.path().join(RECORD_FILE), record).unwrap();
        let store = Store::new(dir.path().to_path_buf());
        let time = AtomicU64::new(100);
        let read = AtomicBool::new(false);
        let clock = || {
            // The value first, so a reader of the flag cannot move the time before this read.
            let now = time.load(SeqCst);
            read.store(true, SeqCst);
            Some(now)
        };
        // Another run holds the guard while the clock moves on.
        let guard = store.lock().unwrap();
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| store.reserve(&clock).unwrap().record().unwrap());
            // A clock read before the lock shows here at once. Code that reads it after the lock
            // never does, so the wait ends at its bound.
            let bound = Instant::now() + Duration::from_millis(500);
            while !read.load(SeqCst) && Instant::now() < bound {
                std::thread::yield_now();
            }
            time.store(200, SeqCst);
            drop(guard);
            waiter.join().unwrap();
        });
        let written = std::fs::read_to_string(dir.path().join(RECORD_FILE)).unwrap();
        assert!(written.contains("\"unattended\":[200]"), "{written}");
    }

    #[test]
    fn a_reservation_that_is_dropped_records_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let record = r#"{"schema":1,"consent":"on","recorded":5,"unattended":[]}"#;
        std::fs::write(dir.path().join(RECORD_FILE), record).unwrap();
        let store = Store::new(dir.path().to_path_buf());
        drop(store.reserve(&|| Some(100)).unwrap());
        assert_eq!(
            std::fs::read_to_string(dir.path().join(RECORD_FILE)).unwrap(),
            record
        );
    }

    const ON_RECORD: &str = r#"{"schema":1,"consent":"on","recorded":5,"unattended":[]}"#;

    fn store_with(record: &str) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(RECORD_FILE), record).unwrap();
        let store = Store::new(dir.path().to_path_buf());
        (dir, store)
    }

    #[test]
    fn a_slot_whose_write_fails_after_the_rename_restores_the_old_record() {
        let (dir, store) = store_with(ON_RECORD);
        let reservation = store.reserve(&|| Some(100)).unwrap();
        // The only sync is the one after the rename. The restore that follows syncs fine.
        slopvac_fs::fault::fail_directory_sync(0, 1, 28);
        let err = reservation.record().unwrap_err();
        slopvac_fs::fault::clear_directory_sync();
        assert_eq!(err, SlotError::Problem(StateProblem::Unwritable));
        assert_eq!(
            std::fs::read_to_string(dir.path().join(RECORD_FILE)).unwrap(),
            ON_RECORD,
            "the slot of a filing that never ran stays in the record"
        );
        assert_eq!(store.recent(100).unwrap(), 0);
    }

    #[test]
    fn a_slot_whose_restore_also_fails_reports_an_unknown_state() {
        let (_dir, store) = store_with(ON_RECORD);
        let reservation = store.reserve(&|| Some(100)).unwrap();
        slopvac_fs::fault::fail_directory_sync(0, 2, 28);
        let err = reservation.record().unwrap_err();
        slopvac_fs::fault::clear_directory_sync();
        assert_eq!(err, SlotError::Unknown);
    }
}
