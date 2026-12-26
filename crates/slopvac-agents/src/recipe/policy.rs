//! The path policy of a recipe plan (hook wiring design, section 6.3): which paths a plugin
//! recipe may name, matched on the text of the path.
//!
//! Rule 1, the schema pattern, runs when the plan is parsed, before this module sees it. The
//! rules here that need no file system are rule 3 (Windows-ambiguous names) and rule 6 (the
//! deny list and its `--allow-path` rows). Rules 2, 4, 5 and 7 need the tree and run in
//! [`super::apply`].

use slopvac_plugins::extract::collision_keys;

use crate::messages::AgentsPhrase;

/// Why the policy refuses a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Rule 1 again: the path is not a plain relative path.
    Outside,
    /// Rule 2: a component is a symbolic link.
    Link,
    /// Rule 3: a component is a Windows-ambiguous name.
    WindowsName,
    /// Rule 4: the target, or a directory on its path, is not a regular file or directory.
    NotRegular,
    /// Rule 4: the target has more than one hard link.
    HardLinked,
    /// Rule 5: another plan entry names the same file.
    Duplicate,
    /// Rule 6: a `Refuse` row.
    Denied,
    /// Rule 6: an `--allow-path` row, and the flag does not name the path.
    NeedsAllow,
    /// Rule 7: the project config or a file it extends.
    Protected,
    /// The path holds the exact value of a variable granted to a plugin of this run
    /// (config.md, section 1.3.1): it is refused before setup reports, journals or writes it.
    Granted,
}

impl Refusal {
    /// The sentence that says why.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::Outside => AgentsPhrase::RecipeWhyOutside,
            Self::Link => AgentsPhrase::RecipeWhyLink,
            Self::WindowsName => AgentsPhrase::RecipeWhyWindowsName,
            Self::NotRegular => AgentsPhrase::RecipeWhyNotRegular,
            Self::HardLinked => AgentsPhrase::RecipeWhyHardLinked,
            Self::Duplicate => AgentsPhrase::RecipeWhyDuplicate,
            Self::Denied => AgentsPhrase::RecipeWhyDenied,
            Self::NeedsAllow => AgentsPhrase::RecipeWhyNeedsAllow,
            Self::Protected => AgentsPhrase::RecipeWhyProtected,
            Self::Granted => AgentsPhrase::RecipeWhyGranted,
        }
        .as_static()
    }
}

/// The components of `path`, or [`Refusal::Outside`] for a path that is not a plain relative
/// path: empty, absolute, with an empty, `.` or `..` component, or with a backslash.
pub(crate) fn components(path: &str) -> Result<Vec<&str>, Refusal> {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') {
        return Err(Refusal::Outside);
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return Err(Refusal::Outside);
    }
    Ok(parts)
}

/// The rules that read only the text of `path`: rule 3 on every component, then rule 6. A
/// path in an `--allow-path` row passes when `allow` holds that exact path.
pub(crate) fn lexical(path: &str, allow: &[String]) -> Result<(), Refusal> {
    let parts = components(path)?;
    if parts.iter().any(|p| windows_ambiguous(p)) {
        return Err(Refusal::WindowsName);
    }
    match row(path) {
        Some(Row::Refuse) => Err(Refusal::Denied),
        Some(Row::AllowPath) if !allow.iter().any(|a| a == path) => Err(Refusal::NeedsAllow),
        _ => Ok(()),
    }
}

/// Whether `path` is on a row of the deny list that `--allow-path` can open, so the plan shows
/// the mark for it.
pub(crate) fn needs_allow(path: &str) -> bool {
    lexical(path, &[]) == Err(Refusal::NeedsAllow)
}

/// Whether Windows would read the path component `name` as something other than the file it
/// names: a trailing dot or space, one of `<>:"|?*`, a control character, a short-name form
/// such as `PROGRA~1`, or a reserved device name.
pub(crate) fn windows_ambiguous(name: &str) -> bool {
    name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control())
        || short_name(name)
        || reserved_device(name)
}

/// Whether `name` has the shape of an 8.3 short name: a `~` followed by a digit.
fn short_name(name: &str) -> bool {
    name.match_indices('~')
        .any(|(i, _)| name[i + 1..].starts_with(|c: char| c.is_ascii_digit()))
}

/// Whether `name` is a reserved device name: `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`,
/// `COM0` to `COM9`, `COM¹` to `COM³`, `LPT0` to `LPT9` or `LPT¹` to `LPT³`, matched without
/// regard to ASCII case against the part before the first dot, trailing spaces removed.
pub(crate) fn reserved_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let is = |word: &str| stem.eq_ignore_ascii_case(word);
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .into_iter()
        .any(is)
    {
        return true;
    }
    let Some((head, tail)) = stem.char_indices().nth(3).map(|(i, _)| stem.split_at(i)) else {
        return false;
    };
    let mut digits = tail.chars();
    let (Some(digit), None) = (digits.next(), digits.next()) else {
        return false;
    };
    (head.eq_ignore_ascii_case("COM") || head.eq_ignore_ascii_case("LPT"))
        && (digit.is_ascii_digit() || matches!(digit, '¹' | '²' | '³'))
}

/// A row of the deny table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    /// Refused, whatever the flags say.
    Refuse,
    /// Refused unless `--allow-path` names the exact path.
    AllowPath,
}

/// The components of each equivalence key of `path`: the canonical caseless match and the
/// NTFS uppercase form of `collision_keys`, each lowercased in ASCII to meet the table.
fn folded(path: &str) -> Vec<Vec<String>> {
    collision_keys(path)
        .iter()
        .map(|key| {
            let body = key.split_once(':').map_or(key.as_str(), |(_, rest)| rest);
            body.split('/').map(str::to_ascii_lowercase).collect()
        })
        .collect()
}

/// Whether `path` is in a row of the deny table, whatever `--allow-path` says: a target that a
/// plugin recipe refuses or needs a flag for, which a plugin fixer never edits.
pub(crate) fn is_listed(path: &str) -> bool {
    row(path).is_some()
}

/// The deny-table row of `path`, matched per component after case folding. A directory row
/// matches a component at any depth with something below it; a file row matches a component
/// at any depth.
fn row(path: &str) -> Option<Row> {
    folded(path)
        .iter()
        .filter_map(|parts| row_of(parts))
        .min_by_key(|r| match r {
            Row::Refuse => 0,
            Row::AllowPath => 1,
        })
}

#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "the components are case folded already"
)]
fn row_of(parts: &[String]) -> Option<Row> {
    let last = parts.len().saturating_sub(1);
    let mut found = None;
    for (i, part) in parts.iter().enumerate() {
        let dir = i < last;
        let next = parts.get(i + 1).map(String::as_str);
        let refuse = part == ".git"
            || (dir && matches!(part.as_str(), ".slopvac" | ".husky" | ".githooks"))
            || part == ".env"
            || part.starts_with(".env.")
            || matches!(
                part.as_str(),
                ".envrc" | ".pre-commit-config.yaml" | "lefthook.yml"
            );
        if refuse {
            return Some(Row::Refuse);
        }
        let allow =
            (dir && matches!(
                part.as_str(),
                ".github" | ".circleci" | ".codex" | ".vscode" | ".devcontainer" | ".idea"
            )) || (dir && part == ".kiro" && next == Some("hooks") && i + 1 < last)
                || (dir
                    && part == ".claude"
                    && i + 1 == last
                    && next.is_some_and(|n| n.starts_with("settings") && n.ends_with(".json")))
                || matches!(
                    part.as_str(),
                    ".gitlab-ci.yml" | "jenkinsfile" | "azure-pipelines.yml" | "opencode.json"
                );
        if allow {
            found = Some(Row::AllowPath);
        }
    }
    found
}

/// The equivalence keys of `path`, for telling whether two plan entries name one file.
pub(crate) fn same_name_keys(path: &str) -> [String; 2] {
    collision_keys(path)
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case("CON")]
    #[case("con")]
    #[case("cOn.txt")]
    #[case("PRN.md")]
    #[case("aux")]
    #[case("Nul")]
    #[case("nul .md")]
    #[case("NUL  ")]
    #[case("CONIN$")]
    #[case("conout$.log")]
    #[case("COM0")]
    #[case("com9.tar.gz")]
    #[case("COM\u{b9}.txt")]
    #[case("cOm\u{b2}")]
    #[case("COM\u{b3}")]
    #[case("LPT0")]
    #[case("lpt9")]
    #[case("LpT\u{b9}.md")]
    #[case("lpt\u{b2}")]
    #[case("LPT\u{b3} .x")]
    fn a_reserved_device_name_matches_in_any_ascii_case(#[case] name: &str) {
        assert!(reserved_device(name), "{name}");
        assert!(windows_ambiguous(name), "{name}");
    }

    #[rstest]
    #[case("COM10")]
    #[case("COM")]
    #[case("CONSOLE")]
    #[case("anul")]
    #[case(".con")]
    #[case(".nul")]
    #[case("com\u{b9}x")]
    #[case("COM\u{b4}")]
    #[case("LPT10.txt")]
    #[case("COMA")]
    #[case("x.con")]
    fn a_name_that_only_resembles_a_device_is_not_one(#[case] name: &str) {
        assert!(!reserved_device(name), "{name}");
    }

    #[rstest]
    #[case("f.")]
    #[case("f ")]
    #[case("a<b")]
    #[case("a>b")]
    #[case("a:b")]
    #[case("a\"b")]
    #[case("a|b")]
    #[case("a?b")]
    #[case("a*b")]
    #[case("a\u{1}b")]
    #[case("a\u{7f}b")]
    #[case("a\u{85}b")]
    #[case("PROGRA~1")]
    #[case("progra~1.txt")]
    #[case("~0")]
    fn a_windows_ambiguous_form_is_refused(#[case] name: &str) {
        assert!(windows_ambiguous(name), "{name:?}");
    }

    #[rstest]
    #[case("my~file.txt")]
    #[case("a~")]
    #[case("README.md")]
    #[case(".gitignore")]
    fn an_ordinary_name_is_not_ambiguous(#[case] name: &str) {
        assert!(!windows_ambiguous(name), "{name}");
    }

    #[rstest]
    #[case(".git/config", Row::Refuse)]
    #[case("a/.GIT/x", Row::Refuse)]
    #[case(".G\u{131}t/config", Row::Refuse)]
    #[case(".Slopvac/x", Row::Refuse)]
    #[case("sub/.husky/pre-commit", Row::Refuse)]
    #[case(".githooks/x", Row::Refuse)]
    #[case(".ENV", Row::Refuse)]
    #[case("app/.env.local", Row::Refuse)]
    #[case(".EnvRC", Row::Refuse)]
    #[case(".pre-commit-config.YAML", Row::Refuse)]
    #[case("LEFTHOOK.yml", Row::Refuse)]
    #[case(".github/workflows/ci.yml", Row::AllowPath)]
    #[case(".GitHub/CODEOWNERS", Row::AllowPath)]
    #[case(".gitlab-ci.yml", Row::AllowPath)]
    #[case(".circleci/config.yml", Row::AllowPath)]
    #[case("JENKINSFILE", Row::AllowPath)]
    #[case("azure-pipelines.yml", Row::AllowPath)]
    #[case(".claude/settings.json", Row::AllowPath)]
    #[case(".claude/Settings.Local.JSON", Row::AllowPath)]
    #[case(".codex/config.toml", Row::AllowPath)]
    #[case(".kiro/hooks/on-save.json", Row::AllowPath)]
    #[case("opencode.json", Row::AllowPath)]
    #[case(".vscode/tasks.json", Row::AllowPath)]
    #[case(".devcontainer/devcontainer.json", Row::AllowPath)]
    #[case(".idea/workspace.xml", Row::AllowPath)]
    fn the_deny_table_matches_per_component_after_case_folding(
        #[case] path: &str,
        #[case] want: Row,
    ) {
        assert_eq!(row(path), Some(want), "{path}");
    }

    #[rstest]
    #[case(".gitignore")]
    #[case(".gitattributes")]
    #[case(".envfile")]
    #[case("docs/.githooks-notes.md")]
    #[case("lefthook.yaml")]
    #[case(".claude/other.json")]
    #[case(".kiro/steering.md")]
    #[case(".github")]
    #[case("my.git/x")]
    fn a_name_that_only_shares_a_prefix_with_a_row_matches_none(#[case] path: &str) {
        assert_eq!(row(path), None, "{path}");
    }

    #[test]
    fn allow_path_lifts_an_allow_row_only_for_its_exact_path() {
        let path = ".github/workflows/ci.yml";
        let allow = |a: &str| lexical(path, &[a.to_owned()]);
        assert_eq!(allow(path), Ok(()));
        for other in [
            ".github/**",
            ".github/workflows/*.yml",
            ".github/workflows/other.yml",
            ".github",
            ".github/workflows/",
            ".GitHub/workflows/ci.yml",
        ] {
            assert_eq!(allow(other), Err(Refusal::NeedsAllow), "{other}");
        }
        assert_eq!(lexical(".env", &[".env".to_owned()]), Err(Refusal::Denied));
    }

    #[rstest]
    #[case("")]
    #[case("/abs")]
    #[case("a//b")]
    #[case("a/./b")]
    #[case("a/../b")]
    #[case("a\\b")]
    fn a_path_that_is_not_plain_and_relative_is_outside(#[case] path: &str) {
        assert_eq!(components(path), Err(Refusal::Outside), "{path:?}");
    }
}
