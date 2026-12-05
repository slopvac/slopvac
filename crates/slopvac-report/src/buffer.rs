//! Writing formatted text into a `String`.

use std::fmt::{Arguments, Write as _};

/// Append `args` to `out`. A write into a `String` cannot fail, so this one place drops the
/// result, and no call site does.
pub(crate) fn put(out: &mut String, args: Arguments<'_>) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "`fmt::Write` for `String` never returns an error"
    )]
    let _ = out.write_fmt(args);
}
