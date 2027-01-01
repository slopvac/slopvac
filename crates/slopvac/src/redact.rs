//! Redaction helpers for logs, panics and error chains
//! (docs/contract/policies.md, 1.4).

use std::path::Path;

use std::path::PathBuf;

use slopvac_fs::{display_physical, display_under_root, lexical_normalize, resolve_physical};

/// The name shown for standard input everywhere.
pub const STDIN_NAME: &str = "<stdin>";

/// A path safe to log: relative to the project root, `<external>/<file>`
/// outside it.
#[must_use]
pub fn path_for_log(path: &Path, root: &Path) -> String {
    if let Ok(rel) = path.strip_prefix(root) {
        return rel.display().to_string();
    }
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    format!("<external>/{name}")
}

/// How a path appears in a message. A relative path resolves against the working directory
/// and both paths resolve symlinks; the result is root-relative or `<external>/<file>`.
#[must_use]
pub fn shown_path(path: &Path, root: &Path) -> String {
    let cwd = std::env::current_dir().unwrap_or_default();
    let absolute = |p: &Path| {
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            cwd.join(p)
        }
    };
    display_physical(&absolute(path), &absolute(root))
}

/// Shows many paths against one root, resolving the root and the working directory once.
///
/// A caller that already holds the canonical form of a path gets its display with no
/// filesystem call, as long as the path was reached without a symlink. Any other path falls
/// back to [`shown_path`].
#[derive(Debug)]
pub struct PathShower {
    root: PathBuf,
    cwd: PathBuf,
    physical_root: Option<PathBuf>,
}

impl PathShower {
    /// Resolve `root` once.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        let cwd = std::env::current_dir().unwrap_or_default();
        let physical_root = resolve_physical(&cwd.join(root));
        Self {
            root: root.to_path_buf(),
            cwd,
            physical_root,
        }
    }

    /// How `path` appears in a message. `canonical` is its canonical form when resolving it
    /// succeeded and `None` when it failed; only a resolved path takes the fast path.
    #[must_use]
    pub fn shown(&self, path: &Path, canonical: Option<&Path>) -> String {
        if let (Some(root), Some(canonical)) = (&self.physical_root, canonical)
            && lexical_normalize(&self.cwd.join(path)) == canonical
        {
            return display_under_root(canonical, root);
        }
        shown_path(path, &self.root)
    }
}

/// Remove the user-info part of every `scheme://user:pass@host` in `text`.
#[must_use]
pub fn strip_url_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("://") {
        let (head, tail) = rest.split_at(pos + 3);
        out.push_str(head);
        let (host, end) = authority_host(tail);
        out.push_str(host);
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// The host and port of the authority that starts `after`, the text after a `://`, and the
/// authority's length. The authority ends at the first `/`, `?`, `#` or whitespace (RFC 3986),
/// and the host follows its last `@`.
fn authority_host(after: &str) -> (&str, usize) {
    let end = after
        .find(|c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace())
        .unwrap_or(after.len());
    let authority = &after[..end];
    (
        authority.rsplit_once('@').map_or(authority, |(_, h)| h),
        end,
    )
}

/// The length of the RFC 3986 scheme that starts `text` (`ALPHA *( ALPHA / DIGIT / "+" / "-" /
/// "." ) ":"`), without its `:`, or `None` when `text` does not start with one.
#[must_use]
pub fn leading_scheme_len(text: &str) -> Option<usize> {
    let (end, delimiter) = text.char_indices().find(|&(i, c)| {
        let allowed = if i == 0 {
            c.is_ascii_alphabetic()
        } else {
            c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
        };
        !allowed
    })?;
    (end > 0 && delimiter == ':').then_some(end)
}

/// A config value that is a URL, as the explain output shows it: no user-info, query or fragment.
///
/// The whole value is the URL when it starts with a scheme ([`leading_scheme_len`]). A value
/// without a scheme comes back unchanged, and so does a URL inside a longer string. The rule is
/// conservative, so it over-redacts where it cannot tell.
///
/// With an authority (`//`), the candidate runs from after `//` to the first `/`, and a `?`
/// or `#` in it does not end it.
/// - An `@` in the candidate whose part before the last `@` holds a `?` or `#` is ambiguous:
///   the `@` may sit in a query or fragment, or the user-info may hold the `?` or `#`. The
///   value prints as `<scheme>://` and nothing else, so `https://host#frag@x/p` prints as
///   `https://`.
/// - Any other `@` in the candidate ends the user-info, and everything through the last `@`
///   goes.
/// - Then the fragment goes with everything after the first `#`, and the query goes from the
///   first `?`.
///
/// Without an authority (`mailto:`), only the fragment and the query go.
#[must_use]
pub fn redact_url_value(text: &str) -> String {
    let Some(colon) = leading_scheme_len(text) else {
        return text.to_owned();
    };
    let (scheme, rest) = text.split_at(colon + 1);
    let rest = match rest.strip_prefix("//") {
        Some(after) => {
            let (candidate, path) = after.split_at(after.find('/').unwrap_or(after.len()));
            match candidate.rsplit_once('@') {
                Some((before, _)) if before.contains(['?', '#']) => return format!("{scheme}//"),
                Some((_, host)) => format!("//{host}{path}"),
                None => rest.to_owned(),
            }
        }
        None => rest.to_owned(),
    };
    // The fragment can hold a token (an OAuth redirect does), so everything from `#` goes.
    let before_fragment = rest
        .split_once('#')
        .map_or(rest.as_str(), |(before, _fragment)| before);
    let hier = before_fragment
        .split_once('?')
        .map_or(before_fragment, |(hier, _query)| hier);
    format!("{scheme}{hier}")
}

/// Shorten every `<scheme>://` URL in `text` to `<scheme>://<host>/...`, or
/// `<scheme>://<host>:<port>/...` when it names a port: no user-info, path, query or fragment.
///
/// A URL runs from its scheme to the next whitespace, backtick, `"`, `<` or `>`, none of which
/// a URL holds unescaped, and trailing `)`, `]`, `}`, `.`, `,`, `;`, `:`, `!`, `?` or `'` stay
/// in the text after it, except the `]` that closes a bracketed IPv6 host and the `...` of a
/// URL already shortened, so a second pass changes nothing. The host is that of
/// [`strip_url_userinfo`]. An `@` after a `?` or `#` and before the path is ambiguous, because
/// user-info may hold the `?` or `#`: the host is then left out when it holds a `:`, which may
/// start a password. A `://` with no scheme before it stays as it is.
#[must_use]
pub fn redact_embedded_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("://") {
        let (head, tail) = rest.split_at(pos);
        let tail = &tail[3..];
        out.push_str(head);
        out.push_str("://");
        let start = head.trim_end_matches(is_scheme_char).len();
        if !head[start..].contains(|c: char| c.is_ascii_alphabetic()) {
            rest = tail;
            continue;
        }
        let end = tail.find(ends_url).unwrap_or(tail.len());
        let raw = &tail[..end];
        // A bracketed host keeps its `]`: trimming stops at the end of the brackets.
        let (raw_host, raw_authority_end) = authority_host(raw);
        let bracketed_end = raw_host
            .strip_prefix('[')
            .and_then(|_| raw_host.find(']'))
            .map_or(0, |close| raw_authority_end - raw_host.len() + close + 1);
        let trimmed = raw.trim_end_matches([')', ']', '}', '.', ',', ';', ':', '!', '?', '\'']);
        // The path goes, so taking in the `...` of a shortened URL drops nothing that would show.
        let shortened_end = if trimmed.ends_with('/') && raw[trimmed.len()..].starts_with("...") {
            trimmed.len() + 3
        } else {
            0
        };
        let url = &raw[..trimmed.len().max(bracketed_end).max(shortened_end)];
        let (host, authority_end) = authority_host(url);
        let before_path = &url[..url.find('/').unwrap_or(url.len())];
        let ambiguous = before_path
            .get(authority_end..)
            .is_some_and(|after| after.contains('@'));
        if !(ambiguous && host.contains(':')) {
            out.push_str(host);
        }
        out.push_str("/...");
        rest = &tail[url.len()..];
    }
    out.push_str(rest);
    out
}

/// Shorten every `<scheme>:/` URL with no authority in `text`, such as `file:/etc/x`, to
/// `<scheme>:/...`. The URL ends as in [`redact_embedded_urls`], which handles a `<scheme>://`
/// URL, so this leaves one alone.
#[must_use]
pub fn redact_authorityless_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(":/") {
        let (head, tail) = rest.split_at(pos);
        let tail = &tail[2..];
        out.push_str(head);
        out.push_str(":/");
        let scheme = &head[head.trim_end_matches(is_scheme_char).len()..];
        if tail.starts_with('/') || !scheme.contains(|c: char| c.is_ascii_alphabetic()) {
            rest = tail;
            continue;
        }
        out.push_str("...");
        rest = &tail[tail.find(ends_url).unwrap_or(tail.len())..];
    }
    out.push_str(rest);
    out
}

/// Whether `c` may sit in a URL scheme after its first letter (RFC 3986).
fn is_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
}

/// Whether `c` ends a URL in running text: whitespace, a backtick, `"`, `<` or `>`, none of
/// which a URL holds unescaped.
fn ends_url(c: char) -> bool {
    c.is_whitespace() || matches!(c, '`' | '"' | '<' | '>')
}

#[must_use]
/// Replace the project root in `text` so no absolute path leaves the process.
///
/// A root under the working directory becomes a relative path. Any other absolute root
/// becomes `<external>`, and the part below the root stays (policies.md, 1.7).
pub fn redact_root(text: &str, root: &Path) -> String {
    if !root.is_absolute() {
        return text.to_owned();
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let shown = match root.strip_prefix(&cwd) {
        Ok(rel) if rel.as_os_str().is_empty() => ".".to_owned(),
        Ok(rel) => rel.display().to_string(),
        Err(_) => "<external>".to_owned(),
    };
    let replaced = text.replace(&root.display().to_string(), &shown);
    if shown == "<external>" {
        normalise_after(&replaced, "<external>")
    } else {
        replaced
    }
}

/// Use `/` in the path that follows each `marker`, so output reads the same on every platform.
fn normalise_after(text: &str, marker: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(marker) {
        let (head, tail) = rest.split_at(at + marker.len());
        out.push_str(head);
        let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        out.push_str(&tail[..end].replace('\\', "/"));
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Redact text that an owner crate has already rendered: URL credentials first, then every
/// absolute path.
///
/// A path starts at a `/` that opens a word (after whitespace, a backtick or a quote). A quoted
/// path ends at its closing quote; an unquoted one runs to the next `: ` or line end, so a path
/// with spaces or quotes stays whole.
/// A `/` inside a word, such as the slashes of `https://host/a`, is not a path.
#[must_use]
pub fn redact_absolute(text: &str, cwd: &Path) -> String {
    let text = strip_url_userinfo(text);
    let mut out = String::with_capacity(text.len());
    let mut previous: Option<char> = None;
    let mut rest = text.as_str();
    while let Some(at) = rest.find('/') {
        let (head, tail) = rest.split_at(at);
        out.push_str(head);
        let before = head.chars().next_back().or(previous);
        let opens = before.is_none_or(|c| c.is_whitespace() || matches!(c, '`' | '"' | '\''));
        if !opens {
            out.push('/');
            previous = Some('/');
            rest = &tail[1..];
            continue;
        }
        // A path that opened with a quote ends at the same quote. An unquoted path ends at
        // `: ` or the line end only, so a quote inside it stays part of the path.
        let closing = before.filter(|c| matches!(c, '`' | '"' | '\''));
        let closing_at = closing.and_then(|c| tail.find(c));
        let end = [tail.find(": "), tail.find('\n'), closing_at]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(tail.len());
        out.push_str(&shown_path(Path::new(&tail[..end]), cwd));
        previous = tail[..end].chars().next_back();
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// How `--explain-config` shows `path`: as [`shown_path`] does, except that a path outside
/// `root` in the repository that holds `root` shows relative to `root`, with `..` for each
/// directory it climbs out of (config.md, section 1.4.1). The repository of a path is the
/// nearest directory at or above it, physically, that holds `.git`. A path in another
/// repository shows as `<external>/<file name>`, even below the root: a repository nested below
/// the root's is another one, as for a config file (`LoadedConfig::file_labels`). A path that
/// does not exist is placed by its parent when only its last name is missing and that name is
/// no link, so an `extends` target that is not there shows as the project places it.
#[must_use]
pub fn shown_in_repository(path: &Path, root: &Path) -> String {
    let shown = shown_path(path, root);
    let cwd = std::env::current_dir().unwrap_or_default();
    let (Some(real), Ok(real_root)) = (placed(&cwd.join(path)), cwd.join(root).canonicalize())
    else {
        return shown;
    };
    let repository = |p: &Path| {
        p.ancestors()
            .find(|d| d.join(".git").exists())
            .map(Path::to_path_buf)
    };
    let repo = repository(&real_root);
    let external = shown.starts_with(slopvac_fs::EXTERNAL);
    if repository(&real) != repo {
        return if external {
            shown
        } else {
            slopvac_fs::display_external(path)
        };
    }
    match repo {
        Some(_) if external => climb_from(&real, &real_root).unwrap_or(shown),
        _ => shown,
    }
}

/// The canonical form of `path`, or, when nothing is at `path` (not even a dangling link), that
/// of its parent joined with its last name. `None` when neither resolves, or the last
/// component is not a plain name.
fn placed(path: &Path) -> Option<PathBuf> {
    if let Ok(real) = path.canonicalize() {
        return Some(real);
    }
    let missing = matches!(
        std::fs::symlink_metadata(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    );
    let name = match path.components().next_back() {
        Some(std::path::Component::Normal(name)) if missing => name,
        _ => return None,
    };
    Some(path.parent()?.canonicalize().ok()?.join(name))
}

/// `path` relative to `root`, both canonical, with `..` for each directory it climbs out of and
/// `/` separators; `None` when they share no component.
fn climb_from(path: &Path, root: &Path) -> Option<String> {
    let p: Vec<_> = path.components().collect();
    let r: Vec<_> = root.components().collect();
    let common = p.iter().zip(&r).take_while(|(a, b)| a == b).count();
    if common == 0 {
        return None;
    }
    let mut parts = vec!["..".to_owned(); r.len() - common];
    parts.extend(
        p[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    Some(if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use std::path::PathBuf;

    /// A path above the root shows with `..` in the root's repository, and as external when the
    /// root sits in a repository nested below the path's or in none.
    #[rstest]
    #[case::same_repository(&[".git"], "../../a.md")]
    #[case::nested_repository(&[".git", "docs/guides/.git"], "<external>/a.md")]
    #[case::no_repository(&[], "<external>/a.md")]
    fn shown_in_repository_climbs_only_inside_the_roots_repository(
        #[case] git: &[&str],
        #[case] want: &str,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let root = top.join("docs/guides");
        std::fs::create_dir_all(&root).unwrap();
        for entry in git {
            std::fs::create_dir_all(top.join(entry)).unwrap();
        }
        std::fs::write(top.join("a.md"), "x").unwrap();
        assert_eq!(shown_in_repository(&top.join("a.md"), &root), want);
    }

    /// A path below the root, in a repository nested inside the root's, is in another
    /// repository: it and its directory show as external, while a path beside that checkout
    /// stays root-relative.
    #[rstest]
    #[case::nested_file("vendor/inner/a.md", "<external>/a.md")]
    #[case::nested_directory("vendor/inner", "<external>/inner")]
    #[case::beside_it("vendor/b.md", "vendor/b.md")]
    fn shown_in_repository_shows_a_checkout_nested_below_the_root_as_external(
        #[case] rel: &str,
        #[case] want: &str,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(top.join(".git")).unwrap();
        std::fs::create_dir_all(top.join("vendor/inner/.git")).unwrap();
        std::fs::write(top.join("vendor/inner/a.md"), "x").unwrap();
        std::fs::write(top.join("vendor/b.md"), "x").unwrap();
        assert_eq!(shown_in_repository(&top.join(rel), &top), want);
    }

    #[rstest]
    #[case::current_dir_prefix("./a.md", "a.md")]
    #[case::folded_parent("src/../b.md", "b.md")]
    #[case::unresolved_parent("a/../b.md", "<external>/b.md")]
    #[case::already_rooted("docs/a.md", "docs/a.md")]
    #[case::climbs_out("../x/y.md", "<external>/y.md")]
    #[case::climbs_out_after_folding("a/../../x.md", "<external>/x.md")]
    #[case::absolute_inside("ROOT/docs/a.md", "docs/a.md")]
    #[case::absolute_outside("/elsewhere/dir/a.md", "<external>/a.md")]
    fn shown_path_normalizes_before_classifying(#[case] given: &str, #[case] want: &str) {
        let cwd = std::env::current_dir().unwrap();
        let given = given.replace("ROOT", &cwd.display().to_string());
        assert_eq!(shown_path(Path::new(&given), &cwd), want);
    }

    #[cfg(unix)]
    #[test]
    fn path_shower_matches_shown_path_with_and_without_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let root = top.join("proj");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(top.join("outside")).unwrap();
        std::fs::write(root.join("docs/a.md"), "x").unwrap();
        std::fs::write(top.join("outside/b.md"), "x").unwrap();
        std::os::unix::fs::symlink(top.join("outside/b.md"), root.join("docs/link.md")).unwrap();
        let shower = PathShower::new(&root);
        // The link points outside the project, so both forms hide the directory.
        for (given, want) in [
            ("docs/a.md", "docs/a.md"),
            ("docs/link.md", "<external>/b.md"),
        ] {
            let path = root.join(given);
            let canonical = path.canonicalize().unwrap();
            assert_eq!(shower.shown(&path, Some(&canonical)), want);
            assert_eq!(shown_path(&path, &root), want);
        }
    }

    #[test]
    fn path_inside_root_is_relative() {
        let p = PathBuf::from("/work/proj/docs/a.md");
        assert_eq!(path_for_log(&p, Path::new("/work/proj")), "docs/a.md");
    }

    #[test]
    fn path_outside_root_keeps_only_the_file_name() {
        let p = PathBuf::from("/home/alice/secret/a.md");
        assert_eq!(path_for_log(&p, Path::new("/work/proj")), "<external>/a.md");
    }

    #[test]
    fn userinfo_is_stripped() {
        let cases = [
            (
                "fetch https://user:tok@ghcr.io/v2/x",
                "fetch https://ghcr.io/v2/x",
            ),
            ("https://tok@host", "https://host"),
            ("https://host/a@b", "https://host/a@b"),
            ("no url here", "no url here"),
            (
                "a https://u:p@h1/x and http://u2@h2?q=1",
                "a https://h1/x and http://h2?q=1",
            ),
        ];
        for (input, want) in cases {
            assert_eq!(strip_url_userinfo(input), want);
        }
    }

    #[test]
    fn an_external_root_is_redacted_but_keeps_the_part_below_it() {
        // A real directory, so the root is absolute on every platform.
        let dir = tempfile::tempdir().unwrap();
        let file = dir
            .path()
            .join(".claude")
            .join("skills")
            .join("x")
            .join("SKILL.md");
        let text = format!("updated {}", file.display());
        assert_eq!(
            redact_root(&text, dir.path()),
            "updated <external>/.claude/skills/x/SKILL.md"
        );
    }

    #[test]
    fn a_relative_root_is_left_alone() {
        assert_eq!(
            redact_root("updated conf/AGENTS.md", Path::new("conf")),
            "updated conf/AGENTS.md"
        );
    }

    #[test]
    fn separators_after_the_marker_become_slashes_and_other_text_is_kept() {
        assert_eq!(
            normalise_after(
                r"updated <external>\.claude\skills\SKILL.md (kept\raw)",
                "<external>"
            ),
            r"updated <external>/.claude/skills/SKILL.md (kept\raw)"
        );
    }

    #[test]
    fn url_slashes_are_not_paths_and_credentials_go_first() {
        let cwd = Path::new("/work");
        assert_eq!(
            redact_absolute("bad `https://user:secret@example.com/a` here", cwd),
            "bad `https://example.com/a` here"
        );
        assert_eq!(
            redact_absolute(r#"level = "https://u:p@h""#, cwd),
            r#"level = "https://h""#
        );
    }

    #[test]
    fn an_absolute_path_with_spaces_is_one_path() {
        assert_eq!(
            redact_absolute(
                "cannot read /srv/my dir/x.toml: no such file",
                Path::new("/work")
            ),
            "cannot read <external>/x.toml: no such file"
        );
    }

    #[rstest]
    #[case::user_info_and_query("https://user:SECRET@host/x?token=SECRET", "https://host/x")]
    #[case::apostrophe_in_path("https://user:SECRET@host/x'y?token=SECRET", "https://host/x'y")]
    #[case::apostrophe_in_query("https://host/x?a='SECRET'&b=1", "https://host/x")]
    #[case::mailto_query("mailto:user@host?subject=SECRET", "mailto:user@host")]
    #[case::fragment_only("https://host/x#frag", "https://host/x")]
    #[case::query_and_fragment("https://host/x?token=SECRET#frag", "https://host/x")]
    #[case::question_mark_in_fragment("https://host/x#frag?not-a-query", "https://host/x")]
    #[case::oauth_fragment("https://host/cb#access_token=SECRET", "https://host/cb")]
    #[case::fragment_without_path("https://host#access_token=SECRET", "https://host")]
    #[case::fragment_char_in_user_info("https://user:SECRET#suffix@host/x", "https://")]
    #[case::query_char_in_user_info("https://user:SECRET?x@host/p", "https://")]
    #[case::at_sign_after_a_fragment("https://host#frag@x/p", "https://")]
    #[case::at_sign_after_a_fragment_to_the_end("https://host#frag@SECRET/p", "https://")]
    #[case::at_sign_in_a_fragment_token("https://host#tok=x@SECRET", "https://")]
    #[case::at_sign_in_a_query("https://host?a=x@SECRET", "https://")]
    #[case::user_info_then_at_sign_in_a_query("https://u:p@host?a=x@y@SECRET", "https://")]
    #[case::empty_host_then_at_sign_in_a_query("file://?token=x@SECRET", "file://")]
    #[case::user_info_then_query_marker_then_at("https://UIN@h.example?QRY@x#FRG", "https://")]
    #[case::user_info_then_fragment_marker_then_at("https://UIN@h.example?QRY#FRG@x", "https://")]
    #[case::user_info_and_at_sign_in_a_query_without_a_path(
        "https://UIN@h.example?a=x@QRY",
        "https://"
    )]
    #[case::at_sign_in_a_fragment_without_user_info_or_a_path(
        "https://h.example#x@FRG",
        "https://"
    )]
    #[case::at_sign_in_a_query_after_a_path("https://host/p?q=x@SECRET", "https://host/p")]
    #[case::uppercase_scheme("HTTPS://user:SECRET@host/x?q=SECRET", "HTTPS://host/x")]
    #[case::ipv6("http://user:SECRET@[::1]:8080/x?q=SECRET", "http://[::1]:8080/x")]
    #[case::at_sign_in_path("https://host/a@b?q=SECRET", "https://host/a@b")]
    #[case::no_path("https://u:SECRET@host?q=SECRET", "https://host")]
    #[case::empty_authority("file:///etc/x?q=SECRET", "file:///etc/x")]
    #[case::last_at_sign_ends_user_info("https://a@b:SECRET@host/x", "https://host/x")]
    #[case::no_scheme("plain?x@y", "plain?x@y")]
    #[case::not_a_scheme("1http://u:SECRET@host/x?q=1", "1http://u:SECRET@host/x?q=1")]
    fn redact_url_value_splits_a_value_that_starts_with_a_scheme(
        #[case] given: &str,
        #[case] want: &str,
    ) {
        assert_eq!(redact_url_value(given), want);
    }

    #[rstest]
    #[case::port(
        "see https://u:SECRET@host.example:8443/SECRET?SECRET#SECRET now",
        "see https://host.example:8443/... now"
    )]
    #[case::no_path("at http://host done", "at http://host/... done")]
    #[case::query_ends_the_host("x https://host?SECRET", "x https://host/...")]
    #[case::ambiguous_at("x https://host#SECRET@y/SECRET", "x https://host/...")]
    #[case::quoted("`https://host/SECRET` is", "`https://host/...` is")]
    #[case::two("a://h/SECRET b+c://u@k:1/SECRET", "a://h/... b+c://k:1/...")]
    #[case::digit_prefix("1http://u:SECRET@host/x", "1http://host/...")]
    #[case::no_scheme("x ://u:p@h/y", "x ://u:p@h/y")]
    #[case::no_url("plain text", "plain text")]
    #[case::closing_paren("see (https://host/SECRET) now", "see (https://host/...) now")]
    #[case::trailing_period("at https://host/SECRET.", "at https://host/....")]
    #[case::at_in_query("x https://host?contact=a@b", "x https://host/...")]
    #[case::password_with_hash("x https://u:SE#CRET@host/y", "x https:///...")]
    #[case::bare_ipv6("at https://[::1] done", "at https://[::1]/... done")]
    #[case::ipv6_in_parens("see (https://[::1]) now", "see (https://[::1]/...) now")]
    #[case::already_shortened("x https://host/...: y", "x https://host/...: y")]
    fn redact_embedded_urls_keeps_scheme_host_and_port(#[case] given: &str, #[case] want: &str) {
        assert_eq!(redact_embedded_urls(given), want);
    }

    #[rstest]
    #[case::quoted("`file:/etc/SECRET/x.toml` is", "`file:/...` is")]
    #[case::bare_at_end("see file:/SECRET", "see file:/...")]
    #[case::already_shortened("see file:/... now", "see file:/... now")]
    #[case::with_authority("x https://host/...: y", "x https://host/...: y")]
    #[case::no_scheme("a :/SECRET b", "a :/SECRET b")]
    #[case::digits_only("port 80:/x", "port 80:/x")]
    fn redact_authorityless_urls_keeps_only_the_scheme(#[case] given: &str, #[case] want: &str) {
        assert_eq!(redact_authorityless_urls(given), want);
    }

    proptest::proptest! {
        /// With a path and user-info free of `?` and `#`, the result equals the URL without
        /// user-info, query and fragment. Each carries a unique marker no other part can hold.
        #[test]
        fn redact_url_value_drops_user_info_query_and_fragment_and_keeps_the_rest(
            scheme in "[a-z][a-z0-9+.-]{0,6}",
            user in "UIN[a-z0-9:'_~!$&()*+,;=%.-]{0,8}",
            host in "[a-z]{1,8}\\.example",
            path in "(/[a-z0-9'@:_~!$&()*+,;=%.-]{0,6}){1,3}",
            query in "QRY[a-z0-9/'?=&:@_~!$()*+,;%.-]{0,8}",
            fragment in "FRG[a-z0-9/'?@:_~!$&()*+,;=%.-]{0,8}",
        ) {
            let given = format!("{scheme}://{user}@{host}{path}?{query}#{fragment}");
            let want = format!("{scheme}://{host}{path}");
            let got = redact_url_value(&given);
            proptest::prop_assert!(
                !got.contains("UIN") && !got.contains("QRY") && !got.contains("FRG"),
                "{got}"
            );
            proptest::prop_assert_eq!(got, want);
        }

        /// Secrets placed after an `@` in the query or the fragment, the form that once got
        /// promoted into the host. The user-info is absent or holds `?` or `#`, and the path
        /// may be empty. No marker may survive, and the bare scheme is an allowed result.
        #[test]
        fn redact_url_value_never_leaks_a_marker_placed_after_an_at_sign(
            scheme in "[a-z][a-z0-9+.-]{0,6}",
            user in proptest::option::of("UIN[a-z0-9:'_~!$&()*+,;=%.#?-]{0,8}"),
            host in "[a-z]{1,8}\\.example",
            path in "(/[a-z0-9'@:_~!$&()*+,;=%.-]{0,6}){0,3}",
            query in proptest::option::of("[a-z0-9=&]{0,4}@QRY[a-z0-9/'?=&:_~!$()*+,;%.#-]{0,8}"),
            fragment in proptest::option::of("[a-z0-9=&]{0,4}@FRG[a-z0-9/'?:_~!$&()*+,;=%.-]{0,8}"),
        ) {
            let user = user.map_or_else(String::new, |u| format!("{u}@"));
            let query = query.map_or_else(String::new, |q| format!("?{q}"));
            let fragment = fragment.map_or_else(String::new, |f| format!("#{f}"));
            let given = format!("{scheme}://{user}{host}{path}{query}{fragment}");
            let got = redact_url_value(&given);
            proptest::prop_assert!(
                !got.contains("UIN") && !got.contains("QRY") && !got.contains("FRG"),
                "{got}"
            );
        }
    }

    #[test]
    fn a_slash_inside_a_word_is_kept() {
        assert_eq!(
            redact_absolute("read/write a/b", Path::new("/work")),
            "read/write a/b"
        );
    }

    #[test]
    fn a_quoted_path_ends_at_its_closing_quote_and_an_unquoted_one_keeps_quotes() {
        let cwd = Path::new("/work");
        assert_eq!(
            redact_absolute(r#"path = "/srv/a b/c.toml" rest"#, cwd),
            r#"path = "<external>/c.toml" rest"#
        );
        assert_eq!(
            redact_absolute(r#"cannot read /srv/a"b/c d/e.toml: gone"#, cwd),
            "cannot read <external>/e.toml: gone"
        );
    }
}
