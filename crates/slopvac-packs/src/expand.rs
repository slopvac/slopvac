//! Expand the globs of a `provides` table against the files a pack holds.

use globset::GlobBuilder;
use regex::bytes::{Regex, RegexBuilder};

use crate::source::{excluded_files_in, is_excluded};
use crate::{Manifest, PackError, PackPath, PackSource, Provides};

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
/// when the loader reads it. The pack's file list is read only when some entry is a glob.
///
/// # Errors
/// [`PackError::GlobTooComplex`] for a glob over the limits, [`PackError::Glob`] for a glob that
/// does not parse, and [`PackError::Source`] when the
/// pack cannot be listed.
pub(crate) fn expand(
    source: &dyn PackSource,
    provides: &Provides,
    with_prime: bool,
) -> Result<Provides, PackError> {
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
    let one = |list: &[PackPath]| -> Result<Vec<PackPath>, PackError> {
        let mut out: Vec<PackPath> = Vec::new();
        for entry in list {
            if is_glob(entry) {
                let matcher = matcher(entry)?;
                for file in files.iter().filter(|f| matcher.is_match(f.as_bytes())) {
                    // A file whose name is not a valid pack path cannot be provided.
                    if let Some(path) = PackPath::parse(file).ok().filter(|p| !out.contains(p)) {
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

fn is_glob(path: &PackPath) -> bool {
    path.as_str().contains(META)
}

/// The first input that `manifest` selects and that the listing of a plugin directory passes
/// over (see [`is_excluded`]): a path that `provides` lists, `prime` included, or the `command`
/// of a code plugin, under the top-level `target` or a name that starts with a dot, then the
/// first file in byte order there that a `provides` glob matches. Such a file would be read by
/// a load of the directory but left out of the artifact, so `plugins validate`, `plugins test`
/// and `plugins build` all refuse it.
///
/// The glob check lists the excluded entries below `root` without reading them, and it enters
/// only the directories on the literal path that leads to some glob, such as `categories` and
/// what is below it for `categories/**/*.yml`. A glob that does not compile is passed over,
/// because the load refuses it.
#[must_use]
pub fn excluded_input(root: &cap_std::fs::Dir, manifest: &Manifest) -> Option<String> {
    let p = &manifest.provides;
    let declared: Vec<&PackPath> = [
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
        return Some(path.to_owned());
    }
    let globs: Vec<(Vec<&str>, Option<usize>, Regex)> = declared
        .iter()
        .filter(|d| is_glob(d))
        .filter_map(|d| {
            let glob = d.as_str();
            // A match has at most as many directories as the glob has slashes only when the
            // glob uses no `**`, class, alternation or escape: a negated class can match `/`.
            let deepest = bounded(glob).then(|| glob.matches('/').count());
            Some((literal_dirs(glob), deepest, matcher(d).ok()?))
        })
        .collect();
    if globs.is_empty() {
        return None;
    }
    // A directory can hold a match only when it lies on the literal path of a glob or below it,
    // and no deeper than the glob reaches.
    let reach = |dir: &str| {
        let segments: Vec<&str> = dir.split('/').collect();
        globs.iter().any(|(lead, deepest, _)| {
            deepest.is_none_or(|n| segments.len() <= n)
                && lead.iter().zip(&segments).all(|(a, b)| a == b)
        })
    };
    excluded_files_in(root, &reach).into_iter().find(|file| {
        PackPath::parse(file).is_ok() && globs.iter().any(|(_, _, m)| m.is_match(file.as_bytes()))
    })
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
fn matcher(path: &PackPath) -> Result<Regex, PackError> {
    if too_complex(path.as_str()) {
        return Err(PackError::GlobTooComplex);
    }
    let glob = GlobBuilder::new(path.as_str())
        .literal_separator(true)
        .build()
        .map_err(|_| PackError::Glob {
            path: path.as_str().to_owned(),
        })?;
    RegexBuilder::new(glob.regex())
        .dot_matches_new_line(true)
        .nest_limit(REGEX_NEST_LIMIT)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|_| PackError::GlobTooComplex)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin directory with `files`, each empty, and a manifest that provides `categories`.
    fn excluded(categories: &str, files: &[&str]) -> Option<String> {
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
        excluded_input(&root, &manifest)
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
            Some("target/z.yml")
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
        let ours = matcher(&PackPath::parse(glob).unwrap()).unwrap();
        let theirs = GlobBuilder::new(glob)
            .literal_separator(true)
            .build()
            .unwrap()
            .compile_matcher();

        assert!(theirs.is_match(path));
        assert_eq!(ours.is_match(path.as_bytes()), theirs.is_match(path));
    }
}
