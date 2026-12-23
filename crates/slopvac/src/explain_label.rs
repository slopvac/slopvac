//! The labels `lint --explain-config` prints for the values of the path settings
//! (docs/contract/config.md, section 1.4.1).
//!
//! The configured string is classified once, before any path work, into [`Configured`]. The
//! label is then built from the allowed fields of that class only and never from the resolved
//! path:
//!
//! - a URL keeps only its scheme, host and non-default port, as the WHATWG parser of the `url`
//!   crate spells them, then the fixed suffix [`PATH_SUFFIX`] when it has a path. No path
//!   segment, user-info, query or fragment reaches the label;
//! - a path shows relative to the config root, or as `<external>/<file name>` outside it, where
//!   the file name is the last component of the configured path. The resolved physical path
//!   decides only which of the two applies;
//! - any other value, and a value whose labelling panics, shows as [`REDACTED`].
//!
//! Every label passes [`DisplayLabel::checked`], which refuses text that holds a URL delimiter,
//! so a future classifier bug cannot print user-info, a query or a nested URL.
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

/// What a URL label shows in place of its path.
const PATH_SUFFIX: &str = "/...";

/// The characters no label may hold: user-info, query, fragment and percent-encoding.
const REFUSED: [char; 4] = ['@', '?', '#', '%'];

/// The settings whose values are file paths (`schemas/v3/config.schema.json`).
const PATH_SETTINGS: [&str; 2] = ["terms.files", "terms.blocklists"];

/// What a configured path-setting string is, decided on the string as configured.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Configured {
    /// A URL with a host, as parsed. Only these fields reach a label.
    Url {
        scheme: String,
        host: String,
        port: Option<u16>,
        has_path: bool,
    },
    /// A file path: no scheme, or a Windows drive prefix with no `//` after its colon.
    Path,
    /// A URL with no host, a malformed URL, a path that holds `://`, or a drive prefix that
    /// also reads as a URL with an authority, such as `C://host/x` or `x://user@host/x`.
    Ambiguous,
}

impl Configured {
    fn of(raw: &str) -> Self {
        let parsed = url::Url::parse(raw);
        if has_drive_prefix(raw) {
            // The first two characters are ASCII, so index 2 is a character boundary.
            let authority =
                raw[2..].starts_with("//") || parsed.as_ref().is_ok_and(url::Url::has_authority);
            return if authority {
                Self::Ambiguous
            } else {
                Self::Path
            };
        }
        match parsed {
            Ok(url) => match url.host_str() {
                Some(host) if !host.is_empty() => Self::Url {
                    scheme: url.scheme().to_owned(),
                    host: host.to_owned(),
                    port: url.port(),
                    has_path: !matches!(url.path(), "" | "/"),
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
                port,
                has_path,
            } => {
                let port = port.map(|p| format!(":{p}")).unwrap_or_default();
                let suffix = if has_path { PATH_SUFFIX } else { "" };
                Self::checked(format!("{scheme}://{host}{port}{suffix}"))
            }
            Configured::Path => Self::path(raw, base, root),
            Configured::Ambiguous => Self::redacted(),
        }
    }

    fn redacted() -> Self {
        Self(REDACTED.to_owned())
    }

    /// The label `text`, or [`REDACTED`] when it holds `@`, `?`, `#`, `%` or more than one
    /// `://`. A path label that holds one is refused too; for a URL label, which the
    /// classifier builds without them, the check catches a classifier bug.
    fn checked(text: String) -> Self {
        if text.contains(REFUSED) || text.matches("://").nth(1).is_some() {
            Self::redacted()
        } else {
            Self(text)
        }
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
            Self::checked(display_under_root(&lexical, &lexical_root))
        } else {
            // Inside only through a link: the relative form would come from the resolved path.
            Self::redacted()
        }
    }

    /// `<external>/<file name of the configured path>`, or `<external>` with no file name.
    fn external(raw: &str) -> Self {
        match lexical_normalize(Path::new(raw)).file_name() {
            Some(name) => Self::checked(format!("{EXTERNAL}/{}", name.to_string_lossy())),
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
    #[case::port("https://example.test:8443/list.toml", "https://example.test:8443/...")]
    #[case::default_port("https://example.test:443/list.toml", "https://example.test/...")]
    #[case::no_path("https://user:REDACT_ME@example.test", "https://example.test")]
    #[case::root_path("https://example.test/?q=REDACT_ME", "https://example.test")]
    #[case::nested_authority_last(
        "https://outer.test/https://user:REDACT_ME@inner.test",
        "https://outer.test/..."
    )]
    #[case::nested_authority_with_path(
        "https://outer.test/web/https://user:REDACT_ME@inner.test/list.toml",
        "https://outer.test/..."
    )]
    #[case::percent_in_path("https://example.test/list%20one.toml", "https://example.test/...")]
    #[case::port_holds_secret("https://user:REDACT_ME?x@example.test", REDACTED)]
    #[case::mailto("mailto:reader@example.test?subject=REDACT_ME", REDACTED)]
    #[case::colon_name("link:?token=prefix/REDACT_ME", REDACTED)]
    #[case::text_before_url("aé https://demo:REDACT_ME@example.test/list.toml", REDACTED)]
    #[case::climb_into_url("../back/https://demo:REDACT_ME@example.test/list.toml", REDACTED)]
    #[case::opaque_host_with_percent("lists://archive%/list.toml", REDACTED)]
    #[case::one_letter_scheme("x://user:REDACT_ME@example.test/list.toml", REDACTED)]
    #[case::drive_letter_authority("C://user:REDACT_ME@example.test/list.toml", REDACTED)]
    #[case::drive_double_slash("C://drafts/notes.toml", REDACTED)]
    #[case::absolute_path("/etc/OUTSIDE-DIR/abs.toml", "<external>/abs.toml")]
    #[case::external_name_with_at("/etc/OUTSIDE-DIR/user:REDACT_ME@host", REDACTED)]
    #[case::climb_only("..", "<external>")]
    fn a_value_is_labelled_from_its_class(#[case] raw: &str, #[case] want: &str) {
        assert_eq!(label(raw), want);
    }

    #[rstest::rstest]
    #[case("C:\\drafts\\notes#draft.toml", Configured::Path)]
    #[case("C:\\dir\\f.toml", Configured::Path)]
    #[case("C:/dir/f.toml", Configured::Path)]
    #[case("c:/x?y", Configured::Path)]
    #[case("my notes?draft.toml", Configured::Path)]
    #[case("C:notes", Configured::Ambiguous)]
    #[case("1:/x", Configured::Path)]
    #[case("C://drafts/notes.toml", Configured::Ambiguous)]
    #[case("x://user:REDACT_ME@example.test/list.toml", Configured::Ambiguous)]
    #[case("C:///drafts/notes.toml", Configured::Ambiguous)]
    fn a_drive_prefix_is_a_path_unless_an_authority_follows(
        #[case] raw: &str,
        #[case] want: Configured,
    ) {
        assert_eq!(Configured::of(raw), want);
    }

    #[rstest::rstest]
    #[case::at("sub/user@host.toml")]
    #[case::query("my notes?draft.toml")]
    #[case::fragment("my notes#v2.toml")]
    #[case::percent("lists/archive%/list.toml")]
    #[case::second_scheme("https://outer.test/https://inner.test")]
    fn a_label_with_a_url_delimiter_is_refused(#[case] text: &str) {
        assert_eq!(DisplayLabel::checked(text.to_owned()).as_str(), REDACTED);
    }

    #[rstest::rstest]
    #[case::url("https://example.test:8443/...")]
    #[case::path("lists/in.toml")]
    #[case::external("<external>/abs.toml")]
    fn a_label_with_no_url_delimiter_is_kept(#[case] text: &str) {
        assert_eq!(DisplayLabel::checked(text.to_owned()).as_str(), text);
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

    /// The labels of path-setting values from the security reviews of slopvac-8l4.23.209 and
    /// PR #1669, with the file system the value names in place. The label never depends on
    /// what the URL-shaped text names on disk.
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
    #[case::nested_authority_over_an_existing_collapsed_path(
        "https://outer.test/https://user:REDACT_ME@inner.test",
        Setup::File("https:/outer.test/https:/user:REDACT_ME@inner.test"),
        "https://outer.test/..."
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
    #[case::plain_drive_slash_path(
        "C:/drafts/notes.toml",
        Setup::File("C:/drafts/notes.toml"),
        "C:/drafts/notes.toml"
    )]
    #[case::plain_drive_backslash_path(
        "C:\\drafts\\notes.toml",
        Setup::File("C:\\drafts\\notes.toml"),
        "C:\\drafts\\notes.toml"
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
        "<external>/list.toml"
    )]
    #[case::space_and_query("my notes?draft.toml", Setup::File("my notes?draft.toml"), REDACTED)]
    #[case::space_and_fragment("my notes#v2.toml", Setup::File("my notes#v2.toml"), REDACTED)]
    #[case::link_into_the_project("alias", Setup::Alias("lists:archive?old/list.toml"), "alias")]
    fn a_value_on_disk_is_labelled_from_its_text(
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
            serde_json::json!(["<external>/t.toml", REDACTED, "https://example.test/..."])
        );
        let blocklists = entry("terms.blocklists")?;
        assert_eq!(blocklists.value, serde_json::json!(["in.toml"]));
        let replaced: Vec<_> = blocklists.overridden.iter().map(|r| &r.value).collect();
        assert_eq!(replaced, [&serde_json::json!(["<external>/t.toml"])]);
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

    /// The sensitive parts of a URL: user-info, query and fragment, with percent-encoded text.
    fn sensitive() -> impl Strategy<Value = String> {
        proptest::string::string_regex("([A-Za-z0-9._~-]|%[0-9A-F]{2}){1,12}").expect("a regex")
    }

    /// A non-empty URL path that can hold a nested URL with its own user-info.
    fn url_path() -> impl Strategy<Value = String> {
        proptest::string::string_regex(
            "(/[A-Za-z0-9]([A-Za-z0-9._~:@!$&'()*+,;=-]|%[0-9A-F]{2}){0,12}){1,4}",
        )
        .expect("a regex")
    }

    proptest! {
        #[test]
        fn the_label_of_a_url_ignores_user_info_path_query_and_fragment(
            user in sensitive(),
            password in proptest::option::of(sensitive()),
            path in url_path(),
            query in proptest::option::of(sensitive()),
            fragment in proptest::option::of(sensitive()),
        ) {
            let password = password.map(|p| format!(":{p}")).unwrap_or_default();
            let query = query.map(|q| format!("?q={q}/x")).unwrap_or_default();
            let fragment = fragment.map(|f| format!("#{f}")).unwrap_or_default();
            let raw = format!("https://{user}{password}@example.test{path}{query}{fragment}");
            prop_assert_eq!(label(&raw), "https://example.test/...");
        }

        #[test]
        fn labelling_any_text_does_not_panic(raw in any::<String>()) {
            let _ = DisplayLabel::build(&raw, Path::new("/nonexistent-slopvac-root"), Path::new("/nonexistent-slopvac-root"));
        }
    }
}
