use std::fs;
use std::path::{Path, PathBuf};

use slopvac_config::Governing;
use tempfile::TempDir;

use super::{DiscoverError, Excludes, FileKind, Options, Selection, discover, discover_pruned};

fn write(root: &Path, rel: &str, text: &str) -> PathBuf {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    path
}

fn run(root: &Path, selection: Selection) -> Vec<PathBuf> {
    let opts = Options {
        selection,
        ..Options::default()
    };
    let found = discover(&[root.to_str().unwrap()], opts).unwrap();
    found.files.into_iter().map(|f| f.path).collect()
}

fn rel(root: &Path, paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|p| {
            p.strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

#[test]
fn prose_directory_walk_ignores_code_and_keeps_toml_out() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "README.md", "");
    write(dir.path(), "notes.txt", "");
    write(dir.path(), "sub/page.html", "");
    write(dir.path(), "source.py", "");
    write(dir.path(), "settings.toml", "");
    write(dir.path(), "mise.toml", "");
    let got = rel(dir.path(), &run(dir.path(), Selection::Prose));
    assert_eq!(got, ["README.md", "notes.txt", "sub/page.html"]);
}

#[test]
fn comment_directory_walk_keeps_toml_and_source_but_not_markdown() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "README.md", "");
    write(dir.path(), "source.py", "");
    write(dir.path(), "settings.toml", "");
    write(dir.path(), "mise.toml", "");
    let got = rel(dir.path(), &run(dir.path(), Selection::CodeComments));
    assert_eq!(got, ["mise.toml", "settings.toml", "source.py"]);
}

#[test]
fn comment_walk_notes_unsupported_files_but_not_prose() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "README.md", "");
    write(dir.path(), "image.bin", "");
    let found = discover(
        &[dir.path().to_str().unwrap()],
        Options {
            selection: Selection::CodeComments,
            use_gitignore: false,
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(found.files.len(), 0);
    assert_eq!(found.notes.len(), 1);
    assert!(found.notes[0].starts_with("unsupported source language skipped: "));
    assert!(found.notes[0].contains("image.bin"));
}

#[test]
fn walk_skips_build_vendor_and_dependency_directories() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "src/main.py", "");
    write(dir.path(), "vendor/third.py", "");
    write(dir.path(), "build/generated.py", "");
    write(dir.path(), "node_modules/pkg/index.js", "");
    write(dir.path(), "image.bin", "");
    let opts = Options {
        selection: Selection::CodeComments,
        ..Options::default()
    };
    let found = discover_pruned(&[dir.path().to_str().unwrap()], opts, &|_| {
        Governing::Defaults
    })
    .unwrap();
    let got = rel(
        dir.path(),
        &found.files.into_iter().map(|f| f.path).collect::<Vec<_>>(),
    );
    assert_eq!(got, ["src/main.py"]);
}

#[test]
fn walk_without_the_default_pruning_enters_dependency_directories_but_not_vcs_ones() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "src/main.py", "");
    write(dir.path(), "vendor/third.py", "");
    write(dir.path(), ".git/hook.py", "");
    let got = rel(dir.path(), &run(dir.path(), Selection::CodeComments));
    assert_eq!(got, ["src/main.py", "vendor/third.py"]);
}

#[test]
fn skip_dir_names_apply_below_the_target_not_to_the_target() {
    let dir = TempDir::new().unwrap();
    let build = dir.path().join("build");
    write(&build, "doc.md", "");
    let got = run(&build, Selection::Prose);
    assert_eq!(got, [build.join("doc.md")]);
}

#[test]
fn hidden_directories_are_walked() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), ".github/PULL_REQUEST_TEMPLATE.md", "");
    let got = rel(dir.path(), &run(dir.path(), Selection::Prose));
    assert_eq!(got, [".github/PULL_REQUEST_TEMPLATE.md"]);
}

#[test]
fn files_of_a_directory_come_before_its_subdirectories() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "a/inner.md", "");
    write(dir.path(), "b.md", "");
    write(dir.path(), "z.md", "");
    write(dir.path(), "c/deep/x.md", "");
    let got = rel(dir.path(), &run(dir.path(), Selection::Prose));
    assert_eq!(got, ["b.md", "z.md", "a/inner.md", "c/deep/x.md"]);
}

#[test]
fn the_project_config_file_is_never_prose_or_both_but_is_comment_text() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "slopvac.toml", "");
    write(dir.path(), ".slopvac.toml", "");
    write(dir.path(), "a.md", "");
    assert_eq!(
        rel(dir.path(), &run(dir.path(), Selection::Prose)),
        ["a.md"]
    );
    assert_eq!(rel(dir.path(), &run(dir.path(), Selection::Both)), ["a.md"]);
    assert_eq!(
        rel(dir.path(), &run(dir.path(), Selection::CodeComments)),
        [".slopvac.toml", "slopvac.toml"]
    );
}

#[test]
fn every_prose_kind_is_found_regardless_of_case_in_name_order() {
    let dir = TempDir::new().unwrap();
    for name in ["a.md", "b.MDX", "c.markdown", "d.TXT", "e.rst", "F.Html"] {
        write(dir.path(), name, "");
    }
    let found = discover(&[dir.path().to_str().unwrap()], Options::default()).unwrap();
    let kinds: Vec<_> = found.files.iter().map(|f| f.kind.clone()).collect();
    assert_eq!(
        kinds,
        [
            FileKind::Html,
            FileKind::Markdown,
            FileKind::Mdx,
            FileKind::Markdown,
            FileKind::Text,
            FileKind::Rst,
        ]
    );
}

#[test]
fn explicit_uppercase_source_extension_is_collected_in_comment_mode() {
    let dir = TempDir::new().unwrap();
    let source = write(dir.path(), "EXAMPLE.PY", "");
    let found = discover(
        &[source.to_str().unwrap()],
        Options {
            selection: Selection::CodeComments,
            use_gitignore: false,
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(found.files[0].path, source);
    assert_eq!(found.files[0].kind, FileKind::Source("python"));
}

#[test]
fn extensionless_source_names_map_to_a_language() {
    assert_eq!(
        FileKind::from_file_name("Gemfile"),
        Some(FileKind::Source("ruby"))
    );
    assert_eq!(
        FileKind::from_file_name("SConstruct"),
        Some(FileKind::Source("python"))
    );
}

#[test]
fn explicit_unsupported_file_is_an_error_in_comment_mode() {
    let dir = TempDir::new().unwrap();
    let doc = write(dir.path(), "README.md", "");
    let err = discover(
        &[doc.to_str().unwrap()],
        Options {
            selection: Selection::CodeComments,
            use_gitignore: false,
            ..Options::default()
        },
    )
    .unwrap_err();
    assert!(matches!(err, DiscoverError::UnsupportedSource { .. }));
    assert!(
        err.to_string()
            .contains("unsupported source language for '.md'")
    );
}

#[test]
fn explicit_file_outside_the_selection_is_reported_not_dropped_silently() {
    let dir = TempDir::new().unwrap();
    let source = write(dir.path(), "a.py", "");
    let found = discover(&[source.to_str().unwrap()], Options::default()).unwrap();
    assert_eq!(found.files.len(), 0);
    assert_eq!(found.skipped.len(), 1);
    assert_eq!(found.skipped[0].path, source);
}

#[test]
fn a_missing_target_is_an_error() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("nope.md");
    let err = discover(&[missing.to_str().unwrap()], Options::default()).unwrap_err();
    assert!(matches!(err, DiscoverError::NoSuchTarget(_)));
}

#[test]
fn an_absolute_glob_target_matches_files_only_sorted() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "b.md", "");
    write(dir.path(), "a.md", "");
    write(dir.path(), "c.txt", "");
    write(dir.path(), "dir.md/inner.md", "");
    let pattern = format!("{}/*.md", dir.path().display());
    let found = discover(&[pattern.as_str()], Options::default()).unwrap();
    let got: Vec<_> = found.files.into_iter().map(|f| f.path).collect();
    assert_eq!(got, [dir.path().join("a.md"), dir.path().join("b.md")]);
}

#[test]
fn a_glob_with_no_match_is_an_error() {
    let dir = TempDir::new().unwrap();
    let pattern = format!("{}/*.md", dir.path().display());
    let err = discover(&[pattern.as_str()], Options::default()).unwrap_err();
    assert!(matches!(err, DiscoverError::NoSuchTarget(_)));
}

#[test]
fn a_file_named_twice_is_listed_once() {
    let dir = TempDir::new().unwrap();
    let doc = write(dir.path(), "a.md", "");
    let found = discover(
        &[dir.path().to_str().unwrap(), doc.to_str().unwrap()],
        Options::default(),
    )
    .unwrap();
    assert_eq!(found.files.len(), 1);
}

#[test]
fn rst_is_discovered_without_any_converter_check() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "guide.rst", "");
    let found = discover(&[dir.path().to_str().unwrap()], Options::default()).unwrap();
    assert_eq!(found.files[0].kind, FileKind::Rst);
}

// --- .gitignore ---------------------------------------------------------

fn gitignore_run(dir: &TempDir, use_gitignore: bool) -> Vec<String> {
    let found = discover(
        &[dir.path().to_str().unwrap()],
        Options {
            selection: Selection::Prose,
            use_gitignore,
            ..Options::default()
        },
    )
    .unwrap();
    let paths: Vec<_> = found.files.into_iter().map(|f| f.path).collect();
    rel(dir.path(), &paths)
}

fn gitignore_fixture() -> TempDir {
    let dir = TempDir::new().unwrap();
    write(dir.path(), ".gitignore", "drafts/\nscratch.md\n");
    write(dir.path(), "keep.md", "");
    write(dir.path(), "scratch.md", "");
    write(dir.path(), "drafts/wip.md", "");
    dir
}

#[test]
fn gitignore_is_honoured_when_the_setting_is_on() {
    let dir = gitignore_fixture();
    assert_eq!(gitignore_run(&dir, true), ["keep.md"]);
}

#[test]
fn gitignore_is_not_read_when_the_setting_is_off() {
    let dir = gitignore_fixture();
    assert_eq!(
        gitignore_run(&dir, false),
        ["keep.md", "scratch.md", "drafts/wip.md"]
    );
}

#[test]
fn an_explicit_file_is_linted_even_when_gitignored() {
    let dir = gitignore_fixture();
    let ignored = dir.path().join("scratch.md");
    let found = discover(
        &[ignored.to_str().unwrap()],
        Options {
            selection: Selection::Prose,
            use_gitignore: true,
            ..Options::default()
        },
    )
    .unwrap();
    assert_eq!(found.files.len(), 1);
}

// --- symlinks -----------------------------------------------------------

#[cfg(unix)]
mod symlinks {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn walks_neither_list_nor_enter_symlinks() {
        let dir = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        write(outside.path(), "ext.md", "");
        write(dir.path(), "real.md", "");
        symlink(dir.path().join("real.md"), dir.path().join("link.md")).unwrap();
        symlink(outside.path(), dir.path().join("linkdir")).unwrap();
        let got = rel(dir.path(), &run(dir.path(), Selection::Prose));
        assert_eq!(got, ["real.md"]);
    }

    #[test]
    fn a_symlink_named_as_a_target_is_accepted() {
        let dir = TempDir::new().unwrap();
        let real = write(dir.path(), "real.md", "");
        let link = dir.path().join("link.md");
        symlink(&real, &link).unwrap();
        let found = discover(&[link.to_str().unwrap()], Options::default()).unwrap();
        assert_eq!(found.files[0].path, link);
    }

    #[test]
    fn a_symlinked_directory_named_as_a_target_is_walked() {
        let dir = TempDir::new().unwrap();
        write(dir.path(), "docs/a.md", "");
        let link = dir.path().join("link");
        symlink(dir.path().join("docs"), &link).unwrap();
        let got = run(&link, Selection::Prose);
        assert_eq!(got, [link.join("a.md")]);
    }
}

// --- excludes -----------------------------------------------------------

#[test]
fn exclude_patterns_use_gitignore_semantics_relative_to_the_root() {
    let root = Path::new("/project");
    let ex = Excludes::new(
        root,
        &[
            "**/node_modules/**",
            "**/CHANGELOG.md",
            "**/.git/**",
            "drafts/",
        ],
    )
    .unwrap();
    assert!(ex.is_excluded(&root.join("web/node_modules/x/readme.md")));
    assert!(ex.is_excluded(&root.join("CHANGELOG.md")));
    assert!(ex.is_excluded(&root.join("drafts/a.md")));
    assert!(!ex.is_excluded(&root.join("docs/guide.md")));
}

// docs/contract/config.md: Slopvac stops at the first path or directory that a
// pattern matches, so a negated directory does not bring back a file that a
// pattern matches itself.

#[test]
fn a_negated_directory_does_not_bring_back_files_of_a_recursive_glob() {
    // 2.x kept `build/api/` files; 3.0 excludes every file under `build/`.
    let ex = Excludes::new(Path::new("/project"), &["build/**", "!build/api/"]).unwrap();
    assert!(ex.is_excluded(Path::new("/project/build/api/x.md")));
    assert!(ex.is_excluded(Path::new("/project/build/other.md")));
    assert!(!ex.is_excluded(Path::new("/project/src/x.md")));
}

#[test]
fn a_negated_directory_does_not_bring_back_a_file_the_pattern_matches() {
    // 2.x lints `keep/a.md`; 3.0 excludes it.
    let ex = Excludes::new(Path::new("/project"), &["*.md", "!keep/"]).unwrap();
    assert!(ex.is_excluded(Path::new("/project/keep/a.md")));
    assert!(ex.is_excluded(Path::new("/project/other/a.md")));
    assert!(!ex.is_excluded(Path::new("/project/keep/a.txt")));
}

#[test]
fn a_path_outside_the_root_matches_no_exclude() {
    // docs/contract/config.md: the 2.x fallback to the bare file name is removed.
    let ex = Excludes::new(Path::new("/project"), &["/README.md", "**/CHANGELOG.md"]).unwrap();
    assert!(!ex.is_excluded(Path::new("/elsewhere/README.md")));
    assert!(!ex.is_excluded(Path::new("/elsewhere/CHANGELOG.md")));
}

// --- fix round 1 regressions ---------------------------------------------

/// Rows are generated from the 2.x `pathspec` reference by
/// `scripts/discover_exclude_parity.py`. Rows listed in `DEPARTURES` are the
/// 3.0 changes that `docs/contract/config.md` documents: the expected value is
/// inverted for them.
#[test]
fn exclude_matches_the_pathspec_reference() {
    // 2.x kept `keep/a.md`; 3.0 stops at the file, which `*.md` matches itself.
    const DEPARTURES: [(&str, &str); 1] = [("*.md\u{1f}!keep/", "keep/a.md")];
    let table = include_str!("../../tests/fixtures/exclude_parity.tsv");
    let root = Path::new("/project");
    let mut failures = Vec::new();
    for line in table.lines() {
        let mut cols = line.split('\t');
        let patterns: Vec<&str> = cols.next().unwrap().split('\u{1f}').collect();
        let path = cols.next().unwrap();
        let mut expected = cols.next().unwrap() == "1";
        if DEPARTURES.contains(&(patterns.join("\u{1f}").as_str(), path)) {
            expected = !expected;
        }
        let got = Excludes::new(root, &patterns)
            .unwrap()
            .is_excluded(&root.join(path));
        if got != expected {
            failures.push(format!(
                "{patterns:?} {path}: pathspec={expected} rust={got}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_relative_root_is_stripped_once() {
    let ex = Excludes::new(Path::new("docs"), &["/docs/**"]).unwrap();
    assert!(ex.is_excluded(Path::new("docs/docs/readme.md")));
    assert!(!ex.is_excluded(Path::new("docs/readme.md")));
}

#[test]
fn a_rejected_exclude_pattern_is_an_error() {
    let err = Excludes::new(Path::new("/project"), &["[z-a]"]).unwrap_err();
    assert!(err.to_string().starts_with("invalid exclude pattern"));
}

#[test]
fn a_malformed_glob_target_is_an_error() {
    let dir = TempDir::new().unwrap();
    let pattern = format!("{}/[unclosed", dir.path().display());
    let err = discover(&[pattern.as_str()], Options::default()).unwrap_err();
    assert!(matches!(err, DiscoverError::InvalidGlob { .. }));
}

#[test]
fn a_dot_slash_relative_glob_matches_like_the_bare_form() {
    // `cargo test` runs in the package directory.
    let opts = Options {
        selection: Selection::CodeComments,
        use_gitignore: false,
        ..Options::default()
    };
    let plain = discover(&["src/discover/*.rs"], opts.clone()).unwrap();
    let prefixed = discover(&["./src/discover/*.rs"], opts).unwrap();
    let sources = fs::read_dir("src/discover")
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|x| x == "rs")
        })
        .count();
    assert_eq!(plain.files.len(), sources);
    assert_eq!(prefixed, plain);
}

#[cfg(unix)]
#[test]
fn a_glob_walk_reports_an_unreadable_directory() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().unwrap();
    write(dir.path(), "ok.md", "");
    let locked = dir.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable = fs::read_dir(&locked).is_err();
    let pattern = format!("{}/**/*.md", dir.path().display());
    let result = discover(&[pattern.as_str()], Options::default());
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    if !unreadable {
        return; // running as root: permissions are not enforced
    }
    assert!(matches!(result, Err(DiscoverError::Walk { .. })));
}

#[test]
fn gitignore_in_a_parent_directory_applies_to_a_nested_target() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), ".git/HEAD", "");
    write(dir.path(), ".gitignore", "docs/skip.md\n");
    write(dir.path(), "docs/keep.md", "");
    write(dir.path(), "docs/skip.md", "");
    let nested = dir.path().join("docs");
    let found = discover(
        &[nested.to_str().unwrap()],
        Options {
            selection: Selection::Prose,
            use_gitignore: true,
            ..Options::default()
        },
    )
    .unwrap();
    let got: Vec<_> = found.files.into_iter().map(|f| f.path).collect();
    assert_eq!(got, [nested.join("keep.md")]);
}
fn prose_gitignore(target: &Path) -> Vec<PathBuf> {
    let found = discover(
        &[target.to_str().unwrap()],
        Options {
            use_gitignore: true,
            ..Options::default()
        },
    )
    .unwrap();
    found.files.into_iter().map(|f| f.path).collect()
}

#[test]
fn gitignore_above_the_repository_root_is_not_applied() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), ".gitignore", "*.md\n");
    let repo = dir.path().join("repo");
    write(&repo, ".git/HEAD", "");
    write(&repo, ".gitignore", "skip.md\n");
    write(&repo, "docs/keep.md", "");
    write(&repo, "docs/skip.md", "");
    assert_eq!(
        prose_gitignore(&repo.join("docs")),
        [repo.join("docs/keep.md")]
    );
}

#[test]
fn a_git_file_marks_the_repository_root_like_a_git_directory() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), ".gitignore", "*.md\n");
    let repo = dir.path().join("repo");
    write(&repo, ".git", "gitdir: ../elsewhere\n");
    write(&repo, ".gitignore", "skip.md\n");
    write(&repo, "keep.md", "");
    write(&repo, "skip.md", "");
    assert_eq!(prose_gitignore(&repo), [repo.join("keep.md")]);
}

#[test]
fn without_a_repository_only_the_target_and_below_are_read() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), ".gitignore", "outer.md\n");
    write(dir.path(), "docs/.gitignore", "inner.md\n");
    write(dir.path(), "docs/outer.md", "");
    write(dir.path(), "docs/inner.md", "");
    write(dir.path(), "docs/keep.md", "");
    let got = prose_gitignore(&dir.path().join("docs"));
    assert_eq!(
        got,
        [
            dir.path().join("docs/keep.md"),
            dir.path().join("docs/outer.md")
        ]
    );
}

#[test]
fn git_info_exclude_applies_inside_a_repository() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), ".git/info/exclude", "private.md\n");
    write(dir.path(), "private.md", "");
    write(dir.path(), "public.md", "");
    assert_eq!(prose_gitignore(dir.path()), [dir.path().join("public.md")]);
}

// --- excludes inside discover ---------------------------------------------

fn with_excludes(root: &Path, patterns: &[&str]) -> Options {
    Options {
        excludes: Some(Excludes::new(root, patterns).unwrap()),
        ..Options::default()
    }
}

#[test]
fn walked_files_matching_an_exclude_are_dropped() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "keep.md", "");
    write(dir.path(), "CHANGELOG.md", "");
    write(dir.path(), "sub/CHANGELOG.md", "");
    let opts = with_excludes(dir.path(), &["**/CHANGELOG.md"]);
    let found = discover(&[dir.path().to_str().unwrap()], opts).unwrap();
    let got: Vec<_> = found.files.into_iter().map(|f| f.path).collect();
    assert_eq!(got, [dir.path().join("keep.md")]);
}

#[test]
fn a_negated_exclude_pattern_reincludes_a_walked_file() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "docs/other.md", "");
    write(dir.path(), "docs/keep.md", "");
    let opts = with_excludes(dir.path(), &["docs/", "!docs/keep.md"]);
    let found = discover(&[dir.path().to_str().unwrap()], opts).unwrap();
    let got: Vec<_> = found.files.into_iter().map(|f| f.path).collect();
    assert_eq!(got, [dir.path().join("docs/keep.md")]);
}

#[test]
fn an_explicit_file_matching_an_exclude_is_skipped_with_a_reason() {
    // 2.x applied `exclude` to every collected path, explicit ones included
    // (pipeline.py `config.is_excluded`); config.md does not change that.
    let dir = TempDir::new().unwrap();
    let doc = write(dir.path(), "CHANGELOG.md", "");
    let opts = with_excludes(dir.path(), &["**/CHANGELOG.md"]);
    let found = discover(&[doc.to_str().unwrap()], opts).unwrap();
    assert_eq!(found.files.len(), 0);
    assert_eq!(found.skipped.len(), 1);
    assert_eq!(found.skipped[0].path, doc);
    assert!(found.skipped[0].reason.contains("exclude"));
}

#[test]
fn glob_matches_are_filtered_by_excludes() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "a.md", "");
    write(dir.path(), "b.md", "");
    let opts = with_excludes(dir.path(), &["b.md"]);
    let pattern = format!("{}/*.md", dir.path().display());
    let found = discover(&[pattern.as_str()], opts).unwrap();
    let got: Vec<_> = found.files.into_iter().map(|f| f.path).collect();
    assert_eq!(got, [dir.path().join("a.md")]);
}

#[cfg(unix)]
#[test]
fn exclude_roots_are_compared_after_resolving_symlinks() {
    let dir = TempDir::new().unwrap();
    let real = dir.path().join("real");
    write(&real, "docs/a.md", "");
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let ex = Excludes::new(&alias, &["/docs/**"]).unwrap();
    assert!(ex.is_excluded(&real.join("docs/a.md")));
    assert!(!ex.is_excluded(&real.join("other/a.md")));
}

// --- glob traversal bounds ---------------------------------------------------

#[cfg(unix)]
mod locked {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// Run `f` with `dir` unreadable; `None` when permissions are not enforced.
    fn with_locked<T>(dir: &Path, f: impl FnOnce() -> T) -> Option<T> {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).unwrap();
        let enforced = fs::read_dir(dir).is_err();
        let out = f();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
        enforced.then_some(out)
    }

    #[test]
    fn a_single_level_glob_does_not_descend_into_subdirectories() {
        let dir = TempDir::new().unwrap();
        write(dir.path(), "docs/a.md", "");
        let locked = dir.path().join("docs/locked");
        fs::create_dir(&locked).unwrap();
        let pattern = format!("{}/docs/*.md", dir.path().display());
        let result = with_locked(&locked, || {
            discover(&[pattern.as_str()], Options::default())
        });
        if let Some(result) = result {
            let got: Vec<_> = result.unwrap().files.into_iter().map(|f| f.path).collect();
            assert_eq!(got, [dir.path().join("docs/a.md")]);
        }
    }

    #[test]
    fn directories_that_cannot_match_a_prefix_are_not_read() {
        let dir = TempDir::new().unwrap();
        write(dir.path(), "a1/x.md", "");
        let locked = dir.path().join("b1");
        fs::create_dir(&locked).unwrap();
        let pattern = format!("{}/a*/x.md", dir.path().display());
        let result = with_locked(&locked, || {
            discover(&[pattern.as_str()], Options::default())
        });
        if let Some(result) = result {
            let got: Vec<_> = result.unwrap().files.into_iter().map(|f| f.path).collect();
            assert_eq!(got, [dir.path().join("a1/x.md")]);
        }
    }

    #[test]
    fn a_brace_glob_without_recursion_does_not_descend() {
        let dir = TempDir::new().unwrap();
        write(dir.path(), "docs/a.md", "");
        write(dir.path(), "docs/b.txt", "");
        let locked = dir.path().join("docs/locked");
        fs::create_dir(&locked).unwrap();
        let pattern = dir
            .path()
            .join("docs")
            .join("*.{md,txt}")
            .display()
            .to_string();
        let result = with_locked(&locked, || {
            discover(&[pattern.as_str()], Options::default())
        });
        if let Some(result) = result {
            let got: Vec<_> = result.unwrap().files.into_iter().map(|f| f.path).collect();
            assert_eq!(
                got,
                [dir.path().join("docs/a.md"), dir.path().join("docs/b.txt")]
            );
        }
    }

    #[test]
    fn a_recursive_glob_prunes_directories_before_the_double_star() {
        let dir = TempDir::new().unwrap();
        write(dir.path(), "docs/public1/deep/a.md", "");
        let locked = dir.path().join("docs/private");
        fs::create_dir_all(&locked).unwrap();
        let pattern = format!("{}/docs/public*/**/*.md", dir.path().display());
        let result = with_locked(&locked, || {
            discover(&[pattern.as_str()], Options::default())
        });
        if let Some(result) = result {
            let got: Vec<_> = result.unwrap().files.into_iter().map(|f| f.path).collect();
            assert_eq!(got, [dir.path().join("docs/public1/deep/a.md")]);
        }
    }

    #[test]
    fn a_recursive_glob_still_reports_an_unreadable_directory() {
        let dir = TempDir::new().unwrap();
        write(dir.path(), "docs/a.md", "");
        let locked = dir.path().join("docs/locked");
        fs::create_dir(&locked).unwrap();
        let pattern = format!("{}/docs/**/*.md", dir.path().display());
        let result = with_locked(&locked, || {
            discover(&[pattern.as_str()], Options::default())
        });
        if let Some(result) = result {
            assert!(matches!(result, Err(DiscoverError::Walk { .. })));
        }
    }
}

#[test]
fn brace_alternatives_may_hold_separators_and_nest() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "a/x.md", "");
    write(dir.path(), "b/c/x.md", "");
    write(dir.path(), "d/x.md", "");
    write(dir.path(), "b/x.md", "");
    for pattern in ["{a,b/c}/x.md", "{a,{b/c,zz}}/x.md"] {
        let full = dir.path().join(pattern).display().to_string();
        let found = discover(&[full.as_str()], Options::default()).unwrap();
        let got: Vec<_> = found.files.into_iter().map(|f| f.path).collect();
        assert_eq!(
            got,
            [dir.path().join("a/x.md"), dir.path().join("b/c/x.md")],
            "{pattern}"
        );
    }
}

#[test]
fn overlapping_brace_alternatives_list_each_file_once() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "a.md", "");
    let full = dir.path().join("{a,a*}.md").display().to_string();
    let found = discover(&[full.as_str()], Options::default()).unwrap();
    assert_eq!(found.files.len(), 1);
}

#[test]
fn too_many_brace_alternatives_are_rejected() {
    let dir = TempDir::new().unwrap();
    let groups = ["{a,b}"; 11].join("/");
    let full = dir.path().join(&groups).display().to_string();
    let err = discover(&[full.as_str()], Options::default()).unwrap_err();
    assert!(matches!(
        err,
        DiscoverError::TooManyAlternatives { limit: 1024, .. }
    ));
}

#[test]
fn parent_traversal_in_a_target_does_not_leak_into_exclude_matching() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    write(&root, "drafts/wip.md", "");
    write(&root, "docs/guide.md", "");
    let target = root.join("drafts/../docs");
    let opts = with_excludes(&root, &["drafts/"]);
    let found = discover(&[target.to_str().unwrap()], opts).unwrap();
    let got: Vec<_> = found.files.into_iter().map(|f| f.path).collect();
    assert_eq!(got, [root.join("docs/guide.md")]);
}

#[test]
fn lexical_dot_dot_is_collapsed_when_the_path_does_not_exist() {
    let root = Path::new("/project");
    let ex = Excludes::new(root, &["drafts/"]).unwrap();
    assert!(!ex.is_excluded(Path::new("/project/drafts/../docs/guide.md")));
    assert!(ex.is_excluded(Path::new("/project/docs/../drafts/wip.md")));
}

#[test]
fn the_root_itself_is_never_excluded() {
    let ex = Excludes::new(Path::new("/project"), &["*", "**", "/", "project"]).unwrap();
    assert!(!ex.is_excluded(Path::new("/project")));
    assert!(!ex.is_excluded(Path::new("/project/.")));
    assert!(ex.is_excluded(Path::new("/project/a.md")));
}

#[cfg(unix)]
mod symlink_paths {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn dot_dot_after_a_symlinked_directory_follows_the_link() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write(&root, "README.md", "root");
        write(&root, "manuals/README.md", "manuals");
        write(&root, "manuals/current/page.md", "");
        symlink(root.join("manuals/current"), root.join("docs-link")).unwrap();
        let target = root.join("docs-link/../README.md");
        let found = discover(&[target.to_str().unwrap()], Options::default()).unwrap();
        let got: Vec<_> = found.files.into_iter().map(|f| f.path).collect();
        assert_eq!(got, [root.join("manuals/README.md")]);
    }

    #[test]
    fn a_symlink_named_last_after_dot_dot_stays_a_symlink() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write(&root, "sub/real.md", "");
        symlink(root.join("sub/real.md"), root.join("link.md")).unwrap();
        let target = root.join("sub/../link.md");
        let found = discover(&[target.to_str().unwrap()], Options::default()).unwrap();
        assert_eq!(found.files[0].path, root.join("link.md"));
    }

    fn external_link() -> (TempDir, PathBuf, PathBuf) {
        let dir = TempDir::new().unwrap();
        let root = dir.path().canonicalize().unwrap().join("repo");
        let shared = dir.path().canonicalize().unwrap().join("shared");
        write(&shared, "guide.md", "");
        fs::create_dir_all(&root).unwrap();
        symlink(shared.join("guide.md"), root.join("linked.md")).unwrap();
        (dir, root, shared)
    }

    #[test]
    fn an_external_symlink_is_excluded_by_its_repository_path() {
        let (_dir, root, _shared) = external_link();
        let ex = Excludes::new(&root, &["/linked.md"]).unwrap();
        assert!(ex.is_excluded(&root.join("linked.md")));
    }

    #[test]
    fn an_external_symlink_is_not_excluded_by_a_pattern_for_its_target() {
        let (_dir, root, _shared) = external_link();
        let ex = Excludes::new(&root, &["guide.md", "/shared/"]).unwrap();
        assert!(!ex.is_excluded(&root.join("linked.md")));
    }
}

#[cfg(unix)]
mod internal_symlink_excludes {
    use std::os::unix::fs::symlink;

    use super::*;

    /// `repo/docs/link.md` points at `repo/archive/real.md`, both inside the project.
    fn fixture() -> (TempDir, PathBuf) {
        let dir = TempDir::new().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write(&root, "archive/real.md", "");
        fs::create_dir_all(root.join("docs")).unwrap();
        symlink(root.join("archive/real.md"), root.join("docs/link.md")).unwrap();
        (dir, root)
    }

    #[test]
    fn an_exclude_for_the_links_repository_path_applies() {
        let (_dir, root) = fixture();
        let ex = Excludes::new(&root, &["/docs/link.md"]).unwrap();
        assert!(ex.is_excluded(&root.join("docs/link.md")));
    }

    #[test]
    fn an_exclude_for_the_links_destination_does_not_apply_to_the_link() {
        let (_dir, root) = fixture();
        let ex = Excludes::new(&root, &["/archive/"]).unwrap();
        assert!(!ex.is_excluded(&root.join("docs/link.md")));
        assert!(ex.is_excluded(&root.join("archive/real.md")));
    }
}

#[cfg(unix)]
mod target_forms {
    use std::os::unix::fs::symlink;

    use super::*;

    /// `docs-link` points at `manuals/current`, so `docs-link/..` is `manuals`.
    fn layout() -> (TempDir, PathBuf) {
        let dir = TempDir::new().unwrap();
        let root = dir.path().canonicalize().unwrap();
        write(&root, "README.md", "root");
        write(&root, "manuals/README.md", "manuals");
        write(&root, "manuals/current/page.md", "");
        symlink(root.join("manuals/current"), root.join("docs-link")).unwrap();
        (dir, root)
    }

    fn run(target: &str, root: &Path, excludes: &[&str]) -> Vec<PathBuf> {
        let options = Options {
            excludes: Some(Excludes::new(root, excludes).unwrap()),
            ..Options::default()
        };
        discover(&[target], options)
            .unwrap()
            .files
            .into_iter()
            .map(|f| f.path)
            .collect()
    }

    /// The same documents named as a directory, a file, a glob and a recursive
    /// glob, all through the symlinked parent, must select and exclude alike.
    fn forms(root: &Path) -> Vec<String> {
        let r = root.display();
        vec![
            format!("{r}/docs-link/../README.md"),
            format!("{r}/docs-link/../*.md"),
            format!("{r}/docs-link/../**/README.md"),
            format!("{r}/docs-link/../{{README,none}}.md"),
        ]
    }

    #[test]
    fn every_target_form_selects_the_resolved_document() {
        let (_dir, root) = layout();
        for target in forms(&root) {
            assert_eq!(
                run(&target, &root, &[]),
                [root.join("manuals/README.md")],
                "{target}"
            );
        }
    }

    #[test]
    fn every_target_form_is_excluded_by_the_resolved_repository_path() {
        let (_dir, root) = layout();
        for target in forms(&root) {
            assert_eq!(
                run(&target, &root, &["/manuals/"]),
                Vec::<PathBuf>::new(),
                "{target}"
            );
        }
    }

    #[test]
    fn every_target_form_ignores_an_exclude_for_the_unresolved_path() {
        let (_dir, root) = layout();
        for target in forms(&root) {
            assert_eq!(
                run(&target, &root, &["/README.md"]),
                [root.join("manuals/README.md")],
                "{target}"
            );
        }
    }

    #[test]
    fn a_directory_target_through_the_symlinked_parent_selects_and_excludes_the_same_way() {
        let (_dir, root) = layout();
        let target = format!("{}/docs-link/..", root.display());
        let all = [
            root.join("manuals/README.md"),
            root.join("manuals/current/page.md"),
        ];
        assert_eq!(run(&target, &root, &[]), all);
        assert_eq!(run(&target, &root, &["/README.md"]), all);
        assert_eq!(run(&target, &root, &["/manuals/"]), Vec::<PathBuf>::new());
    }
}

// --- Binary containers (`Options::binary`) ---

fn binary_run(target: &Path, binary: bool) -> Vec<(String, FileKind)> {
    let options = Options::default()
        .with_selection(Selection::Prose)
        .with_binary(binary);
    let found = discover(&[target.to_str().unwrap()], options).unwrap();
    found
        .files
        .into_iter()
        .map(|f| {
            (
                f.path.file_name().unwrap().to_string_lossy().into_owned(),
                f.kind,
            )
        })
        .collect()
}

#[test]
fn a_walk_with_binary_selects_the_names_of_listed_formats_only() {
    let dir = TempDir::new().unwrap();
    for name in [
        "a.drawio.png",
        "b.excalidraw.png",
        "c.docm",
        "d.ots",
        "e.PPTX",
        "figure.png",
        "book.epub",
        "paper.pdf",
        "book.zip",
    ] {
        write(dir.path(), name, "");
    }
    let got = binary_run(dir.path(), true);
    let want: Vec<(String, FileKind)> = [
        "a.drawio.png",
        "b.excalidraw.png",
        "c.docm",
        "d.ots",
        "e.PPTX",
    ]
    .into_iter()
    .map(|n| (n.to_owned(), FileKind::Binary))
    .collect();
    assert_eq!(got, want);
}

#[test]
fn a_walk_without_binary_selects_no_container() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "README.md", "");
    write(dir.path(), "report.docx", "");
    write(dir.path(), "flow.drawio.png", "");
    assert_eq!(
        binary_run(dir.path(), false),
        [("README.md".to_owned(), FileKind::Markdown)]
    );
}

#[rstest::rstest]
#[case::bare_png("figure.png")]
#[case::epub("book.epub")]
#[case::pdf("paper.pdf")]
#[case::office("report.docx")]
fn a_named_file_with_binary_selects_every_name_of_the_format_table(#[case] name: &str) {
    let dir = TempDir::new().unwrap();
    let path = write(dir.path(), name, "");
    assert_eq!(
        binary_run(&path, true),
        [(name.to_owned(), FileKind::Binary)]
    );
}

#[test]
fn a_named_file_outside_the_format_table_is_skipped_with_binary() {
    let dir = TempDir::new().unwrap();
    let path = write(dir.path(), "book.zip", "");
    let options = Options::default().with_binary(true);
    let found = discover(&[path.to_str().unwrap()], options).unwrap();
    assert_eq!(found.files, []);
    assert_eq!(found.skipped.len(), 1);
}

#[test]
fn a_code_comment_walk_ignores_binary() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "report.docx", "");
    write(dir.path(), "main.rs", "");
    let options = Options::default()
        .with_selection(Selection::CodeComments)
        .with_binary(true);
    let found = discover(&[dir.path().to_str().unwrap()], options).unwrap();
    let kinds: Vec<FileKind> = found.files.into_iter().map(|f| f.kind).collect();
    assert_eq!(kinds, [FileKind::Source("rust")]);
}

/// Whether each file `targets` reach was named, by file name.
fn provenance(targets: &[&Path]) -> Vec<(String, bool)> {
    let targets: Vec<&str> = targets.iter().map(|t| t.to_str().unwrap()).collect();
    let found = discover(&targets, Options::default().with_binary(true)).unwrap();
    found
        .files
        .into_iter()
        .map(|f| {
            (
                f.path.file_name().unwrap().to_string_lossy().into_owned(),
                f.named,
            )
        })
        .collect()
}

#[test]
fn a_walked_file_is_not_named() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "letter.ott", "");
    assert_eq!(
        provenance(&[dir.path()]),
        [("letter.ott".to_owned(), false)]
    );
}

#[test]
fn a_file_named_as_a_target_is_named() {
    let dir = TempDir::new().unwrap();
    let path = write(dir.path(), "letter.ott", "");
    assert_eq!(provenance(&[&path]), [("letter.ott".to_owned(), true)]);
}

#[test]
fn a_file_matched_by_a_glob_is_named() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "letter.ott", "");
    let glob = dir.path().join("*.ott");
    assert_eq!(provenance(&[&glob]), [("letter.ott".to_owned(), true)]);
}

#[test]
fn a_walked_file_also_named_later_is_named() {
    let dir = TempDir::new().unwrap();
    let path = write(dir.path(), "letter.ott", "");
    assert_eq!(
        provenance(&[dir.path(), &path]),
        [("letter.ott".to_owned(), true)]
    );
}

/// The kind, file name and provenance of each file that `targets` reach, in order.
#[cfg(unix)]
fn listings(root: &Path, targets: &[&str]) -> Vec<(String, FileKind, bool)> {
    let targets: Vec<String> = targets
        .iter()
        .map(|t| root.join(t).to_string_lossy().into_owned())
        .collect();
    let found = discover(&targets, Options::default().with_binary(true)).unwrap();
    found
        .files
        .into_iter()
        .map(|f| {
            let name = f.path.file_name().unwrap().to_string_lossy().into_owned();
            (name, f.kind, f.named)
        })
        .collect()
}

/// A named `flow.drawio.png` link to a walked `blob.md` lists the file once, as the named
/// diagram, whichever target comes first.
#[cfg(unix)]
#[rstest::rstest]
#[case::walk_first(&["docs", "flow.drawio.png"])]
#[case::link_first(&["flow.drawio.png", "docs"])]
fn a_named_binary_link_to_a_walked_file_takes_the_link_kind(#[case] targets: &[&str]) {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "docs/blob.md", "");
    std::os::unix::fs::symlink("docs/blob.md", dir.path().join("flow.drawio.png")).unwrap();
    assert_eq!(
        listings(dir.path(), targets),
        [("flow.drawio.png".to_owned(), FileKind::Binary, true)]
    );
}
