//! Expand the globs of a `provides` table against the files a plugin holds.

use globset::GlobBuilder;
use regex::bytes::{Regex, RegexBuilder};

use crate::source::{Scan, first_excluded_match, is_excluded};
use crate::{Manifest, PluginLoadError, PluginPath, PluginSource, Provides};

/// Most bytes in a `provides` glob.
pub const GLOB_MAX_BYTES: usize = 512;
/// Deepest nesting of `{` and `[` in a `provides` glob.
pub const GLOB_MAX_DEPTH: usize = 8;
/// Most commas, the alternatives of all `{a,b}` groups together, in a `provides` glob.
pub const GLOB_MAX_ALTERNATIVES: usize = 256;

/// Deepest regex nesting a glob may compile to.
const REGEX_NEST_LIMIT: u32 = 32;
/// Largest compiled regex a glob may build, in bytes.
const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// A cheap pre-filter: whether a glob is over the limits above.
///
/// The scan is not what keeps a glob from panicking. `GlobMatcher` compiles its regex with an
/// `expect`, and a bracket written as `{]` hides nesting from a scan. So [`matcher`] never calls
/// `compile_matcher`: it builds the regex from `Glob::regex()` with `regex`'s own nesting and
/// size limits, and any build error is a refusal. The scan only turns away the obvious cases
/// before any parsing. It is conservative: a `\` escapes the next character, and a closing
/// bracket only lowers the depth.
fn too_complex(glob: &str) -> bool {
    if glob.len() > GLOB_MAX_BYTES {
        return true;
    }
    let (mut depth, mut commas, mut escaped) = (0_usize, 0_usize, false);
    for c in glob.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '{' | '[' => {
                depth += 1;
                if depth > GLOB_MAX_DEPTH {
                    return true;
                }
            }
            '}' | ']' => depth = depth.saturating_sub(1),
            ',' => {
                commas += 1;
                if commas > GLOB_MAX_ALTERNATIVES {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Characters that make a `provides` entry a glob.
const META: [char; 4] = ['*', '?', '[', '{'];

/// Replace every glob in `provides` with the files it matches, in sorted order, once each.
/// The `prime` list is expanded only `with_prime`, for the prime command's and the authoring
/// load. Any other load reads no snippet, so it leaves that list as the manifest wrote it, and an
/// entry there cannot stop the load.
///
/// `*` and `?` stay inside one path segment and `**` crosses segments. A glob that matches
/// nothing adds nothing. A path without a glob stays as written, so a missing file still fails
/// when the loader reads it. The plugin's file list is read only when some entry is a glob.
///
/// # Errors
/// [`PluginLoadError::GlobTooComplex`] for a glob over the limits, [`PluginLoadError::Glob`] for a glob that
/// does not parse, and [`PluginLoadError::Source`] when the
/// plugin cannot be listed.
pub(crate) fn expand(
    source: &dyn PluginSource,
    provides: &Provides,
    with_prime: bool,
) -> Result<Provides, PluginLoadError> {
    let no_prime = Vec::new();
    let prime = if with_prime {
        &provides.prime
    } else {
        &no_prime
    };
    let lists = [
        &provides.categories,
        &provides.styles,
        &provides.genres,
        &provides.terms,
        &provides.taggers,
        &provides.configs,
        &provides.blocklists,
        prime,
    ];
    let has_glob = lists.iter().flat_map(|l| l.iter()).any(is_glob);
    let files = if has_glob {
        source.files()?
    } else {
        Vec::new()
    };
    let one = |list: &[PluginPath]| -> Result<Vec<PluginPath>, PluginLoadError> {
        let mut out: Vec<PluginPath> = Vec::new();
        for entry in list {
            if is_glob(entry) {
                let matcher = matcher(entry)?;
                for file in files.iter().filter(|f| matcher.is_match(f.as_bytes())) {
                    // A file whose name is not a valid plugin path cannot be provided.
                    if let Some(path) = PluginPath::parse(file).ok().filter(|p| !out.contains(p)) {
                        out.push(path);
                    }
                }
            } else if !out.contains(entry) {
                out.push(entry.clone());
            }
        }
        Ok(out)
    };
    let mut expanded = provides.clone();
    expanded.categories = one(&provides.categories)?;
    expanded.styles = one(&provides.styles)?;
    expanded.genres = one(&provides.genres)?;
    expanded.terms = one(&provides.terms)?;
    expanded.taggers = one(&provides.taggers)?;
    expanded.configs = one(&provides.configs)?;
    expanded.blocklists = one(&provides.blocklists)?;
    if with_prime {
        expanded.prime = one(&provides.prime)?;
    }
    Ok(expanded)
}

fn is_glob(path: &PluginPath) -> bool {
    path.as_str().contains(META)
}

/// Most entries under `target/` and names that start with a dot that [`excluded_input`] visits
/// to check the globs of one manifest. A plugin directory that holds build output or a `.git`
/// can hold far more entries than a plugin ships, so the check stops here, and a glob whose
/// check it cannot complete is refused rather than passed.
pub const EXCLUDED_SCAN_BUDGET: usize = 10_000;

/// Most levels below the plugin directory that [`excluded_input`] descends, the depth limit of
/// the directory listing.
pub const EXCLUDED_SCAN_DEPTH: usize = crate::source::MAX_DEPTH;

/// An input that a manifest selects and the listing of a plugin directory passes over.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExcludedInput {
    /// A path that the manifest lists, or a file that a glob matches, under an excluded entry.
    /// A glob whose literal directories lie under one is named here too, matched or not.
    File(String),
    /// The check of this glob ran past [`EXCLUDED_SCAN_BUDGET`] excluded entries or below
    /// [`EXCLUDED_SCAN_DEPTH`] levels before it was complete.
    ScanLimit {
        /// The glob as the manifest writes it.
        glob: String,
        /// The most excluded entries the check visits.
        budget: usize,
    },
}

/// A `provides` glob, as the check for excluded inputs reads it.
struct Selector<'a> {
    /// The glob as the manifest writes it.
    text: &'a str,
    /// Its directory segments before the first one with a glob character.
    lead: Vec<&'a str>,
    /// The most directories a match has, when the glob bounds it.
    deepest: Option<usize>,
    /// The compiled glob.
    regex: Regex,
}

impl Selector<'_> {
    /// Whether the directory `dir` can hold a match: it lies on the literal path of the glob or
    /// below it, and no deeper than the glob reaches. The root, `""`, always can.
    fn reaches(&self, dir: &str) -> bool {
        if dir.is_empty() {
            return true;
        }
        let segments: Vec<&str> = dir.split('/').collect();
        self.deepest.is_none_or(|n| segments.len() <= n)
            && self.lead.iter().zip(&segments).all(|(a, b)| a == b)
    }
}

/// The first input that `manifest` selects and that the listing of a plugin directory passes
/// over (see [`is_excluded`]): a path that `provides` lists, `prime` included, or the `command`
/// of a code plugin, under the top-level `target` or a name that starts with a dot, then the
/// first file in byte order there that a `provides` glob matches. A glob whose literal
/// directories lie under such an entry, such as `target/*.toml`, is refused whether or not a
/// file matches it. Such a file would be read by
/// a load of the directory but left out of the artifact, so `plugins validate`, `plugins test`
/// and `plugins build` all refuse it.
///
/// The glob check lists the excluded entries below `root` without reading them, and it enters
/// only the directories on the literal path that leads to some glob, such as `categories` and
/// what is below it for `categories/**/*.yml`. It visits at most [`EXCLUDED_SCAN_BUDGET`]
/// excluded entries, at most [`EXCLUDED_SCAN_DEPTH`] levels down, and gives
/// [`ExcludedInput::ScanLimit`] for the first glob that reaches where it stopped. A glob that
/// does not compile is passed over, because the load refuses it.
#[must_use]
pub fn excluded_input(root: &cap_std::fs::Dir, manifest: &Manifest) -> Option<ExcludedInput> {
    excluded_input_within(root, manifest, EXCLUDED_SCAN_BUDGET)
}

/// [`excluded_input`] with a budget of `budget` excluded entries.
fn excluded_input_within(
    root: &cap_std::fs::Dir,
    manifest: &Manifest,
    budget: usize,
) -> Option<ExcludedInput> {
    let p = &manifest.provides;
    let declared: Vec<&PluginPath> = [
        &p.categories,
        &p.styles,
        &p.genres,
        &p.terms,
        &p.taggers,
        &p.configs,
        &p.prime,
        &p.blocklists,
    ]
    .into_iter()
    .flatten()
    .collect();
    let literal = declared
        .iter()
        .filter(|d| !is_glob(d))
        .map(|d| d.as_str())
        .chain(manifest.plugin.iter().map(|t| t.command.as_str()))
        .find(|path| is_excluded(path));
    if let Some(path) = literal {
        return Some(ExcludedInput::File(path.to_owned()));
    }
    let globs: Vec<Selector<'_>> = declared
        .iter()
        .filter(|d| is_glob(d))
        .filter_map(|d| {
            let text = d.as_str();
            // A match has at most as many directories as the glob has slashes only when the
            // glob uses no `**`, class, alternation or escape: a negated class can match `/`.
            Some(Selector {
                text,
                lead: literal_dirs(text),
                deepest: bounded(text).then(|| text.matches('/').count()),
                regex: matcher(d).ok()?,
            })
        })
        .collect();
    if globs.is_empty() {
        return None;
    }
    // A glob whose literal directories lie under an excluded entry selects only excluded files.
    if let Some(g) = globs.iter().find(|g| is_excluded(&g.lead.join("/"))) {
        return Some(ExcludedInput::File(g.text.to_owned()));
    }
    let reach = |dir: &str| globs.iter().any(|g| g.reaches(dir));
    let selects = |file: &str| {
        PluginPath::parse(file).is_ok() && globs.iter().any(|g| g.regex.is_match(file.as_bytes()))
    };
    match first_excluded_match(root, &reach, &selects, budget) {
        Scan::Found(file) => Some(ExcludedInput::File(file)),
        Scan::Clear => None,
        Scan::Limit { dir } => {
            globs
                .iter()
                .find(|g| g.reaches(&dir))
                .map(|g| ExcludedInput::ScanLimit {
                    glob: g.text.to_owned(),
                    budget,
                })
        }
    }
}

/// Whether every segment of `glob` is literal characters, `*` and `?` only, none of which match
/// a `/`, so that a match is exactly as deep as the glob.
fn bounded(glob: &str) -> bool {
    !glob.contains("**") && !glob.contains(['[', '{', '\\'])
}

/// The directory segments of `glob` before its first segment with a glob character.
fn literal_dirs(glob: &str) -> Vec<&str> {
    let mut segments: Vec<&str> = glob.split('/').collect();
    segments.pop();
    segments
        .into_iter()
        .take_while(|s| !s.contains(META))
        .collect()
}

/// Compile a `provides` glob to a regex over path bytes, as `globset` matches paths, under
/// limits that make the build fallible instead of a panic.
fn matcher(path: &PluginPath) -> Result<Regex, PluginLoadError> {
    if too_complex(path.as_str()) {
        return Err(PluginLoadError::GlobTooComplex);
    }
    let glob = GlobBuilder::new(path.as_str())
        .literal_separator(true)
        .build()
        .map_err(|_| PluginLoadError::Glob {
            path: path.as_str().to_owned(),
        })?;
    RegexBuilder::new(glob.regex())
        .dot_matches_new_line(true)
        .nest_limit(REGEX_NEST_LIMIT)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|_| PluginLoadError::GlobTooComplex)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin directory with `files`, each empty, and a manifest that provides `categories`,
    /// checked with a budget of `budget` excluded entries.
    fn scan(categories: &str, files: &[&str], budget: usize) -> Option<ExcludedInput> {
        let tmp = tempfile::tempdir().unwrap();
        for file in files {
            let path = tmp.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let manifest = Manifest::parse(&format!(
            "schema_version = 3\nid = \"acme\"\nversion = \"0.1.0\"\nslopvac_api = 1\nkind = \"data\"\ndescription = \"x\"\n\n[provides]\ncategories = {categories}\n"
        ))
        .unwrap();
        let root =
            cap_std::fs::Dir::open_ambient_dir(tmp.path(), cap_std::ambient_authority()).unwrap();
        excluded_input_within(&root, &manifest, budget)
    }

    /// The excluded file that [`scan`] finds with the default budget.
    fn excluded(categories: &str, files: &[&str]) -> Option<String> {
        match scan(categories, files, EXCLUDED_SCAN_BUDGET)? {
            ExcludedInput::File(path) => Some(path),
            other => panic!("{other:?}"),
        }
    }

    /// The check stops at its budget of excluded entries and names the first glob that reaches
    /// where it stopped, rather than report that the glob selects nothing. A budget that covers
    /// the tree finds the match.
    #[test]
    fn a_scan_past_its_budget_refuses_the_glob() {
        let files = [".git/1", ".git/2", ".git/3", "a/.c/y.yml"];
        let globs = r#"["b/*.yml", "**/*.yml"]"#;
        assert_eq!(
            scan(globs, &files, 3),
            Some(ExcludedInput::ScanLimit {
                glob: "**/*.yml".to_owned(),
                budget: 3,
            })
        );
        assert_eq!(
            scan(globs, &files, 6),
            Some(ExcludedInput::File("a/.c/y.yml".to_owned()))
        );
        // An excluded directory off the path of every glob is counted but not entered.
        assert_eq!(scan(r#"["b/*.yml"]"#, &files, 1), None);
    }

    /// The first match in byte order of the whole path wins, though a directory sorts before a
    /// file whose name it prefixes: `a.b/.x.yml` comes before `a/.x.yml`.
    #[test]
    fn a_scan_finds_the_first_match_in_byte_order() {
        let files = ["a/.x.yml", "a.b/.x.yml", ".z.yml"];
        assert_eq!(
            excluded(r#"["**/*.yml"]"#, &files).as_deref(),
            Some(".z.yml")
        );
        assert_eq!(
            excluded(r#"["a*/*.yml"]"#, &files).as_deref(),
            Some("a.b/.x.yml")
        );
    }

    #[test]
    fn a_glob_match_under_a_dot_directory_or_target_is_excluded() {
        let files = ["a/x.yml", "a/.cache/y.yml", "target/z.yml"];
        assert_eq!(
            excluded(r#"["a/**/*.yml"]"#, &files).as_deref(),
            Some("a/.cache/y.yml")
        );
        assert_eq!(
            excluded(r#"["**/*.yml"]"#, &files).as_deref(),
            Some("a/.cache/y.yml")
        );
        assert_eq!(
            excluded(r#"["target/*.yml"]"#, &files).as_deref(),
            Some("target/*.yml")
        );
        // A glob rooted in an excluded entry is refused with no file to match.
        assert_eq!(
            excluded(r#"["a/.cache/*.yml"]"#, &[]).as_deref(),
            Some("a/.cache/*.yml")
        );
    }

    #[test]
    fn a_glob_that_cannot_reach_an_excluded_file_selects_none() {
        let files = ["a/x.yml", "a/.cache/y.yml", ".git/z.yml", "b/.c/w.yml"];
        // `*` stays in one segment, and `b/` is off the literal path of `a/**`.
        assert_eq!(excluded(r#"["*.yml", "a/*.yml"]"#, &files), None);
        assert_eq!(excluded(r#"["a/**/*.json"]"#, &files), None);
        assert_eq!(
            excluded(r#"["b/**/*.yml"]"#, &files).as_deref(),
            Some("b/.c/w.yml")
        );
    }

    #[test]
    fn a_literal_path_under_an_excluded_entry_is_excluded_without_a_file() {
        assert_eq!(
            excluded(r#"["a/x.yml", "target/y.yml"]"#, &["a/x.yml"]).as_deref(),
            Some("target/y.yml")
        );
        assert_eq!(excluded(r#"["a/x.yml"]"#, &["a/x.yml"]), None);
    }

    #[test]
    fn a_double_star_matches_a_segment_with_a_newline_as_globset_does() {
        let glob = "genres/**/a.yaml";
        let path = "genres/sub\n/a.yaml";
        let ours = matcher(&PluginPath::parse(glob).unwrap()).unwrap();
        let theirs = GlobBuilder::new(glob)
            .literal_separator(true)
            .build()
            .unwrap()
            .compile_matcher();

        assert!(theirs.is_match(path));
        assert_eq!(ours.is_match(path.as_bytes()), theirs.is_match(path));
    }
}
