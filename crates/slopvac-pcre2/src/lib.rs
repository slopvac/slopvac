//! A safe wrapper over the vendored PCRE2 with slopvac's build and limits policy
//! (bead slopvac-8l4.3.20).
//!
//! The `pcre2` crate gives no control over the match, depth or heap limits, and the JIT
//! match limit does not bound CPU time, so slopvac calls PCRE2 through `pcre2-sys`
//! directly. This crate owns that FFI and keeps `unsafe` in one module (`ffi`).
//!
//! # Policy
//!
//! * The linked PCRE2 must be at least 10.43 (bounded variable-length lookbehind). The
//!   workspace pins `pcre2-sys` and `.cargo/config.toml` forces its vendored build;
//!   [`ensure_supported_version`] fails at compile time of the first pattern if a system
//!   library was linked anyway.
//! * Patterns compile in UTF mode with `\C` refused ([`CompileError::BackslashC`]), optionally with Unicode properties ([`Options`]), under
//!   a compile context that caps the pattern at [`MAX_PATTERN_BYTES`], the parenthesis
//!   nesting at [`PARENS_NEST_LIMIT`] and variable-length lookbehind at
//!   [`MAX_VAR_LOOKBEHIND`]. PCRE2's compiler memory is bounded by those caps; there is no
//!   custom allocator.
//! * **Every match runs on the interpreter** under [`Limits::MATCH`], [`Limits::DEPTH`] and
//!   [`Limits::HEAP_KIB`]. The match limit counts each backtracking step, and every pattern
//!   compiles with `PCRE2_NO_AUTO_POSSESS` so that PCRE2 does not make a repeat possessive
//!   on its own. Hitting a limit is a [`MatchError`], never a panic and never "no match".
//! * The limits do not bound the CPU time of every call. A possessive repeat, an atomic
//!   group or a lookaround that holds a repeat of one character or class scans its run
//!   inside one counted step, and PCRE2 resets the count at each start offset. Such a
//!   pattern can still cost time quadratic in the subject length within the limits.
//! * The JIT is opt-in ([`Options::jit`]). Its match limit does not count every step of
//!   every loop (overlapping greedy repetitions can backtrack quadratically without touching
//!   it), so it does not bound CPU time on its own. When on, a JIT attempt runs under
//!   [`Limits::JIT_MATCH`] and a [`Limits::JIT_STACK`] byte stack, uses the JIT only if
//!   PCRE2 really produced JIT code (`PCRE2_INFO_JITSIZE > 0`), and redoes the call on the
//!   interpreter when the JIT gives up or this thread's JIT stack cannot be built, so a
//!   give-up ends in the interpreter's result or limit error. A pattern that sets
//!   `(*LIMIT_DEPTH=…)` or `(*LIMIT_HEAP=…)` in its leading verbs gets no JIT code: the JIT
//!   ignores both limits. JIT code is not part of [`Regex::compiled_size`];
//!   a host that bounds it adds up [`Regex::jit_size`]. A pattern with a variable-length
//!   lookbehind runs on the interpreter even with the JIT on: PCRE2's JIT cuts the subject
//!   short at the assertion point there and disagrees with the interpreter
//!   (slopvac-8l4.3.99).
//! * [`Regex::find_all`] follows Python's `re.finditer`: an empty match may follow a
//!   non-empty one, but not another empty match at the same position.

mod ffi;
mod items;
mod version;

use std::ops::{ControlFlow, Range};
use std::sync::Arc;

pub use items::SlowShape;
pub use version::{VersionError, ensure_supported_version, linked_version};

use pcre2_sys::{
    PCRE2_AUTO_CALLOUT, PCRE2_CASELESS, PCRE2_ERROR_BACKSLASH_C_CALLER_DISABLED,
    PCRE2_ERROR_CALLOUT, PCRE2_ERROR_DEPTHLIMIT, PCRE2_ERROR_HEAP_FAILED, PCRE2_ERROR_HEAPLIMIT,
    PCRE2_ERROR_JIT_STACKLIMIT, PCRE2_ERROR_MATCHLIMIT, PCRE2_ERROR_NOMATCH, PCRE2_ERROR_NOMEMORY,
    PCRE2_ERROR_PARENTHESES_NEST_TOO_DEEP, PCRE2_INFO_BACKREFMAX, PCRE2_INFO_MAXLOOKBEHIND,
    PCRE2_NEVER_BACKSLASH_C, PCRE2_NO_AUTO_POSSESS, PCRE2_NO_START_OPTIMIZE, PCRE2_UCP, PCRE2_UTF,
};

use ffi::{Code, Contexts, Engine, ExecError, MatchData};

/// Resource limits for one [`Regex`].
///
/// The interpreter limits bound the work and memory of a single `pcre2_match` call. The
/// JIT limits bound the JIT attempt that precedes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Interpreter match limit: calls of the internal `match()` function.
    pub match_limit: u32,
    /// Interpreter backtracking depth limit.
    pub depth_limit: u32,
    /// Interpreter heap limit in KiB (PCRE2's default is about 20 GB).
    pub heap_limit_kib: u32,
    /// JIT match limit, used only when the JIT is on. It counts differently from the
    /// interpreter's and does not bound CPU time, so reaching it only triggers the
    /// interpreter retry.
    pub jit_match_limit: u32,
    /// Maximum JIT stack size in bytes.
    pub jit_stack_bytes: usize,
}

impl Limits {
    /// Interpreter match limit of the policy.
    pub const MATCH: u32 = 10_000_000;
    /// Interpreter depth limit of the policy.
    pub const DEPTH: u32 = 10_000_000;
    /// Interpreter heap limit of the policy: 256 MiB.
    pub const HEAP_KIB: u32 = 256 * 1024;
    /// JIT match limit of the policy.
    pub const JIT_MATCH: u32 = 100_000;
    /// JIT stack size of the policy: 8 MiB.
    pub const JIT_STACK: usize = 8 * 1024 * 1024;

    /// The slopvac policy, used by [`Regex::new`].
    pub const POLICY: Self = Self {
        match_limit: Self::MATCH,
        depth_limit: Self::DEPTH,
        heap_limit_kib: Self::HEAP_KIB,
        jit_match_limit: Self::JIT_MATCH,
        jit_stack_bytes: Self::JIT_STACK,
    };
}

impl Default for Limits {
    fn default() -> Self {
        Self::POLICY
    }
}

/// Maximum pattern length in bytes. Longer patterns fail with [`CompileError::TooLong`].
pub const MAX_PATTERN_BYTES: usize = 64 * 1024;
/// Maximum nesting depth of parentheses (PCRE2's default, set explicitly).
pub const PARENS_NEST_LIMIT: u32 = 250;
/// Maximum length of a variable-length lookbehind branch (PCRE2's default, set explicitly).
pub const MAX_VAR_LOOKBEHIND: u32 = 255;

/// Compile options. UTF mode is always on; the JIT is off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    caseless: bool,
    ucp: bool,
    jit: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self::new()
    }
}

impl Options {
    /// Case-sensitive, no Unicode properties for `\d`, `\w` and POSIX classes, no JIT.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            caseless: false,
            ucp: false,
            jit: false,
        }
    }

    /// Try to JIT-compile the pattern (off by default). The JIT is faster, and a call it gives
    /// up on runs again on the interpreter under its limits (see the crate docs). Patterns
    /// with a variable-length lookbehind, or that set a depth or heap limit in their leading
    /// verbs, stay on the interpreter.
    #[must_use]
    pub const fn jit(mut self, on: bool) -> Self {
        self.jit = on;
        self
    }

    /// Match case-insensitively.
    #[must_use]
    pub const fn caseless(mut self, on: bool) -> Self {
        self.caseless = on;
        self
    }

    /// Make `\d`, `\s`, `\w` and POSIX classes use Unicode properties (`PCRE2_UCP`).
    #[must_use]
    pub const fn ucp(mut self, on: bool) -> Self {
        self.ucp = on;
        self
    }

    fn bits(self) -> u32 {
        // `\C` matches one byte, so in UTF mode a match could start or end inside a
        // character and break every caller that slices a `&str`. Never allow it.
        //
        // The match limit counts backtracking steps (pcre2api, "The match limit"), and a
        // possessive repeat of one character or class scans its whole run inside one step.
        // Auto-possessification (pcre2api, `PCRE2_NO_AUTO_POSSESS`) turns a repeat such as
        // the second `[a-z]*` of `^[a-z]*[a-z]*[!?]` possessive by itself. That pattern then
        // costs about n steps but n²/2 characters, and on 256 KB it ran 25.7 s without
        // reaching the limit. With the option off, every character that repeat gives back
        // is a counted step, on the interpreter and in the JIT code alike.
        let mut bits = PCRE2_UTF | PCRE2_NEVER_BACKSLASH_C | PCRE2_NO_AUTO_POSSESS;
        if self.caseless {
            bits |= PCRE2_CASELESS;
        }
        if self.ucp {
            bits |= PCRE2_UCP;
        }
        bits
    }
}

/// A pattern failed to compile.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CompileError {
    /// PCRE2 rejected the pattern.
    #[error("{message} (at pattern offset {offset})")]
    Syntax {
        /// PCRE2's error text.
        message: String,
        /// Byte offset in the pattern where PCRE2 gave up.
        offset: usize,
    },
    /// The pattern is longer than [`MAX_PATTERN_BYTES`].
    #[error("pattern is {len} bytes, over the limit of {max}")]
    TooLong {
        /// Length of the pattern in bytes.
        len: usize,
        /// The limit, [`MAX_PATTERN_BYTES`].
        max: usize,
    },
    /// Parentheses nest deeper than [`PARENS_NEST_LIMIT`].
    #[error("parentheses nest deeper than {limit} levels (at pattern offset {offset})")]
    TooDeeplyNested {
        /// The limit, [`PARENS_NEST_LIMIT`].
        limit: u32,
        /// Byte offset in the pattern where PCRE2 gave up.
        offset: usize,
    },
    /// The pattern uses `\C`, which matches a single byte and so can split a character.
    #[error("`\\C` (match one byte) is not allowed (at pattern offset {offset})")]
    BackslashC {
        /// Byte offset in the pattern where PCRE2 found it.
        offset: usize,
    },
    /// PCRE2 could not allocate memory to compile the pattern.
    #[error("PCRE2 ran out of memory compiling the pattern")]
    OutOfMemory,
    /// The linked PCRE2 is older than the policy minimum.
    #[error(transparent)]
    Version(#[from] VersionError),
}

/// A match did not finish. The document is incomplete, not clean.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MatchError {
    /// The interpreter exceeded its match limit.
    #[error("match limit of {limit} exceeded")]
    MatchLimit {
        /// The limit that was hit.
        limit: u32,
    },
    /// The interpreter exceeded its backtracking depth limit.
    #[error("depth limit of {limit} exceeded")]
    DepthLimit {
        /// The limit that was hit.
        limit: u32,
    },
    /// The interpreter exceeded its heap limit.
    #[error("heap limit of {kib} KiB exceeded")]
    HeapLimit {
        /// The limit that was hit, in KiB.
        kib: u32,
    },
    /// A [`MeteredRegex`] search spent the [`WorkMeter`] it was given.
    #[error("work budget of {limit} units exceeded")]
    WorkBudget {
        /// The units the meter allowed.
        limit: u64,
    },
    /// PCRE2 could not allocate memory for a match.
    #[error("PCRE2 ran out of memory")]
    OutOfMemory,
    /// PCRE2 reported offsets that are not usable on the subject. Not expected for
    /// patterns without `\K` inside lookarounds.
    #[error("PCRE2 returned offsets outside the subject")]
    InvalidOffsets,
    /// Any other PCRE2 matching error.
    #[error("{message} (PCRE2 error {code})")]
    Engine {
        /// PCRE2's negative error code.
        code: i32,
        /// PCRE2's error text.
        message: String,
    },
}

impl MatchError {
    /// Whether the error is a resource limit, as opposed to an engine fault.
    #[must_use]
    pub fn is_limit(&self) -> bool {
        matches!(
            self,
            Self::MatchLimit { .. } | Self::DepthLimit { .. } | Self::HeapLimit { .. }
        )
    }
}

/// One match of [`Regex::find_all_with_groups`]: its range, and the range of each group the
/// caller asked for, in the order asked.
pub type GroupMatch = (Range<usize>, Vec<Option<Range<usize>>>);

/// Capture groups of one match: group 0 is the whole match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Captures(Vec<Option<Range<usize>>>);

impl Captures {
    /// Byte range of group `index`, or `None` if it is unset or out of range.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<Range<usize>> {
        self.0.get(index).cloned().flatten()
    }

    /// Number of groups including group 0.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Always false: a match has at least group 0.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A compiled pattern. Cloning is cheap and shares the compiled code.
#[derive(Clone, Debug)]
pub struct Regex {
    code: Arc<Code>,
    limits: Limits,
    #[cfg(feature = "test-support")]
    jit_skipped_for_lookbehind: bool,
}

impl Regex {
    /// Compile `pattern` under [`Limits::POLICY`].
    pub fn new(pattern: &str, options: Options) -> Result<Self, CompileError> {
        Self::with_limits(pattern, options, Limits::POLICY)
    }

    /// Compile `pattern` under custom limits. Lower limits make the limit paths testable.
    pub fn with_limits(
        pattern: &str,
        options: Options,
        limits: Limits,
    ) -> Result<Self, CompileError> {
        Self::compile(pattern, options.bits(), options.jit, limits)
    }

    /// Compile `pattern` with the PCRE2 option `bits`, trying the JIT when `jit` is set.
    fn compile(pattern: &str, bits: u32, jit: bool, limits: Limits) -> Result<Self, CompileError> {
        ensure_supported_version()?;
        if pattern.len() > MAX_PATTERN_BYTES {
            return Err(CompileError::TooLong {
                len: pattern.len(),
                max: MAX_PATTERN_BYTES,
            });
        }
        let bounds = ffi::CompileBounds {
            max_pattern_bytes: MAX_PATTERN_BYTES,
            parens_nest_limit: PARENS_NEST_LIMIT,
            max_var_lookbehind: MAX_VAR_LOOKBEHIND,
        };
        let (code, probe_error) = compile_code(jit, bounds, |bounds, jit| {
            Code::compile(pattern, bits, bounds, jit)
        })
        .map_err(|f| compile_error(&f))?;
        // Only the `test-support` seam reads why the probe failed.
        #[cfg(not(feature = "test-support"))]
        let _ = probe_error;
        Ok(Self {
            code: Arc::new(code),
            limits,
            #[cfg(feature = "test-support")]
            jit_skipped_for_lookbehind: probe_error.is_some_and(|f| {
                f.code == pcre2_sys::PCRE2_ERROR_MAX_VAR_LOOKBEHIND_EXCEEDED.cast_signed()
            }),
        })
    }

    /// Size in bytes of the compiled pattern, as `PCRE2_INFO_SIZE` reports it. JIT code is not
    /// counted. A host that bounds the work of loading patterns adds this up.
    #[must_use]
    pub fn compiled_size(&self) -> usize {
        self.code.compiled_size()
    }

    /// Whether the pattern might match an empty string, as `PCRE2_INFO_MATCHEMPTY` reports
    /// it; true when PCRE2 does not answer. A pattern that `\K` ends can still give an empty
    /// match when this is false.
    #[must_use]
    pub fn may_match_empty(&self) -> bool {
        self.code.may_match_empty()
    }

    /// Whether the pattern has JIT code (false on targets without a JIT).
    #[must_use]
    pub fn is_jit(&self) -> bool {
        self.code.is_jit()
    }

    /// Size in bytes of the JIT code, as `PCRE2_INFO_JITSIZE` reports it, or zero for a
    /// pattern that runs on the interpreter. A host that bounds JIT memory adds this up.
    #[must_use]
    pub fn jit_size(&self) -> usize {
        if self.code.is_jit() {
            self.code.jit_size()
        } else {
            0
        }
    }

    /// Whether [`Options::jit`] requested the JIT and the pattern runs on the interpreter
    /// because it has a variable-length lookbehind. False without a JIT request. The answer
    /// does not depend on whether the target has a JIT. A test seam: it exists only with the
    /// `test-support` feature.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn jit_skipped_for_lookbehind(&self) -> bool {
        self.jit_skipped_for_lookbehind
    }

    /// Whether the pattern matches anywhere in `subject`.
    pub fn is_match(&self, subject: &str) -> Result<bool, MatchError> {
        self.run(|re, data, contexts| re.search(subject, 0, false, data, contexts, None))
    }

    /// The first match.
    pub fn find(&self, subject: &str) -> Result<Option<Range<usize>>, MatchError> {
        Ok(self.captures(subject)?.and_then(|c| c.get(0)))
    }

    /// The first match with all its capture groups.
    pub fn captures(&self, subject: &str) -> Result<Option<Captures>, MatchError> {
        self.run(|re, data, contexts| {
            if !re.search(subject, 0, false, data, contexts, None)? {
                return Ok(None);
            }
            let groups = (0..data.group_count())
                .map(|index| span(subject, data.group(index)))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Some(Captures(groups)))
        })
    }

    /// Every non-overlapping match left to right, with Python `re.finditer` semantics.
    pub fn find_all(&self, subject: &str) -> Result<Vec<Range<usize>>, MatchError> {
        let mut matches = Vec::new();
        self.for_each_match(subject, |found| matches.push(found))?;
        Ok(matches)
    }

    /// The index of the capture group that `name` names, for [`Captures::get`] and
    /// [`Regex::find_all_with_groups`], or `None` when no group has that name or several groups
    /// share it.
    #[must_use]
    pub fn group_index(&self, name: &str) -> Option<usize> {
        self.code
            .group_number(name)
            .and_then(|n| usize::try_from(n).ok())
    }

    /// Every non-overlapping match left to right, as [`Regex::find_all`] finds them, each with
    /// the range of each group of `groups`, by index: `None` for an unset group or an index
    /// past the pattern's groups. Only group 0 and `groups` are read out of each match, so a
    /// pattern's other groups cost no memory however many matches the subject has.
    pub fn find_all_with_groups(
        &self,
        subject: &str,
        groups: &[usize],
    ) -> Result<Vec<GroupMatch>, MatchError> {
        let mut matches = Vec::new();
        self.scan(subject, |data, found| {
            let ranges = groups
                .iter()
                .map(|&index| span(subject, data.group(index)))
                .collect::<Result<Vec<_>, _>>()?;
            matches.push((found, ranges));
            Ok(())
        })?;
        Ok(matches)
    }

    /// Hand each non-overlapping match, left to right with Python `re.finditer` semantics, to
    /// `f` as it is found, so a caller that counts the matches keeps none of them. The scan
    /// holds this thread's contexts while `f` runs, so `f` must not search.
    pub fn for_each_match(
        &self,
        subject: &str,
        mut f: impl FnMut(Range<usize>),
    ) -> Result<(), MatchError> {
        self.scan(subject, |_, found| {
            f(found);
            Ok(())
        })
    }

    /// Hand the match data and group 0 of each non-overlapping match, left to right with
    /// Python `re.finditer` semantics, to `f`. `f` must not search.
    fn scan(
        &self,
        subject: &str,
        mut f: impl FnMut(&MatchData, Range<usize>) -> Result<(), MatchError>,
    ) -> Result<(), MatchError> {
        self.run(|re, data, contexts| {
            let mut position = 0;
            let mut not_empty = false;
            while position <= subject.len() {
                if !re.search(subject, position, not_empty, data, contexts, None)? {
                    break;
                }
                let found = span(subject, data.group(0))?.ok_or(MatchError::InvalidOffsets)?;
                // A match starting before `position` (only possible through `\K` in a
                // lookaround) would stop the loop making progress.
                if found.start < position {
                    return Err(MatchError::InvalidOffsets);
                }
                position = found.end;
                not_empty = found.is_empty();
                f(data, found)?;
            }
            Ok(())
        })
    }

    /// Allocate match data and fetch this thread's contexts, then run `f`.
    fn run<R>(
        &self,
        f: impl FnOnce(&Self, &mut MatchData, &Contexts) -> Result<R, MatchError>,
    ) -> Result<R, MatchError> {
        let mut data = MatchData::new(&self.code).ok_or(MatchError::OutOfMemory)?;
        ffi::with_contexts(self.limits, |contexts| f(self, &mut data, contexts))
            .ok_or(MatchError::OutOfMemory)?
    }

    /// One search from `start`. `Ok(true)` means group 0 and the others are in `data`. With
    /// `meter`, every callout of the call is charged to it, the JIT attempt's and the
    /// interpreter's redo alike, and a spent meter is [`MatchError::WorkBudget`].
    fn search(
        &self,
        subject: &str,
        start: usize,
        not_empty_at_start: bool,
        data: &mut MatchData,
        contexts: &Contexts,
        mut meter: Option<&mut CallMeter<'_>>,
    ) -> Result<bool, MatchError> {
        let engine = if self.code.is_jit() {
            Engine::Jit
        } else {
            Engine::Interpreter
        };
        let call = |data: &mut MatchData, engine, meter: Option<&mut CallMeter<'_>>| {
            ffi::exec(
                &self.code,
                subject,
                start,
                not_empty_at_start,
                data,
                contexts,
                engine,
                meter.map(CallMeter::begin_call),
            )
        };
        let interpreter = |data: &mut MatchData, meter| {
            call(data, Engine::Interpreter, meter).map_err(|e| match e {
                ExecError::BadOffset => MatchError::InvalidOffsets,
                // Only a JIT call builds JIT parts.
                ExecError::JitUnavailable => MatchError::OutOfMemory,
            })
        };
        let rc = match call(data, engine, meter.as_deref_mut()) {
            // The JIT budget or stack ran out. Redo the call on the interpreter, which
            // has its own CPU, depth and heap bounds; only those can fail from here on.
            Ok(rc)
                if engine == Engine::Jit
                    && (rc == PCRE2_ERROR_JIT_STACKLIMIT || rc == PCRE2_ERROR_MATCHLIMIT) =>
            {
                interpreter(data, meter.as_deref_mut())?
            }
            Ok(rc) => rc,
            // This thread has no JIT stack or context (an allocation failed): the
            // interpreter's context is already built, so the call runs there.
            Err(ExecError::JitUnavailable) => interpreter(data, meter.as_deref_mut())?,
            Err(ExecError::BadOffset) => return Err(MatchError::InvalidOffsets),
        };
        if let Some(meter) = meter
            && (rc == PCRE2_ERROR_CALLOUT || meter.meter.is_spent())
        {
            return Err(MatchError::WorkBudget {
                limit: meter.meter.limit,
            });
        }
        self.classify(rc)
    }

    fn classify(&self, rc: i32) -> Result<bool, MatchError> {
        match rc {
            rc if rc > 0 => Ok(true),
            PCRE2_ERROR_NOMATCH => Ok(false),
            PCRE2_ERROR_NOMEMORY => Err(MatchError::OutOfMemory),
            PCRE2_ERROR_MATCHLIMIT => Err(MatchError::MatchLimit {
                limit: self.limits.match_limit,
            }),
            PCRE2_ERROR_DEPTHLIMIT => Err(MatchError::DepthLimit {
                limit: self.limits.depth_limit,
            }),
            PCRE2_ERROR_HEAPLIMIT => Err(MatchError::HeapLimit {
                kib: self.limits.heap_limit_kib,
            }),
            code => Err(MatchError::Engine {
                code,
                message: ffi::error_message(code),
            }),
        }
    }
}

/// A budget of search work, in units, that the searches of a [`MeteredRegex`] spend. One meter
/// can span many searches, of many patterns, so a host bounds the work of a whole document
/// across every start position of every call.
///
/// A search is charged one unit at each callout, plus one more for each eight capture groups
/// (the JIT copies the capture vector at each callout), plus the bytes the subject position
/// moved since the last callout of the same match attempt, plus the advance charge of the item
/// after the callout (see the `items` module). Each call is also charged the bytes from its
/// start offset to the end of its match, or to the end of the subject when it finds none: the
/// advance from one start position to the next, which PCRE2 makes between callouts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkMeter {
    used: u64,
    limit: u64,
}

impl WorkMeter {
    /// A meter that allows `limit` units.
    #[must_use]
    pub const fn new(limit: u64) -> Self {
        Self { used: 0, limit }
    }

    /// The units spent so far, at most one charge past the limit.
    #[must_use]
    pub const fn used(&self) -> u64 {
        self.used
    }

    /// The units the meter allows.
    #[must_use]
    pub const fn limit(&self) -> u64 {
        self.limit
    }

    /// Whether the searches spent more than the limit.
    #[must_use]
    pub const fn is_spent(&self) -> bool {
        self.used > self.limit
    }

    /// Take `units`; false once the meter is spent.
    const fn charge(&mut self, units: u64) -> bool {
        self.used = self.used.saturating_add(units);
        !self.is_spent()
    }
}

/// The meter of one `pcre2_match` call: the document's [`WorkMeter`], the item charges of the
/// pattern, and where the current match attempt stands. The match callout in `ffi` calls
/// [`Self::on_callout`].
pub(crate) struct CallMeter<'a> {
    meter: &'a mut WorkMeter,
    items: &'a items::ItemCharges,
    per_callout: u64,
    /// The start of the current match attempt, `None` before the first callout of a call.
    attempt: Option<usize>,
    /// The subject position at the last callout of the attempt.
    last: usize,
}

impl CallMeter<'_> {
    /// Ready the meter for a new `pcre2_match` call, whose first callout starts an attempt.
    const fn begin_call(&mut self) -> &mut Self {
        self.attempt = None;
        self
    }

    /// Charge one callout at `position` of the attempt that starts at `start`, before the item
    /// at `item` in the pattern, `item_length` bytes long, with the capture offsets `captures`
    /// of the callout block ([`items::backreference_units`]). False once the meter is spent,
    /// which abandons the match. It must not panic: PCRE2 calls it through C.
    pub(crate) fn on_callout(
        &mut self,
        start: usize,
        position: usize,
        item: usize,
        item_length: usize,
        subject_length: usize,
        captures: &[usize],
    ) -> bool {
        if self.attempt != Some(start) {
            self.attempt = Some(start);
            self.last = start;
        }
        let moved = position.abs_diff(self.last) as u64;
        self.last = position;
        let at = items::Position {
            current: position,
            subject_length,
        };
        let ahead = self.items.units(item, item_length, at, captures);
        self.meter
            .charge(self.per_callout.saturating_add(moved).saturating_add(ahead))
    }
}

/// A compiled pattern whose searches spend a [`WorkMeter`], so the work of every search of a
/// document is bounded however the pattern backtracks or retries across start positions.
///
/// It compiles with `PCRE2_AUTO_CALLOUT`, which puts a callout before every item, with
/// `PCRE2_NO_START_OPTIMIZE`, so that PCRE2 reads no text outside a callout to find or skip a
/// start position (the first and required code unit scans of `pcre2_match.c`), and with the
/// JIT requested. A pattern the JIT refuses with a callout in it, such as an assertion
/// condition after an automatic callout (`PCRE2_ERROR_JIT_UNSUPPORTED`), runs on the
/// interpreter, which calls the same meter, as do the patterns [`Options::jit`] keeps there.
/// The match, depth, heap and JIT-stack limits of [`Limits::POLICY`] still hold: they bound
/// memory, which the meter does not.
#[derive(Clone, Debug)]
pub struct MeteredRegex {
    regex: Regex,
    items: Arc<items::ItemCharges>,
    per_callout: u64,
    slow: Option<SlowShape>,
    calls_group: bool,
    holds_script_run: bool,
    holds_grapheme_cluster: bool,
}

impl MeteredRegex {
    /// Compile `pattern` with `options`, the JIT on, and a callout before every item.
    ///
    /// # Errors
    /// As [`Regex::new`].
    pub fn new(pattern: &str, options: Options) -> Result<Self, CompileError> {
        let bits = options.bits() | PCRE2_AUTO_CALLOUT | PCRE2_NO_START_OPTIMIZE;
        let regex = Regex::compile(pattern, bits, true, Limits::POLICY)?;
        // Without an answer, every `\` and number counts as a backreference and every
        // lookbehind may walk back to the subject start: more charge, never less.
        let facts = items::PatternFacts {
            backref_max: regex
                .code
                .info_u32(PCRE2_INFO_BACKREFMAX)
                .unwrap_or(u32::MAX),
            max_lookbehind: regex
                .code
                .info_u32(PCRE2_INFO_MAXLOOKBEHIND)
                .unwrap_or(u32::MAX),
        };
        // Each lookbehind, compiled alone without callouts, reports how far it reaches back.
        let bounds = ffi::CompileBounds {
            max_pattern_bytes: MAX_PATTERN_BYTES,
            parens_nest_limit: PARENS_NEST_LIMIT,
            max_var_lookbehind: MAX_VAR_LOOKBEHIND,
        };
        let measure = |text: &[u8]| {
            let text = std::str::from_utf8(text).ok()?;
            let code = Code::compile(text, options.bits(), bounds, false).ok()?;
            code.info_u32(PCRE2_INFO_MAXLOOKBEHIND)
        };
        let text = pattern.as_bytes();
        let analysis = items::analyse(text, &items::split_items(text), facts, &measure);
        let per_callout = 1 + u64::from(regex.code.capture_count() / 8);
        Ok(Self {
            regex,
            items: Arc::new(items::ItemCharges::new(text, facts, analysis.lookbehinds)),
            per_callout,
            slow: analysis.slow,
            calls_group: analysis.calls_group,
            holds_script_run: analysis.holds_script_run,
            holds_grapheme_cluster: analysis.holds_grapheme_cluster,
        })
    }

    /// Size in bytes of the compiled pattern, as [`Regex::compiled_size`] reports it.
    #[must_use]
    pub fn compiled_size(&self) -> usize {
        self.regex.compiled_size()
    }

    /// Whether the pattern has JIT code.
    #[must_use]
    pub fn is_jit(&self) -> bool {
        self.regex.is_jit()
    }

    /// Size in bytes of the JIT code, as [`Regex::jit_size`] reports it.
    #[must_use]
    pub fn jit_size(&self) -> usize {
        self.regex.jit_size()
    }

    /// As [`Regex::may_match_empty`].
    #[must_use]
    pub fn may_match_empty(&self) -> bool {
        self.regex.may_match_empty()
    }

    /// The first shape of the pattern whose search work can grow fast with the subject: a
    /// nested repeat or a backreference. The meter bounds it either way.
    #[must_use]
    pub const fn slow_shape(&self) -> Option<SlowShape> {
        self.slow
    }

    /// Whether the pattern calls a group: a recursion such as `(?R)` or a subroutine call such
    /// as `(?1)`, `(?&name)` or `\g<name>`. The meter does not charge the walk of the open
    /// recursion frames that PCRE2 does at a call made inside another call (`OP_RECURSE`,
    /// `pcre2_match.c`), which grows with the depth of the calls. A host that compiles
    /// authored patterns refuses these.
    #[must_use]
    pub const fn calls_group(&self) -> bool {
        self.calls_group
    }

    /// Whether the pattern holds a script run: `(*sr:…)`, `(*script_run:…)`, `(*asr:…)` or
    /// `(*atomic_script_run:…)`. The meter does not charge the rescan of the run that PCRE2
    /// does each time the match leaves the group (`PRIV(script_run)`), which can grow with the
    /// square of the subject. A host that compiles authored patterns refuses these.
    #[must_use]
    pub const fn holds_script_run(&self) -> bool {
        self.holds_script_run
    }

    /// Whether the pattern matches an extended grapheme cluster with `\X`. The meter does not
    /// charge the cluster that `\X` reads before the next callout (`pcre2_extuni.c`), which has
    /// no length limit. A host that compiles authored patterns refuses these.
    #[must_use]
    pub const fn holds_grapheme_cluster(&self) -> bool {
        self.holds_grapheme_cluster
    }

    /// Hand each non-overlapping match, left to right with Python `re.finditer` semantics, to
    /// `f`, charging the work of every call to `meter`. A `Break` from `f` stops the scan and
    /// is returned. The scan releases this thread's contexts before each call of `f`, so `f`
    /// may search again.
    ///
    /// # Errors
    /// [`MatchError::WorkBudget`] once `meter` is spent, or any other [`MatchError`].
    pub fn try_for_each_match<B>(
        &self,
        subject: &str,
        meter: &mut WorkMeter,
        mut f: impl FnMut(Range<usize>) -> ControlFlow<B>,
    ) -> Result<ControlFlow<B>, MatchError> {
        let spent = |meter: &WorkMeter| MatchError::WorkBudget {
            limit: meter.limit(),
        };
        let mut data = MatchData::new(&self.regex.code).ok_or(MatchError::OutOfMemory)?;
        let mut position = 0;
        let mut not_empty = false;
        while position <= subject.len() {
            let mut call = CallMeter {
                meter: &mut *meter,
                items: &self.items,
                per_callout: self.per_callout,
                attempt: None,
                last: 0,
            };
            let hit = ffi::with_contexts(self.regex.limits, |contexts| {
                self.regex.search(
                    subject,
                    position,
                    not_empty,
                    &mut data,
                    contexts,
                    Some(&mut call),
                )
            })
            .ok_or(MatchError::OutOfMemory)??;
            let found = if hit {
                Some(span(subject, data.group(0))?.ok_or(MatchError::InvalidOffsets)?)
            } else {
                None
            };
            // The call moves its start position at most to the end of its match, or to the end
            // of the subject when it found none.
            let scanned = found.as_ref().map_or(subject.len(), |r| r.end);
            if !meter.charge(scanned.saturating_sub(position).max(1) as u64) {
                return Err(spent(meter));
            }
            let Some(found) = found else {
                break;
            };
            // A match starting before `position` (only possible through `\K` in a
            // lookaround) would stop the loop making progress.
            if found.start < position {
                return Err(MatchError::InvalidOffsets);
            }
            position = found.end;
            not_empty = found.is_empty();
            if let ControlFlow::Break(b) = f(found) {
                return Ok(ControlFlow::Break(b));
            }
        }
        Ok(ControlFlow::Continue(()))
    }
}

/// The subject bytes that the start-of-match searches of the PCRE2 interpreter read on this
/// thread since the last call, which clears the count. Those searches skip ahead to the first
/// code unit or the required code unit of a pattern with `memchr`. A test counts their work
/// with this instead of a clock. A test seam: it exists only with the `test-support` feature.
#[cfg(feature = "test-support")]
#[must_use]
pub fn take_start_scan_bytes() -> usize {
    ffi::take_scan_count()
}

/// Turn PCRE2 byte offsets into a range, checking they are ordered, inside the subject and
/// both on character boundaries, so callers can slice with them without panicking.
///
/// With `\C` refused at compile time, PCRE2 consumes whole characters and every offset is
/// on a boundary. The check stays as defence in depth against a PCRE2 construct that would
/// break that, and reports [`MatchError::InvalidOffsets`] instead of letting a caller panic.
fn span(
    subject: &str,
    offsets: Option<(usize, usize)>,
) -> Result<Option<Range<usize>>, MatchError> {
    count_group_read();
    let Some((start, end)) = offsets else {
        return Ok(None);
    };
    if start <= end && subject.is_char_boundary(start) && subject.is_char_boundary(end) {
        Ok(Some(start..end))
    } else {
        Err(MatchError::InvalidOffsets)
    }
}

#[cfg(feature = "test-support")]
thread_local! {
    /// Capture-group ranges read out of match data on this thread.
    static GROUP_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The capture-group ranges, group 0 included, read out of match data on this thread so far.
/// A test searches and reads the difference to see that a search copies only the groups its
/// caller asked for. A test seam: it exists only with the `test-support` feature.
#[cfg(feature = "test-support")]
#[doc(hidden)]
#[must_use]
pub fn group_reads() -> usize {
    GROUP_READS.get()
}

#[cfg(feature = "test-support")]
fn count_group_read() {
    GROUP_READS.set(GROUP_READS.get() + 1);
}

#[cfg(not(feature = "test-support"))]
const fn count_group_read() {}

/// Compile through `compile`, which takes the bounds and whether to JIT. Without the JIT this
/// is one compile under `bounds`. With the JIT, the first compile sets the
/// variable-lookbehind cap to zero. It succeeds only for a pattern with no variable-length
/// lookbehind, and that bytecode gets the JIT. If it fails for any reason, such as a
/// variable-length lookbehind, a syntax error or no memory, a second compile under `bounds`
/// runs without the JIT and reports the real error, if any.
///
/// Patterns with a variable-length lookbehind run on the interpreter (slopvac-8l4.3.99). In
/// PCRE2 10.46, and on PCRE2's development branch as of 2026-12, the JIT moves the subject
/// end to the assertion point inside a lookbehind with a variable-length branch
/// (`end_block_size` and `find_vreverse` in `pcre2_jit_compile.c`). The interpreter keeps
/// the real end and checks that the branch ends at the assertion point. So `$`, `\z`, `\b`,
/// lookaheads and possessive or atomic items inside the lookbehind give the JIT a different
/// answer: `(?<=a?$)` on `" "` matches at offset 0 with the JIT only, although `$` does not
/// hold there. Fixed-length lookbehinds compile to other code and keep the JIT.
///
/// Returns the compiled code and, when the fallback ran, the error of the zero-cap compile.
fn compile_code<C, E>(
    jit: bool,
    bounds: ffi::CompileBounds,
    mut compile: impl FnMut(ffi::CompileBounds, bool) -> Result<C, E>,
) -> Result<(C, Option<E>), E> {
    let mut probe_error = None;
    if jit {
        let probe = ffi::CompileBounds {
            max_var_lookbehind: 0,
            ..bounds
        };
        match compile(probe, true) {
            Ok(code) => return Ok((code, None)),
            Err(e) => probe_error = Some(e),
        }
    }
    Ok((compile(bounds, false)?, probe_error))
}

/// Map a PCRE2 compile failure to a typed error.
fn compile_error(failure: &ffi::CompileFailure) -> CompileError {
    let code = failure.code;
    if code == PCRE2_ERROR_NOMEMORY || code == PCRE2_ERROR_HEAP_FAILED.cast_signed() {
        CompileError::OutOfMemory
    } else if code == PCRE2_ERROR_PARENTHESES_NEST_TOO_DEEP.cast_signed() {
        CompileError::TooDeeplyNested {
            limit: PARENS_NEST_LIMIT,
            offset: failure.offset,
        }
    } else if code == PCRE2_ERROR_BACKSLASH_C_CALLER_DISABLED.cast_signed() {
        CompileError::BackslashC {
            offset: failure.offset,
        }
    } else {
        CompileError::Syntax {
            message: ffi::error_message(code),
            offset: failure.offset,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcre2_sys::PCRE2_ERROR_MAX_VAR_LOOKBEHIND_EXCEEDED;

    const BOUNDS: ffi::CompileBounds = ffi::CompileBounds {
        max_pattern_bytes: MAX_PATTERN_BYTES,
        parens_nest_limit: PARENS_NEST_LIMIT,
        max_var_lookbehind: MAX_VAR_LOOKBEHIND,
    };

    /// What the fake compile returned, and the probe error when the fallback ran.
    type Decision = Result<(&'static str, Option<i32>), i32>;

    /// Run `compile_code` with a fake compiler that answers the zero-cap probe with
    /// `probe` and the normal compile with `normal`. Returns the result and every call as
    /// `(max_var_lookbehind, jit)`.
    fn decide(
        jit: bool,
        probe: Result<(), i32>,
        normal: Result<(), i32>,
    ) -> (Decision, Vec<(u32, bool)>) {
        let mut calls = Vec::new();
        let result = compile_code(jit, BOUNDS, |bounds, jit| {
            calls.push((bounds.max_var_lookbehind, jit));
            assert_eq!(bounds.max_pattern_bytes, BOUNDS.max_pattern_bytes);
            assert_eq!(bounds.parens_nest_limit, BOUNDS.parens_nest_limit);
            if bounds.max_var_lookbehind == 0 {
                probe.map(|()| "probe")
            } else {
                normal.map(|()| "normal")
            }
        });
        (result, calls)
    }

    #[test]
    fn a_successful_probe_is_the_jit_compile_and_the_only_one() {
        let (result, calls) = decide(true, Ok(()), Ok(()));
        assert_eq!(result, Ok(("probe", None)));
        assert_eq!(calls, [(0, true)]);
    }

    #[test]
    fn any_probe_failure_falls_back_to_a_normal_compile_without_the_jit() {
        for code in [
            PCRE2_ERROR_MAX_VAR_LOOKBEHIND_EXCEEDED.cast_signed(),
            PCRE2_ERROR_NOMEMORY,
            PCRE2_ERROR_HEAP_FAILED.cast_signed(),
            PCRE2_ERROR_PARENTHESES_NEST_TOO_DEEP.cast_signed(),
        ] {
            let (result, calls) = decide(true, Err(code), Ok(()));
            assert_eq!(result, Ok(("normal", Some(code))), "probe error {code}");
            assert_eq!(
                calls,
                [(0, true), (MAX_VAR_LOOKBEHIND, false)],
                "probe error {code}"
            );
        }
    }

    #[test]
    fn a_failed_fallback_returns_its_own_error_not_the_probe_error() {
        let probe = PCRE2_ERROR_MAX_VAR_LOOKBEHIND_EXCEEDED.cast_signed();
        let normal = PCRE2_ERROR_PARENTHESES_NEST_TOO_DEEP.cast_signed();
        let (result, calls) = decide(true, Err(probe), Err(normal));
        assert_eq!(result, Err(normal));
        assert_eq!(calls, [(0, true), (MAX_VAR_LOOKBEHIND, false)]);
    }

    #[test]
    fn without_the_jit_there_is_no_probe() {
        let (result, calls) = decide(false, Ok(()), Ok(()));
        assert_eq!(result, Ok(("normal", None)));
        assert_eq!(calls, [(MAX_VAR_LOOKBEHIND, false)]);
    }

    #[test]
    fn allocation_failures_are_out_of_memory_not_syntax_errors() {
        for code in [PCRE2_ERROR_NOMEMORY, PCRE2_ERROR_HEAP_FAILED.cast_signed()] {
            let failure = ffi::CompileFailure { code, offset: 0 };
            assert_eq!(compile_error(&failure), CompileError::OutOfMemory);
        }
    }

    #[test]
    fn a_match_that_runs_out_of_memory_is_out_of_memory() {
        let re = Regex::new("a", Options::new()).unwrap();
        assert_eq!(
            re.classify(PCRE2_ERROR_NOMEMORY),
            Err(MatchError::OutOfMemory)
        );
    }
}
