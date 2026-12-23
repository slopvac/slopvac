//! The labels `lint --explain-config` prints for the values of the path settings
//! (docs/contract/config.md, section 1.4.1).
//!
//! The configured string is classified once, before any path work, into [`Configured`]. The
//! label is then built from the allowed fields of that class only and never from the resolved
//! path:
//!
//! - a URL keeps its scheme, host and last path segment, as the WHATWG parser of the `url`
//!   crate spells them, with no user-info, port, query or fragment;
//! - a path shows relative to the config root, or as `<external>/<file name>` outside it, where
//!   the file name is the last component of the configured path. The resolved physical path
//!   decides only which of the two applies;
//! - any other value, and a value whose labelling panics, shows as [`REDACTED`].
//!
//! The renderers of both output forms take a [`ShownSettings`], which only this module builds.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};

use serde_json::Value;
use slopvac_config::{ConfigSource, Explained, LoadedConfig};
use slopvac_fs::{EXTERNAL, display_under_root, lexical_normalize, resolve_physical};

use crate::redact;

/// The label of a value that is neither clearly a path nor clearly a URL with a host.
pub(crate) const REDACTED: &str = "<redacted>";

/// The settings whose values are file paths (`schemas/v3/config.schema.json`).
const PATH_SETTINGS: [&str; 2] = ["terms.files", "terms.blocklists"];

/// What a configured path-setting string is, decided on the string as configured.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Configured {
    /// A URL with a host, as parsed. Only these fields reach a label.
    Url {
        scheme: String,
        host: String,
        last_segment: String,
    },
    /// A file path: no scheme, or a Windows drive prefix.
    Path,
    /// A URL with no host, a malformed URL, or a path that holds `://`.
    Ambiguous,
}

impl Configured {
    fn of(raw: &str) -> Self {
        if has_drive_prefix(raw) {
            return Self::Path;
        }
        match url::Url::parse(raw) {
            Ok(url) => match (url.host_str(), url.path_segments()) {
                (Some(host), Some(mut segments)) if !host.is_empty() => Self::Url {
                    scheme: url.scheme().to_owned(),
                    host: host.to_owned(),
                    last_segment: segments.next_back().unwrap_or_default().to_owned(),
                },
                _ => Self::Ambiguous,
            },
            Err(url::ParseError::RelativeUrlWithoutBase) if !raw.contains("://") => Self::Path,
            Err(_) => Self::Ambiguous,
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

/// The printed form of one path-setting value, built from allowed fields only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DisplayLabel(String);

impl DisplayLabel {
    /// The label of `raw`, a value configured in a file under `base`, for a project at `root`.
    /// A panic while labelling yields [`REDACTED`], and the panic hook prints nothing for it.
    pub(crate) fn of(raw: &str, base: &Path, root: &Path) -> Self {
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
                last_segment,
            } => Self(format!("{scheme}://{host}/{last_segment}")),
            Configured::Path => Self::path(raw, base, root),
            Configured::Ambiguous => Self::redacted(),
        }
    }

    fn redacted() -> Self {
        Self(REDACTED.to_owned())
    }

    /// A path value: relative to `root` when it resolves inside it and is written under it,
    /// `<external>/<file name>` when it resolves outside it or cannot be placed.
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
            return Self::external(raw);
        }
        let (lexical, lexical_root) = (lexical_normalize(&configured), lexical_normalize(&root));
        if is_under(&lexical, &lexical_root) {
            Self(display_under_root(&lexical, &lexical_root))
        } else {
            // Inside only through a link: the relative form would come from the resolved path.
            Self::redacted()
        }
    }

    /// `<external>/<file name of the configured path>`, or `<external>` with no file name.
    fn external(raw: &str) -> Self {
        match lexical_normalize(Path::new(raw)).file_name() {
            Some(name) => Self(format!("{EXTERNAL}/{}", name.to_string_lossy())),
            None => Self(EXTERNAL.to_owned()),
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

    #[rstest::rstest]
    #[case::url(
        "https://user:REDACT_ME@example.test/list.toml",
        "https://example.test/list.toml"
    )]
    #[case::query_after_slash(
        "https://example.test/list.toml?token=prefix/REDACT_ME",
        "https://example.test/list.toml"
    )]
    #[case::fragment(
        "https://example.test/a/b/list.toml#REDACT_ME",
        "https://example.test/list.toml"
    )]
    #[case::port(
        "https://example.test:8443/list.toml",
        "https://example.test/list.toml"
    )]
    #[case::no_path("https://user:REDACT_ME@example.test", "https://example.test/")]
    #[case::percent_kept(
        "https://example.test/list%20one.toml",
        "https://example.test/list%20one.toml"
    )]
    #[case::port_holds_secret("https://user:REDACT_ME?x@example.test", REDACTED)]
    #[case::mailto("mailto:reader@example.test?subject=REDACT_ME", REDACTED)]
    #[case::colon_name("link:?token=prefix/REDACT_ME", REDACTED)]
    #[case::text_before_url("aé https://demo:REDACT_ME@example.test/list.toml", REDACTED)]
    #[case::climb_into_url("../back/https://demo:REDACT_ME@example.test/list.toml", REDACTED)]
    #[case::opaque_host("lists://archive%/list.toml", "lists://archive%/list.toml")]
    #[case::absolute_path("/etc/OUTSIDE-DIR/abs.toml", "<external>/abs.toml")]
    #[case::drive_slash("C://drafts/notes.toml", "C:/drafts/notes.toml")]
    #[case::climb_only("..", "<external>")]
    fn a_value_is_labelled_from_its_class(#[case] raw: &str, #[case] want: &str) {
        assert_eq!(label(raw), want);
    }

    #[rstest::rstest]
    #[case("C:\\drafts\\notes#draft.toml", Configured::Path)]
    #[case("c:/x?y", Configured::Path)]
    #[case("my notes?draft.toml", Configured::Path)]
    #[case("C:notes", Configured::Ambiguous)]
    #[case("1:/x", Configured::Path)]
    fn a_drive_prefix_or_a_scheme_free_value_is_a_path(
        #[case] raw: &str,
        #[case] want: Configured,
    ) {
        assert_eq!(Configured::of(raw), want);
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

    /// The sensitive parts of a URL: user-info, query and fragment, with percent-encoded text.
    fn sensitive() -> impl Strategy<Value = String> {
        proptest::string::string_regex("([A-Za-z0-9._~-]|%[0-9A-F]{2}){1,12}").expect("a regex")
    }

    proptest! {
        #[test]
        fn the_label_of_a_url_ignores_user_info_query_and_fragment(
            user in sensitive(),
            password in proptest::option::of(sensitive()),
            query in proptest::option::of(sensitive()),
            fragment in proptest::option::of(sensitive()),
        ) {
            let password = password.map(|p| format!(":{p}")).unwrap_or_default();
            let query = query.map(|q| format!("?q={q}/x")).unwrap_or_default();
            let fragment = fragment.map(|f| format!("#{f}")).unwrap_or_default();
            let raw = format!("https://{user}{password}@example.test/dir/list.toml{query}{fragment}");
            prop_assert_eq!(label(&raw), "https://example.test/list.toml");
        }

        #[test]
        fn labelling_any_text_does_not_panic(raw in any::<String>()) {
            let _ = DisplayLabel::build(&raw, Path::new("/nonexistent-slopvac-root"), Path::new("/nonexistent-slopvac-root"));
        }
    }
}
