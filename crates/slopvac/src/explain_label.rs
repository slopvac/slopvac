//! The labels `lint --explain-config` prints for the values of the path settings
//! (docs/contract/config.md, section 1.4.1).
//!
//! The configured string is classified once, from the string as configured and the resolved
//! path, into one of four disjoint classes:
//!
//! - a recognized URL, with a scheme and a non-empty written authority and no ambiguity, prints
//!   its scheme and host as the WHATWG parser of the `url` crate spells them, then the fixed suffix [`PATH_SUFFIX`]
//!   when it has a path. No port, user-info, path segment, query or fragment reaches the label,
//!   so a numeric password that a parser could read as a port never shows;
//! - an ambiguous or rejected value prints [`REDACTED`]: a drive prefix with `://` anywhere
//!   after it, `@`, `?`, `#`, `%` or a control character outside a recognized URL, and anything
//!   that is neither a clean URL nor a clean path;
//! - a clean path whose resolved physical path lies outside the project root prints
//!   [`EXTERNAL`], with no file name;
//! - a clean path confirmed inside the root prints its alias, the path relative to the root,
//!   when every character is in [`alias_char`]. Any other alias prints [`REDACTED`].
//!
//! A value whose labelling panics also prints [`REDACTED`]. Every label passes
//! [`DisplayLabel::checked`], which refuses a URL delimiter, a second `://` and control
//! characters, so a future classifier bug cannot print user-info, a query or a nested URL.
//!
//! The renderers of both output forms take a [`ShownSettings`], which only this module builds.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};

use serde_json::Value;
use slopvac_config::{ConfigSource, Explained, LoadedConfig};
use slopvac_fs::{EXTERNAL, display_under_root, lexical_normalize, resolve_physical};

use crate::redact;

/// The label of an ambiguous or rejected value.
pub(crate) const REDACTED: &str = "<redacted>";

/// What a URL label shows in place of its path.
const PATH_SUFFIX: &str = "/...";

/// The characters no value may hold outside a recognized URL, and no label may hold:
/// user-info, query, fragment and percent-encoding.
const REFUSED: [char; 4] = ['@', '?', '#', '%'];

/// The settings whose values are file paths (`schemas/v3/config.schema.json`).
const PATH_SETTINGS: [&str; 2] = ["terms.files", "terms.blocklists"];

/// What a configured path-setting string is, decided on the string as configured.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Configured {
    /// A URL with a scheme and a host, written as `<scheme>://`, with no whitespace, control
    /// character, backslash or bare `%`, and an authority with no `?` or `#` before its last
    /// `@`. Only these fields reach a label.
    Url {
        scheme: String,
        host: String,
        has_path: bool,
    },
    /// A path: a Windows drive path, or text that the URL parser reads as relative, with no
    /// `://`, `@`, `?`, `#`, `%` or control character.
    Path,
    /// Anything else.
    Ambiguous,
}

impl Configured {
    fn of(raw: &str) -> Self {
        if raw.contains(char::is_control) {
            return Self::Ambiguous;
        }
        // A drive prefix also parses as a one-letter scheme, so it is decided first, and any
        // `://` after it rejects it before the path is accepted.
        if has_drive_prefix(raw) {
            return if clean_path(raw) {
                Self::Path
            } else {
                Self::Ambiguous
            };
        }
        match url::Url::parse(raw) {
            Ok(url) if clean_url(raw, &url) => Self::Url {
                scheme: url.scheme().to_owned(),
                host: url.host_str().unwrap_or_default().to_owned(),
                has_path: !matches!(url.path(), "" | "/"),
            },
            Err(url::ParseError::RelativeUrlWithoutBase) if clean_path(raw) => Self::Path,
            _ => Self::Ambiguous,
        }
    }
}

/// Whether `raw` starts with a Windows drive: a letter, `:`, then `/` or `\`.
fn has_drive_prefix(raw: &str) -> bool {
    let mut chars = raw.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(letter), Some(':'), Some('/' | '\\')) if letter.is_ascii_alphabetic()
    )
}

/// Whether `raw`, read as a path, holds no `://`, URL delimiter or control character.
fn clean_path(raw: &str) -> bool {
    !raw.contains("://") && !raw.contains(REFUSED) && !raw.contains(char::is_control)
}

/// Whether `raw`, which parses as `url`, is a URL with no ambiguity: a host, written as
/// `<scheme>://` (the parser also accepts `https:host` and `https:\\host`), no whitespace,
/// control character or backslash (the parser drops or rewrites them), no `%` outside a
/// percent-encoded byte, and no `?` or `#`
/// before the last `@` of the written authority, where the user-info could hold them
/// (`redact::redact_url_value`).
fn clean_url(raw: &str, url: &url::Url) -> bool {
    if !url.has_authority() || url.host_str().is_none_or(str::is_empty) {
        return false;
    }
    if raw.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\')
        || has_bare_percent(raw)
    {
        return false;
    }
    let lead = url.scheme().len() + 3;
    let written = raw
        .get(..lead)
        .is_some_and(|head| head.eq_ignore_ascii_case(&format!("{}://", url.scheme())));
    let Some(after) = raw.get(lead..).filter(|_| written) else {
        return false;
    };
    // The parser skips extra slashes (`https:///x` reads `x` as the host), so a host it shows
    // may be a written path segment. Only a non-empty written authority is unambiguous.
    if after.starts_with(['/', '?', '#']) {
        return false;
    }
    let authority = &after[..after.find('/').unwrap_or(after.len())];
    !authority
        .rsplit_once('@')
        .is_some_and(|(before, _)| before.contains(['?', '#']))
}

/// Whether `raw` holds a `%` that two hexadecimal digits do not follow, which the parser keeps
/// as written.
fn has_bare_percent(raw: &str) -> bool {
    raw.match_indices('%').any(|(at, _)| {
        raw.as_bytes()
            .get(at + 1..at + 3)
            .is_none_or(|hex| !hex.iter().all(u8::is_ascii_hexdigit))
    })
}

/// Whether `c` may appear in an in-root alias; `/` and `\` separate its components.
fn alias_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ' ' | '-' | '/' | '\\')
}

/// The printed form of one path-setting value: a fixed label, or an in-root alias.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DisplayLabel(String);

impl DisplayLabel {
    /// The label of a recognized URL: `<scheme>://<host>`, then [`PATH_SUFFIX`] with a path.
    pub(crate) fn url(scheme: &str, host: &str, has_path: bool) -> Self {
        let suffix = if has_path { PATH_SUFFIX } else { "" };
        Self::checked(&format!("{scheme}://{host}{suffix}"))
    }

    /// The label of an ambiguous or rejected value.
    pub(crate) fn redacted() -> Self {
        Self(REDACTED.to_owned())
    }

    /// The label of a path that resolves outside the project root.
    pub(crate) fn external() -> Self {
        Self::checked(EXTERNAL)
    }

    /// The label of a path confirmed inside the project root: `alias`, when it is not empty
    /// and every character is in [`alias_char`], or [`REDACTED`].
    pub(crate) fn in_root(alias: &str) -> Self {
        if !alias.is_empty() && alias.chars().all(alias_char) {
            Self::checked(alias)
        } else {
            Self::redacted()
        }
    }

    /// The label of `raw`, a value configured in a file under `base`, for a project at `root`.
    /// A panic while labelling yields [`REDACTED`], and the panic hook prints nothing for it.
    fn of(raw: &str, base: &Path, root: &Path) -> Self {
        let _guard = Guard::enter();
        catch_unwind(AssertUnwindSafe(|| Self::build(raw, base, root)))
            .unwrap_or_else(|_| Self::redacted())
    }

    fn build(raw: &str, base: &Path, root: &Path) -> Self {
        #[cfg(test)]
        maybe_panic();
        match Configured::of(raw) {
            Configured::Url {
                scheme,
                host,
                has_path,
            } => Self::url(&scheme, &host, has_path),
            Configured::Path => Self::path(raw, base, root),
            Configured::Ambiguous => Self::redacted(),
        }
    }

    /// The label `text`, or [`REDACTED`] when it holds `@`, `?`, `#`, `%`, more than one `://`
    /// or a control character. The class constructors never build such a label; the check
    /// catches a bug.
    fn checked(text: &str) -> Self {
        if text.contains(REFUSED)
            || text.matches("://").nth(1).is_some()
            || text.contains(char::is_control)
        {
            Self::redacted()
        } else {
            Self(text.to_owned())
        }
    }

    /// A path value: its alias when it resolves inside `root` and is written under it,
    /// [`EXTERNAL`] when it resolves outside it or cannot be placed, and [`REDACTED`] when it
    /// lies inside only through a link.
    fn path(raw: &str, base: &Path, root: &Path) -> Self {
        let cwd = std::env::current_dir().unwrap_or_default();
        let absolute = |p: &Path| -> PathBuf {
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                cwd.join(p)
            }
        };
        let configured = absolute(&base.join(raw));
        let root = absolute(root);
        let inside = match (resolve_physical(&configured), resolve_physical(&root)) {
            (Some(path), Some(root)) => is_under(&path, &root),
            _ => false,
        };
        if !inside {
            return Self::external();
        }
        let (lexical, lexical_root) = (lexical_normalize(&configured), lexical_normalize(&root));
        if is_under(&lexical, &lexical_root) {
            Self::in_root(&display_under_root(&lexical, &lexical_root))
        } else {
            // Inside only through a link: the relative form would come from the resolved path.
            Self::redacted()
        }
    }

    /// The label as text.
    #[cfg(test)]
    fn as_str(&self) -> &str {
        &self.0
    }

    fn into_json(self) -> Value {
        Value::String(self.0)
    }
}

/// Whether `path` is `root` or below it, with no `..` left between them.
fn is_under(path: &Path, root: &Path) -> bool {
    path.strip_prefix(root)
        .is_ok_and(|rel| !matches!(rel.components().next(), Some(Component::ParentDir)))
}

/// The `--explain-config` settings of one input with every value redacted: the only input of
/// the text and the JSON renderer.
#[derive(Debug)]
pub(crate) struct ShownSettings(Vec<Explained>);

impl ShownSettings {
    /// Redact `explained`, the settings resolved under `config`. Each path-setting string,
    /// final or replaced, becomes a [`DisplayLabel`]. Every other string loses the user-info,
    /// query and fragment of a URL it holds.
    pub(crate) fn new(mut explained: Vec<Explained>, config: &LoadedConfig) -> Self {
        for entry in &mut explained {
            let is_path = PATH_SETTINGS.contains(&entry.path.as_str());
            shown(&mut entry.value, is_path.then_some((&entry.source, config)));
            for replaced in &mut entry.overridden {
                shown(
                    &mut replaced.value,
                    is_path.then_some((&replaced.source, config)),
                );
            }
        }
        Self(explained)
    }

    /// The redacted settings.
    pub(crate) fn as_slice(&self) -> &[Explained] {
        &self.0
    }
}

/// Redact one value. With `path`, the origin of a path setting, a string becomes its label.
fn shown(value: &mut Value, path: Option<(&ConfigSource, &LoadedConfig)>) {
    match value {
        Value::String(text) => match path {
            Some((source, config)) => {
                let base = source.file.as_deref().map_or_else(
                    || config.root.clone(),
                    |file| {
                        config
                            .root
                            .join(file)
                            .parent()
                            .map_or_else(|| config.root.clone(), Path::to_path_buf)
                    },
                );
                *value = DisplayLabel::of(text, &base, &config.root).into_json();
            }
            None => *text = redact_text(text),
        },
        Value::Array(items) => items.iter_mut().for_each(|v| shown(v, path)),
        Value::Object(map) => map.values_mut().for_each(|v| shown(v, path)),
        _ => {}
    }
}

/// A string that starts with a scheme is one URL and loses its user-info, query and fragment;
/// a URL inside a longer string keeps only its scheme, host and port.
fn redact_text(text: &str) -> String {
    // A value that starts with a scheme is one URL, whatever it holds after the scheme, so its
    // query and fragment always go. A value with whitespace is also a longer value, so a URL
    // inside it is shortened as well.
    let one_url = redact::leading_scheme_len(text).is_some();
    let mut out = text.to_owned();
    if one_url {
        out = redact::strip_url_userinfo(&redact::redact_url_value(&out));
    }
    if !one_url || out.contains(char::is_whitespace) {
        out = redact::redact_embedded_urls(&out);
    }
    out
}

thread_local! {
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// Restores the depth on every exit path, including an unwind.
struct Guard;

impl Guard {
    fn enter() -> Self {
        DEPTH.with(|d| d.set(d.get().saturating_add(1)));
        Self
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

/// Whether the current thread is labelling an `--explain-config` path value. A panic there is
/// caught and shown as `<redacted>`, so a panic hook prints nothing for it: the panic message
/// can hold the configured value.
#[must_use]
pub fn panic_is_contained() -> bool {
    DEPTH.with(|d| d.get() > 0)
}

#[cfg(test)]
thread_local! {
    static INJECT_PANIC: Cell<bool> = const { Cell::new(false) };
}

/// Panics once after a test sets `INJECT_PANIC` on this thread.
#[cfg(test)]
fn maybe_panic() {
    let injected = INJECT_PANIC.with(|f| f.replace(false));
    assert!(
        !injected,
        "injected panic with https://user:REDACT_ME@host/x"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn label(raw: &str) -> String {
        let root = Path::new("/nonexistent-slopvac-root");
        DisplayLabel::of(raw, root, root).as_str().to_owned()
    }

    /// The label of each class, with the inputs of every security review round of
    /// slopvac-8l4.23.209 and PR #1669 (r1 and r2 included) by name. The project root does not
    /// exist, so every clean path is external.
    #[rstest::rstest]
    #[case::url(
        "https://user:REDACT_ME@example.test/list.toml",
        "https://example.test/..."
    )]
    #[case::query_after_slash(
        "https://example.test/list.toml?token=prefix/REDACT_ME",
        "https://example.test/..."
    )]
    #[case::fragment(
        "https://example.test/a/b/list.toml#REDACT_ME",
        "https://example.test/..."
    )]
    #[case::port_is_dropped("https://example.test:8443/list.toml", "https://example.test/...")]
    #[case::default_port("https://example.test:443/list.toml", "https://example.test/...")]
    #[case::no_path("https://user:REDACT_ME@example.test", "https://example.test")]
    #[case::root_path("https://example.test/?q=REDACT_ME", "https://example.test")]
    #[case::numeric_password("https://user:43210@example.test:8443", "https://example.test")]
    #[case::nested_authority_last(
        "https://outer.test/https://user:REDACT_ME@inner.test",
        "https://outer.test/..."
    )]
    #[case::nested_authority_with_path(
        "https://outer.test/web/https://user:REDACT_ME@inner.test/list.toml",
        "https://outer.test/..."
    )]
    #[case::percent_in_path("https://example.test/list%20one.toml", "https://example.test/...")]
    #[case::r2_numeric_password_before_query("https://user:43210?x@example.test", REDACTED)]
    #[case::port_holds_secret("https://user:REDACT_ME?x@example.test", REDACTED)]
    #[case::fragment_before_at("https://example.test#REDACT_ME@x/list.toml", REDACTED)]
    #[case::mailto("mailto:reader@example.test?subject=REDACT_ME", REDACTED)]
    #[case::colon_name("link:?token=prefix/REDACT_ME", REDACTED)]
    #[case::text_before_url("aé https://demo:REDACT_ME@example.test/list.toml", REDACTED)]
    #[case::climb_into_url("../back/https://demo:REDACT_ME@example.test/list.toml", REDACTED)]
    #[case::opaque_host_with_percent("lists://archive%/list.toml", REDACTED)]
    #[case::one_letter_scheme("x://user:REDACT_ME@example.test/list.toml", REDACTED)]
    #[case::drive_letter_authority("C://user:REDACT_ME@example.test/list.toml", REDACTED)]
    #[case::drive_double_slash("C://drafts/notes.toml", REDACTED)]
    #[case::r2_drive_path_then_url(
        "C:/https://example.test/list.toml?token=prefix/REDACT_ME",
        REDACTED
    )]
    #[case::drive_backslash_then_url("C:\\https://example.test/REDACT_ME", REDACTED)]
    #[case::drive_path_with_fragment("C:\\drafts\\notes#draft.toml", REDACTED)]
    #[case::scheme_without_slashes("https:example.test/REDACT_ME", REDACTED)]
    #[case::backslash_authority("https:\\\\example.test\\REDACT_ME", REDACTED)]
    #[case::tab_in_host("https://exa\tmple.test/list.toml", REDACTED)]
    #[case::leading_space(" https://example.test/list.toml", REDACTED)]
    #[case::empty_host("file:///etc/REDACT_ME/list.toml", REDACTED)]
    #[case::r3_https_empty_authority("https:///REDACT_ME/list.toml", REDACTED)]
    #[case::r3_http_empty_authority("http:///REDACT_ME", REDACTED)]
    #[case::r3_four_slashes("https:////REDACT_ME", REDACTED)]
    #[case::r3_no_slashes("https:REDACT_ME/y", REDACTED)]
    #[case::query_in_path("my notes?draft.toml", REDACTED)]
    #[case::external_name_with_at("/etc/OUTSIDE-DIR/user:REDACT_ME@host", REDACTED)]
    #[case::absolute_path("/etc/OUTSIDE-DIR/abs.toml", "<external>")]
    #[case::drive_path_in_root("C:/drafts/REDACT_ME.toml", REDACTED)]
    #[case::climb_only("..", "<external>")]
    fn a_value_is_labelled_from_its_class(#[case] raw: &str, #[case] want: &str) {
        assert_eq!(label(raw), want);
    }

    /// A numeric password that the WHATWG parser reads as a port, when a `?` ends the authority
    /// before the `@`, and an ordinary port: no label shows a port or a digit of either.
    #[rstest::rstest]
    #[case::r2_numeric_password_before_query("https://user:43210?x@example.test")]
    #[case::r2_numeric_password_before_query_with_a_port(
        "https://user:43210?x@example.test:8443/list.toml"
    )]
    #[case::numeric_password("https://user:43210@example.test")]
    #[case::numeric_password_and_port("https://user:43210@example.test:8443/list.toml")]
    fn no_label_shows_a_port_or_a_numeric_password(#[case] raw: &str) {
        let got = label(raw);
        assert!(!got.contains(|c: char| c.is_ascii_digit()), "{got}");
        assert!(!got.contains("example.test:"), "{got}");
    }

    #[rstest::rstest]
    #[case("C:\\dir\\f.toml", Configured::Path)]
    #[case("C:/dir/f.toml", Configured::Path)]
    #[case("1:/x", Configured::Path)]
    #[case("C:\\drafts\\notes#draft.toml", Configured::Ambiguous)]
    #[case("c:/x?y", Configured::Ambiguous)]
    #[case("C:notes", Configured::Ambiguous)]
    #[case("C://drafts/notes.toml", Configured::Ambiguous)]
    #[case("C:///drafts/notes.toml", Configured::Ambiguous)]
    #[case(
        "C:/https://example.test/list.toml?token=prefix/REDACT_ME",
        Configured::Ambiguous
    )]
    #[case("C:/dir/x://y", Configured::Ambiguous)]
    #[case("x://user:REDACT_ME@example.test/list.toml", Configured::Ambiguous)]
    #[case("https://user:43210?x@example.test", Configured::Ambiguous)]
    #[case(
        "HTTPS://user:43210@example.test:8443/list.toml",
        Configured::Url { scheme: "https".to_owned(), host: "example.test".to_owned(), has_path: true }
    )]
    fn a_value_is_classified_before_any_path_work(#[case] raw: &str, #[case] want: Configured) {
        assert_eq!(Configured::of(raw), want);
    }

    #[rstest::rstest]
    #[case::at("sub/user@host.toml")]
    #[case::query("my notes?draft.toml")]
    #[case::fragment("my notes#v2.toml")]
    #[case::percent("lists/archive%/list.toml")]
    #[case::second_scheme("https://outer.test/https://inner.test")]
    #[case::control("lists/in\u{1b}[2J.toml")]
    fn a_label_with_a_url_delimiter_is_refused(#[case] text: &str) {
        assert_eq!(DisplayLabel::checked(text).as_str(), REDACTED);
    }

    #[rstest::rstest]
    #[case::url("https://example.test/...")]
    #[case::external(EXTERNAL)]
    #[case::path("lists/in.toml")]
    fn a_label_with_no_url_delimiter_is_kept(#[case] text: &str) {
        assert_eq!(DisplayLabel::checked(text).as_str(), text);
    }

    #[rstest::rstest]
    #[case::slash("lists/in.toml", "lists/in.toml")]
    #[case::backslash("lists\\in.toml", "lists\\in.toml")]
    #[case::space_and_dash("my notes/a_b-c.toml", "my notes/a_b-c.toml")]
    #[case::root(".", ".")]
    #[case::colon("C:/drafts/notes.toml", REDACTED)]
    #[case::plus("lists/a+b.toml", REDACTED)]
    #[case::tilde("lists/~old.toml", REDACTED)]
    #[case::non_ascii("lists/é.toml", REDACTED)]
    #[case::empty("", REDACTED)]
    fn an_in_root_alias_shows_only_with_allowed_characters(
        #[case] alias: &str,
        #[case] want: &str,
    ) {
        assert_eq!(DisplayLabel::in_root(alias).as_str(), want);
    }

    #[test]
    fn the_class_labels_are_the_contract_text() {
        assert_eq!(
            DisplayLabel::url("https", "example.test", true).as_str(),
            "https://example.test/..."
        );
        assert_eq!(
            DisplayLabel::url("https", "example.test", false).as_str(),
            "https://example.test"
        );
        assert_eq!(DisplayLabel::external().as_str(), "<external>");
        assert_eq!(DisplayLabel::redacted().as_str(), "<redacted>");
    }

    /// The file-system setup of a labelled value, made under `outer`, which holds the project
    /// in `proj/` and a directory outside it in `outside/`.
    #[cfg(unix)]
    #[derive(Debug, Clone, Copy)]
    enum Setup {
        /// The value names a file that exists, at the path the operating system reads.
        File(&'static str),
        /// `proj/<name>` is a link to `outside/`.
        LinkOut(&'static str),
        /// `outer/back` is a link to `proj/inside/`, so `../back/...` lies inside.
        LinkBackIn,
        /// `proj/alias` is a link to the file `proj/<target>`.
        Alias(&'static str),
    }

    #[cfg(unix)]
    impl Setup {
        fn make(self, outer: &Path) -> std::io::Result<()> {
            use std::os::unix::fs::symlink;
            let proj = outer.join("proj");
            let file = |path: &Path| -> std::io::Result<()> {
                std::fs::create_dir_all(path.parent().unwrap_or(&proj))?;
                std::fs::write(path, "")
            };
            match self {
                Self::File(path) => file(&proj.join(path)),
                Self::LinkOut(name) => {
                    let link = proj.join(name);
                    std::fs::create_dir_all(link.parent().unwrap_or(&proj))?;
                    symlink(outer.join("outside"), link)
                }
                Self::LinkBackIn => {
                    std::fs::create_dir(proj.join("inside"))?;
                    symlink(proj.join("inside"), outer.join("back"))
                }
                Self::Alias(target) => {
                    file(&proj.join(target))?;
                    symlink(target, proj.join("alias"))
                }
            }
        }
    }

    /// The labels of path-setting values from every security review round of
    /// slopvac-8l4.23.209 and PR #1669, with the file system the value names in place. The
    /// label of a URL or an ambiguous value never depends on what its text names on disk.
    #[cfg(unix)]
    #[rstest::rstest]
    #[case::url_over_an_existing_collapsed_path(
        "https://user:REDACT_ME@example.test/list.toml",
        Setup::File("https:/user:REDACT_ME@example.test/list.toml"),
        "https://example.test/..."
    )]
    #[case::url_query_after_a_slash_under_an_outside_link(
        "https://example.test/list.toml?token=prefix/REDACT_ME",
        Setup::LinkOut("https:"),
        "https://example.test/..."
    )]
    #[case::url_with_user_info_and_no_path_under_an_outside_link(
        "https://user:REDACT_ME@example.test",
        Setup::LinkOut("https:"),
        "https://example.test"
    )]
    #[case::url_with_a_numeric_password_under_an_outside_link(
        "https://user:43210@example.test",
        Setup::LinkOut("https:"),
        "https://example.test"
    )]
    #[case::url_with_a_port_under_an_outside_link(
        "https://example.test:8443/list.toml",
        Setup::LinkOut("https:"),
        "https://example.test/..."
    )]
    #[case::nested_authority_over_an_existing_collapsed_path(
        "https://outer.test/https://user:REDACT_ME@inner.test",
        Setup::File("https:/outer.test/https:/user:REDACT_ME@inner.test"),
        "https://outer.test/..."
    )]
    #[case::r2_numeric_password_before_a_query_under_an_outside_link(
        "https://user:43210?x@example.test",
        Setup::LinkOut("https:"),
        REDACTED
    )]
    #[case::r2_drive_path_then_url_under_an_outside_link(
        "C:/https://example.test/list.toml?token=prefix/REDACT_ME",
        Setup::LinkOut("C:"),
        REDACTED
    )]
    #[case::one_letter_scheme_over_an_existing_collapsed_path(
        "x://user:REDACT_ME@example.test/list.toml",
        Setup::File("x:/user:REDACT_ME@example.test/list.toml"),
        REDACTED
    )]
    #[case::drive_double_slash_over_an_existing_path(
        "C://drafts/notes.toml",
        Setup::File("C:/drafts/notes.toml"),
        REDACTED
    )]
    #[case::plain_drive_slash_path_inside(
        "C:/drafts/notes.toml",
        Setup::File("C:/drafts/notes.toml"),
        REDACTED
    )]
    #[case::plain_drive_slash_path_under_an_outside_link(
        "C:/drafts/REDACT_ME.toml",
        Setup::LinkOut("C:"),
        "<external>"
    )]
    #[case::query_before_the_at_sign(
        "https://user:REDACT_ME?x@example.test",
        Setup::LinkOut("https:"),
        REDACTED
    )]
    #[case::colon_name_under_an_outside_link(
        "link:?token=prefix/REDACT_ME",
        Setup::LinkOut("link:?token=prefix"),
        REDACTED
    )]
    #[case::climb_into_the_project_through_a_link(
        "../back/https://demo:REDACT_ME@example.test/list.toml",
        Setup::LinkBackIn,
        REDACTED
    )]
    #[case::climb_into_the_project_through_a_link_as_a_path(
        "../back/list.toml",
        Setup::LinkBackIn,
        REDACTED
    )]
    #[case::bare_percent_host_over_an_existing_path(
        "lists://archive%/list.toml",
        Setup::File("lists:/archive%/list.toml"),
        REDACTED
    )]
    #[case::bare_percent_host_through_an_outside_link(
        "lists://archive%/list.toml",
        Setup::LinkOut("lists:/archive%"),
        REDACTED
    )]
    #[case::bare_percent_path_through_an_outside_link(
        "archive%/list.toml",
        Setup::LinkOut("archive%"),
        REDACTED
    )]
    #[case::path_through_an_outside_link(
        "link/REDACT_ME/list.toml",
        Setup::LinkOut("link"),
        "<external>"
    )]
    #[case::space_and_query("my notes?draft.toml", Setup::File("my notes?draft.toml"), REDACTED)]
    #[case::space_and_fragment("my notes#v2.toml", Setup::File("my notes#v2.toml"), REDACTED)]
    #[case::path_inside("lists/in.toml", Setup::File("lists/in.toml"), "lists/in.toml")]
    #[case::path_inside_outside_the_allowlist(
        "lists/a+REDACT_ME.toml",
        Setup::File("lists/a+REDACT_ME.toml"),
        REDACTED
    )]
    #[case::link_into_the_project("alias", Setup::Alias("lists:archive?old/list.toml"), "alias")]
    fn a_value_on_disk_is_labelled_from_its_class(
        #[case] raw: &str,
        #[case] setup: Setup,
        #[case] want: &str,
    ) -> std::io::Result<()> {
        let outer = tempfile::tempdir()?;
        let outer = outer.path().canonicalize()?;
        let proj = outer.join("proj");
        std::fs::create_dir_all(outer.join("outside"))?;
        std::fs::create_dir(&proj)?;
        setup.make(&outer)?;
        assert_eq!(DisplayLabel::of(raw, &proj, &proj).as_str(), want);
        Ok(())
    }

    /// A path setting of a config that the project extends from outside its root, final and
    /// replaced: the base of a relative value is the extended file's directory, so the value
    /// shows as external, and a URL or `mailto:` value takes the same label as in the project.
    #[test]
    fn a_path_setting_of_an_external_extended_config_is_labelled()
    -> Result<(), Box<dyn std::error::Error>> {
        let outer = tempfile::tempdir()?;
        let outer = outer.path().canonicalize()?;
        let (proj, shared) = (outer.join("proj"), outer.join("shared"));
        std::fs::create_dir(&proj)?;
        std::fs::create_dir(&shared)?;
        std::fs::write(
            shared.join("base.toml"),
            "schema_version = 3\n[terms]\nfiles = [\"t.toml\", \"mailto:reader@example.test?subject=REDACT_ME\", \"https://u:REDACT_ME@example.test/a/b\"]\nblocklists = [\"t.toml\"]\n",
        )?;
        std::fs::write(
            proj.join("slopvac.toml"),
            "schema_version = 3\nextends = [\"../shared/base.toml\"]\n[terms]\nblocklists = [\"in.toml\"]\n",
        )?;
        let config =
            slopvac_config::load(&proj.join("slopvac.toml"), crate::lint_settings::presets())?;
        let resolved = crate::lint_settings::resolve(
            &config,
            Path::new("a.md"),
            &crate::lint_settings::DocumentLayers::default(),
            crate::lint_settings::presets(),
        );
        let shown = ShownSettings::new(resolved.explain(), &config);
        let entry = |key: &str| {
            shown
                .as_slice()
                .iter()
                .find(|e| e.path == key)
                .ok_or_else(|| format!("no `{key}` in {shown:?}"))
        };
        let files = entry("terms.files")?;
        assert_eq!(
            files.value,
            serde_json::json!(["<external>", REDACTED, "https://example.test/..."])
        );
        let blocklists = entry("terms.blocklists")?;
        assert_eq!(blocklists.value, serde_json::json!(["in.toml"]));
        let replaced: Vec<_> = blocklists.overridden.iter().map(|r| &r.value).collect();
        assert_eq!(replaced, [&serde_json::json!(["<external>"])]);
        let values: Vec<_> = shown
            .as_slice()
            .iter()
            .flat_map(|e| std::iter::once(&e.value).chain(e.overridden.iter().map(|r| &r.value)))
            .map(Value::to_string)
            .collect();
        assert!(!values.concat().contains("REDACT_ME"), "{values:?}");
        assert!(!values.concat().contains("shared"), "{values:?}");
        Ok(())
    }

    #[test]
    fn a_panic_while_labelling_is_redacted_and_contained() {
        INJECT_PANIC.with(|f| f.set(true));
        let hook = std::panic::take_hook();
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&seen);
        std::panic::set_hook(Box::new(move |_| {
            flag.store(panic_is_contained(), std::sync::atomic::Ordering::SeqCst);
        }));
        let got = label("notes.toml");
        std::panic::set_hook(hook);
        assert_eq!(got, REDACTED);
        assert!(seen.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!panic_is_contained());
    }

    /// User-info, query and fragment text, with percent-encoded bytes and digits, so a
    /// password can be a number.
    fn sensitive() -> impl Strategy<Value = String> {
        proptest::string::string_regex("([A-Za-z0-9._~-]|%[0-9A-F]{2}){1,12}").expect("a regex")
    }

    /// A scheme: a special one, or any other of two or more characters, so it is never a
    /// drive letter. `file` is left out: it allows no port or user-info.
    fn scheme() -> impl Strategy<Value = String> {
        prop_oneof![
            Just("https".to_owned()),
            Just("http".to_owned()),
            Just("ftp".to_owned()),
            Just("wss".to_owned()),
            proptest::string::string_regex("[a-z][a-z0-9+.-]{1,8}").expect("a regex"),
        ]
        .prop_filter("not file", |s| s != "file")
    }

    /// A host name whose labels start with a letter and hold no hyphen, so none reads as an
    /// IPv4 number or a punycode label.
    fn host() -> impl Strategy<Value = String> {
        proptest::string::string_regex("[a-z][a-z0-9]{0,10}(\\.[a-z][a-z0-9]{0,10}){0,3}")
            .expect("a regex")
    }

    /// A URL path, empty, plain, or ending in a nested URL with its own user-info.
    fn url_path() -> impl Strategy<Value = String> {
        let plain = || {
            proptest::string::string_regex(
                "(/[A-Za-z0-9]([A-Za-z0-9._~:@!$&'()*+,;=-]|%[0-9A-F]{2}){0,12}){0,4}",
            )
            .expect("a regex")
        };
        prop_oneof![
            plain(),
            (plain(), scheme(), sensitive(), host())
                .prop_map(|(p, s, secret, h)| format!("{p}/{s}://user:{secret}@{h}/list.toml")),
        ]
    }

    /// An absolute or climbing path below `outside/`: components with no separator, URL
    /// delimiter or control character, and never `.` or `..`.
    fn outside_components() -> impl Strategy<Value = Vec<String>> {
        let component =
            proptest::string::string_regex("[^/\\\\@?#%\\x00-\\x1f\\x7f\\x{80}-\\x{9f}]{1,12}")
                .expect("a regex")
                .prop_filter("not a dot component", |c| c != "." && c != "..");
        proptest::collection::vec(component, 1..5)
    }

    /// A text that is not a URL and holds `@`, `?`, `#`, `%` or a control character.
    fn ambiguous_text() -> impl Strategy<Value = String> {
        let prefix =
            proptest::string::string_regex("[A-Za-z0-9._ -]{0,8}(/[A-Za-z0-9._ -]{1,8}){0,3}")
                .expect("a regex");
        let delimiter = prop_oneof![
            proptest::sample::select(vec!['@', '?', '#', '%']),
            proptest::char::range('\u{0}', '\u{1f}'),
            Just('\u{7f}'),
        ];
        (prefix, delimiter, any::<String>()).prop_map(|(p, d, s)| format!("{p}{d}{s}"))
    }

    proptest! {
        #[test]
        fn any_recognized_url_is_labelled_with_its_scheme_and_host_only(
            scheme in scheme(),
            user in proptest::option::of(sensitive()),
            password in proptest::option::of(sensitive()),
            host in host(),
            port in proptest::option::of(any::<u16>()),
            path in url_path(),
            query in proptest::option::of(sensitive()),
            fragment in proptest::option::of(sensitive()),
        ) {
            let user_info = match (user, password) {
                (Some(u), Some(p)) => format!("{u}:{p}@"),
                (Some(u), None) => format!("{u}@"),
                (None, _) => String::new(),
            };
            let port = port.map(|p| format!(":{p}")).unwrap_or_default();
            let query = query.map(|q| format!("?q={q}/x")).unwrap_or_default();
            let fragment = fragment.map(|f| format!("#{f}")).unwrap_or_default();
            let raw = format!("{scheme}://{user_info}{host}{port}{path}{query}{fragment}");
            let suffix = if path.is_empty() { "" } else { PATH_SUFFIX };
            prop_assert_eq!(label(&raw), format!("{scheme}://{host}{suffix}"), "{}", raw);
        }

        #[test]
        fn any_path_outside_the_root_is_labelled_external(
            components in outside_components(),
            climb in any::<bool>(),
        ) {
            let outer = tempfile::tempdir().expect("a temporary directory");
            let outer = outer.path().canonicalize().expect("a canonical path");
            let proj = outer.join("proj");
            std::fs::create_dir(&proj).expect("the project directory");
            let below = components.join("/");
            let raw = if climb {
                format!("../outside/{below}")
            } else {
                format!("{}/outside/{below}", outer.display())
            };
            let got = DisplayLabel::of(&raw, &proj, &proj);
            prop_assert_eq!(got.as_str(), "<external>", "{}", raw);
        }

        #[test]
        fn any_text_with_an_ambiguous_character_is_redacted(raw in ambiguous_text()) {
            prop_assert_eq!(label(&raw), REDACTED, "{:?}", raw);
        }

        #[test]
        fn any_drive_prefix_with_a_scheme_separator_after_it_is_redacted(
            letter in proptest::char::range('A', 'Z'),
            separator in proptest::sample::select(vec!['/', '\\']),
            middle in any::<String>(),
            rest in any::<String>(),
        ) {
            let raw = format!("{letter}:{separator}{middle}://{rest}");
            prop_assert_eq!(label(&raw), REDACTED, "{:?}", raw);
        }

        #[test]
        fn labelling_any_text_does_not_panic(raw in any::<String>()) {
            let _ = DisplayLabel::build(&raw, Path::new("/nonexistent-slopvac-root"), Path::new("/nonexistent-slopvac-root"));
        }
    }
}
