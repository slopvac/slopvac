//! Safety and fidelity tests for `slopvac setup`: containment, scale, line endings.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::Path;

use slopvac_agents::block;
use slopvac_agents::content::{self, BlockKind};
use slopvac_agents::managed;
use slopvac_agents::setup::{Options, execute};

fn opts(root: &Path, harness: &str) -> Options {
    Options {
        harness: Some(harness.into()),
        list: false,
        remove: false,
        check: false,
        root: root.into(),
        block: BlockKind::Standard,
        no_skill: false,
        agent: true,
        reviewer_model: None,
    }
}

#[cfg(unix)]
fn is_empty(dir: &Path) -> bool {
    fs::read_dir(dir).unwrap().next().is_none()
}

#[cfg(unix)]
mod containment {
    use super::*;
    use std::os::unix::fs::symlink;

    /// Each harness directory that setup writes through, as a symlink to outside the project.
    const DIRS: [(&str, &str); 4] = [
        ("claude", ".claude"),
        ("opencode", ".agents"),
        ("opencode", ".opencode"),
        ("kiro", ".kiro"),
    ];

    #[test]
    fn an_ancestor_symlinked_outside_is_refused_by_install_check_and_remove() {
        for (harness, link) in DIRS {
            let project = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            symlink(outside.path(), project.path().join(link)).unwrap();
            for (check, remove) in [(false, false), (true, false), (false, true)] {
                let o = Options {
                    check,
                    remove,
                    agent: harness != "kiro",
                    ..opts(project.path(), harness)
                };
                match execute(&o) {
                    Err(e) => assert_eq!(e.code(), "steering-unsafe-target", "{harness} {link}"),
                    Ok(out) => assert_ne!(out.exit, 0, "{harness} {link} {check} {remove}"),
                }
                assert!(is_empty(outside.path()), "{harness} {link} wrote outside");
            }
        }
    }

    #[test]
    fn a_swapped_ancestor_cannot_redirect_a_later_run() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        execute(&opts(project.path(), "claude")).unwrap();
        fs::rename(
            project.path().join(".claude"),
            project.path().join(".claude-real"),
        )
        .unwrap();
        symlink(outside.path(), project.path().join(".claude")).unwrap();
        let err = execute(&Options {
            remove: true,
            ..opts(project.path(), "claude")
        })
        .unwrap_err();
        assert_eq!(err.code(), "steering-unsafe-target");
        assert!(is_empty(outside.path()));
        assert!(
            project
                .path()
                .join(".claude-real/skills/slopvac-prose/SKILL.md")
                .exists()
        );
    }

    #[test]
    fn steering_file_symlinked_outside_is_refused_absolute_and_relative() {
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("elsewhere.md");
        fs::write(&target, "keep\n").unwrap();
        for link in [target.clone(), Path::new("../elsewhere.md").to_path_buf()] {
            let project = tempfile::tempdir_in(outside.path()).unwrap();
            symlink(&link, project.path().join("CLAUDE.md")).unwrap();
            let err = execute(&opts(project.path(), "claude")).unwrap_err();
            assert_eq!(err.code(), "steering-unsafe-target", "{link:?}");
            assert_eq!(fs::read_to_string(&target).unwrap(), "keep\n");
        }
    }

    #[test]
    fn symlinks_that_stay_inside_the_project_work_and_survive() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("AGENTS.md"), "# Mine\n").unwrap();
        symlink("AGENTS.md", project.path().join("CLAUDE.md")).unwrap();
        fs::create_dir(project.path().join("shared")).unwrap();
        symlink("shared", project.path().join(".agents")).unwrap();
        execute(&Options {
            agent: false,
            ..opts(project.path(), "claude")
        })
        .unwrap();
        assert!(
            fs::symlink_metadata(project.path().join("CLAUDE.md"))
                .unwrap()
                .is_symlink()
        );
        assert!(
            fs::read_to_string(project.path().join("AGENTS.md"))
                .unwrap()
                .contains("slopvac:begin")
        );
        execute(&Options {
            agent: false,
            ..opts(project.path(), "opencode")
        })
        .unwrap();
        assert!(
            project
                .path()
                .join("shared/skills/slopvac-prose/SKILL.md")
                .exists()
        );
    }

    #[test]
    fn symlinks_into_dot_git_are_refused_for_files_and_ancestors() {
        let cases = [
            ("CLAUDE.md", ".git/config"),
            ("CLAUDE.md", ".git/info/x.md"),
            ("CLAUDE.md", "docs/../.git/y.md"),
            ("CLAUDE.md", ".Git/info/x.md"),
            ("CLAUDE.md", ".GIT/y.md"),
            ("CLAUDE.md", "docs/../.gIt/y.md"),
            (".claude", ".git"),
            (".claude", ".Git"),
            (".claude", ".GIT"),
            (".claude", "sub/../.gIT"),
            (".claude", "sub/../.git"),
        ];
        for (link, to) in cases {
            let project = tempfile::tempdir().unwrap();
            let git = project.path().join(".git");
            fs::create_dir_all(git.join("info")).unwrap();
            fs::create_dir(project.path().join("docs")).unwrap();
            fs::create_dir(project.path().join("sub")).unwrap();
            fs::write(git.join("config"), "[core]\n").unwrap();
            symlink(to, project.path().join(link)).unwrap();
            for (check, remove) in [(false, false), (true, false), (false, true)] {
                let o = Options {
                    check,
                    remove,
                    ..opts(project.path(), "claude")
                };
                match execute(&o) {
                    Err(e) => assert_eq!(e.code(), "steering-unsafe-target", "{link}->{to}"),
                    Ok(out) => assert_ne!(out.exit, 0, "{link}->{to} {check} {remove}"),
                }
            }
            assert_eq!(fs::read_to_string(git.join("config")).unwrap(), "[core]\n");
            assert!(!git.join("info/x.md").exists() && !git.join("y.md").exists());
            assert_eq!(fs::read_dir(&git).unwrap().count(), 2, "{link}->{to}");
        }
    }

    #[test]
    fn a_symlink_to_a_non_markdown_file_is_refused() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("notes.txt"), "keep\n").unwrap();
        symlink("notes.txt", project.path().join("CLAUDE.md")).unwrap();
        let err = execute(&opts(project.path(), "claude")).unwrap_err();
        assert_eq!(err.code(), "steering-unsafe-target");
        assert_eq!(
            fs::read_to_string(project.path().join("notes.txt")).unwrap(),
            "keep\n"
        );
    }

    #[test]
    fn a_symlink_loop_is_refused() {
        let project = tempfile::tempdir().unwrap();
        symlink("CLAUDE.md", project.path().join("CLAUDE.md")).unwrap();
        let err = execute(&opts(project.path(), "claude")).unwrap_err();
        assert_eq!(err.code(), "steering-unsafe-target");
    }
}

#[test]
fn remove_restores_the_original_bytes_for_every_line_ending() {
    let cases = [
        "",
        "# A\n",
        "# A\n\nText\n",
        "# A\r\n\r\nText\r\n",
        "# A\r\rText\r",
        "\u{feff}# A\n",
        "```md\n<!-- slopvac:begin -->\n```\n",
        "# A\n\n<!-- x -->\n\nMore\n",
        "# A",
        "# A\n\n\n",
        "# A\r\n\r\n\r\n",
        "# A\r\r\r",
        "# A\n  \n",
        "\n",
        "\n\n",
        "# A\n```\ncode\n```",
        "a\nb\r",
        "a\r\nb\n",
        "a\nb\r\n",
        "a\rb\n",
        "a\nb\rc",
    ];
    for original in cases {
        let project = tempfile::tempdir().unwrap();
        let file = project.path().join("CLAUDE.md");
        fs::write(&file, original).unwrap();
        let o = Options {
            agent: false,
            no_skill: true,
            ..opts(project.path(), "claude")
        };
        execute(&o).unwrap();
        let installed = fs::read_to_string(&file).unwrap();
        assert!(installed.contains("slopvac:begin"), "{original:?}");
        execute(&o).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            installed,
            "idempotent {original:?}"
        );
        execute(&Options { remove: true, ..o }).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), original, "{original:?}");
    }
}

#[test]
fn the_block_uses_the_file_line_ending() {
    let cases = [("# A\r\n", "\r\n"), ("# A\r", "\r"), ("# A\n", "\n")];
    for (original, nl) in cases {
        let project = tempfile::tempdir().unwrap();
        let file = project.path().join("CLAUDE.md");
        fs::write(&file, original).unwrap();
        execute(&Options {
            agent: false,
            no_skill: true,
            ..opts(project.path(), "claude")
        })
        .unwrap();
        let text = fs::read_to_string(&file).unwrap();
        let stripped = text.replace(nl, "");
        assert!(
            !stripped.contains(['\r', '\n']),
            "{original:?}: mixed line endings"
        );
    }
}

#[test]
fn a_file_without_a_final_newline_keeps_none_after_remove() {
    let project = tempfile::tempdir().unwrap();
    let file = project.path().join("CLAUDE.md");
    fs::write(&file, "# A").unwrap();
    let o = Options {
        agent: false,
        no_skill: true,
        ..opts(project.path(), "claude")
    };
    execute(&o).unwrap();
    execute(&Options { remove: true, ..o }).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "# A");
}

#[test]
fn a_lone_cr_after_lf_lines_does_not_merge_into_crlf() {
    let project = tempfile::tempdir().unwrap();
    let file = project.path().join("CLAUDE.md");
    fs::write(&file, "a\nb\r").unwrap();
    let o = Options {
        agent: false,
        no_skill: true,
        ..opts(project.path(), "claude")
    };
    execute(&o).unwrap();
    let installed = fs::read(&file).unwrap();
    assert!(installed.starts_with(b"a\nb\r\r<!-- slopvac:begin -->"));
    execute(&Options { remove: true, ..o }).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"a\nb\r");
}

mod all_or_nothing {
    use super::*;
    use slopvac_agents::AgentsError;
    use slopvac_agents::harness::SKILL_NAME;

    #[test]
    fn a_foreign_skill_file_stops_install_before_the_steering_file_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join(".claude/skills").join(SKILL_NAME);
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), "mine\n").unwrap();
        let err = execute(&opts(dir.path(), "claude")).unwrap_err();
        assert_eq!(err.code(), "steering-not-managed");
        assert_eq!(
            err.to_string(),
            format!(
                ".claude/skills/{SKILL_NAME}/SKILL.md is not a slopvac-managed file; \
                 move it aside to install it"
            )
        );
        assert!(!dir.path().join("CLAUDE.md").exists());
        assert!(!dir.path().join(".claude/agents").exists());
        assert_eq!(
            fs::read_to_string(skill.join("SKILL.md")).unwrap(),
            "mine\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_late_write_failure_lists_the_files_already_changed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join(".claude/skills").join(SKILL_NAME);
        fs::create_dir_all(&skill).unwrap();
        fs::set_permissions(&skill, fs::Permissions::from_mode(0o555)).unwrap();
        let result = execute(&opts(dir.path(), "claude"));
        fs::set_permissions(&skill, fs::Permissions::from_mode(0o755)).unwrap();
        let err = result.unwrap_err();
        assert_eq!(err.code(), "setup-io");
        let AgentsError::Partial { changed, .. } = &err else {
            panic!("expected a partial install, got {err:?}");
        };
        assert_eq!(changed, &["CLAUDE.md".to_owned()]);
        let mut cause = std::error::Error::source(&err);
        let mut reaches_io = false;
        while let Some(e) = cause {
            reaches_io |= e.is::<std::io::Error>();
            cause = e.source();
        }
        assert!(reaches_io, "the chain keeps the io cause");
        assert!(dir.path().join("CLAUDE.md").exists());
    }
}

/// Install claude setup, then replace `target` with text setup did not write.
/// A removal must refuse and leave every file as it was.
fn assert_refused_removal_changes_nothing(target: &str) {
    let project = tempfile::tempdir().unwrap();
    execute(&opts(project.path(), "claude")).unwrap();
    let foreign = project.path().join(target);
    fs::write(&foreign, "hand written\n").unwrap();
    let files = ["CLAUDE.md", target];
    let before: Vec<_> = files
        .iter()
        .map(|f| fs::read_to_string(project.path().join(f)).unwrap())
        .collect();
    let o = Options {
        remove: true,
        ..opts(project.path(), "claude")
    };
    let err = execute(&o).unwrap_err();
    assert_eq!(err.code(), "steering-not-managed", "{target}");
    for (f, b) in files.iter().zip(before) {
        assert_eq!(
            fs::read_to_string(project.path().join(f)).unwrap(),
            b,
            "{f} changed"
        );
    }
    for f in [".claude/skills", ".claude/agents"] {
        assert!(project.path().join(f).is_dir(), "{f} lost");
    }
}

#[test]
fn a_refused_skill_removal_leaves_the_steering_file_unchanged() {
    assert_refused_removal_changes_nothing(".claude/skills/slopvac-prose/SKILL.md");
}

#[test]
fn a_refused_agent_removal_leaves_the_steering_file_unchanged() {
    assert_refused_removal_changes_nothing(".claude/agents/slopvac-reviewer.md");
}

#[cfg(unix)]
#[test]
fn a_hard_linked_steering_file_is_refused_and_left_unchanged() {
    for remove in [false, true] {
        let project = tempfile::tempdir().unwrap();
        let file = project.path().join("CLAUDE.md");
        fs::write(&file, "# Mine\n").unwrap();
        fs::hard_link(&file, project.path().join("alias.md")).unwrap();
        let o = Options {
            remove,
            ..opts(project.path(), "claude")
        };
        let err = execute(&o).unwrap_err();
        assert_eq!(err.code(), "steering-unsafe-target", "remove={remove}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "# Mine\n");
        assert!(!project.path().join(".claude").exists(), "remove={remove}");
    }
}

#[cfg(unix)]
mod shared_destinations {
    use super::*;
    use slopvac_agents::AgentsError;
    use slopvac_fs::fork_fence::FencedCommand as _;
    use std::os::unix::fs::symlink;

    fn plain(root: &Path) -> Options {
        Options {
            agent: false,
            ..opts(root, "agents")
        }
    }

    const SKILL: &str = ".agents/skills/slopvac-prose/SKILL.md";

    /// One entry of [`snapshot`]: the path, its type (`dir`, `link` or `file`) and its
    /// contents (a link's target, a file's bytes, nothing for a directory).
    type Entry = (String, &'static str, Vec<u8>);

    /// Every entry under `root`, directories included, so an empty directory or a leftover
    /// temporary file shows as well as changed bytes or a changed link.
    fn snapshot(root: &Path) -> Vec<Entry> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<Entry>) {
            let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
            entries.sort_by_key(fs::DirEntry::file_name);
            for e in entries {
                let rel = e.path().strip_prefix(root).unwrap().display().to_string();
                let meta = fs::symlink_metadata(e.path()).unwrap();
                if meta.is_dir() {
                    out.push((rel, "dir", Vec::new()));
                    walk(&e.path(), root, out);
                } else if meta.is_symlink() {
                    let to = fs::read_link(e.path()).unwrap();
                    out.push((rel, "link", to.display().to_string().into_bytes()));
                } else {
                    out.push((rel, "file", fs::read(e.path()).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out
    }

    #[test]
    fn a_steering_file_that_resolves_to_the_skill_is_refused_before_any_write() {
        for remove in [false, true] {
            let project = tempfile::tempdir().unwrap();
            execute(&plain(project.path())).unwrap();
            fs::remove_file(project.path().join("AGENTS.md")).unwrap();
            symlink(SKILL, project.path().join("AGENTS.md")).unwrap();
            let before = snapshot(project.path());
            let o = Options {
                remove,
                ..plain(project.path())
            };
            let err = execute(&o).unwrap_err();
            assert_eq!(err.code(), "steering-unsafe-target", "remove={remove}");
            assert_eq!(snapshot(project.path()), before, "remove={remove}");
        }
    }

    /// Rewrite the installed skill with a steering block wrapped around its ownership
    /// marker, so that removing the block from this file also removes the marker.
    fn wrap_block_over_marker(root: &Path) {
        let text = fs::read_to_string(root.join(SKILL)).unwrap();
        let marker = managed::MARKER;
        assert!(text.contains(marker));
        let wrapped = text
            .trim_end()
            .replace(marker, &format!("{marker}\n{}", block::END));
        fs::write(
            root.join(SKILL),
            format!("{}\n{wrapped}\ntail\n", block::BEGIN),
        )
        .unwrap();
    }

    #[test]
    fn a_steering_block_over_the_ownership_marker_in_a_linked_skill_is_refused_unchanged() {
        for remove in [false, true] {
            let project = tempfile::tempdir().unwrap();
            execute(&plain(project.path())).unwrap();
            wrap_block_over_marker(project.path());
            fs::remove_file(project.path().join("AGENTS.md")).unwrap();
            symlink(SKILL, project.path().join("AGENTS.md")).unwrap();
            let before = snapshot(project.path());
            let o = Options {
                remove,
                ..plain(project.path())
            };
            let err = execute(&o).unwrap_err();
            assert_eq!(err.code(), "steering-unsafe-target", "remove={remove}");
            assert_eq!(snapshot(project.path()), before, "remove={remove}");
        }
    }

    #[test]
    fn a_retained_skill_that_the_steering_file_resolves_to_is_refused_on_install_unchanged() {
        let project = tempfile::tempdir().unwrap();
        execute(&plain(project.path())).unwrap();
        fs::remove_file(project.path().join("AGENTS.md")).unwrap();
        symlink(SKILL, project.path().join("AGENTS.md")).unwrap();
        // A separate override with a block keeps the shared skill under `--no-skill`.
        fs::write(
            project.path().join("AGENTS.override.md"),
            content::steering_block(BlockKind::Standard),
        )
        .unwrap();
        let before = snapshot(project.path());
        let o = Options {
            no_skill: true,
            ..plain(project.path())
        };
        let err = execute(&o).unwrap_err();
        assert_eq!(err.code(), "steering-unsafe-target");
        assert_eq!(snapshot(project.path()), before);
    }

    #[test]
    fn check_refuses_a_retained_skill_that_the_steering_file_resolves_to() {
        let project = tempfile::tempdir().unwrap();
        execute(&plain(project.path())).unwrap();
        let block = content::steering_block(BlockKind::Standard);
        let skill = project.path().join(SKILL);
        let text = fs::read_to_string(&skill).unwrap();
        fs::write(&skill, format!("{text}\n{block}")).unwrap();
        fs::remove_file(project.path().join("AGENTS.md")).unwrap();
        symlink(SKILL, project.path().join("AGENTS.md")).unwrap();
        fs::write(project.path().join("AGENTS.override.md"), block).unwrap();
        let o = Options {
            check: true,
            no_skill: true,
            ..plain(project.path())
        };
        let err = execute(&o).unwrap_err();
        assert_eq!(err.code(), "steering-unsafe-target");
    }

    #[test]
    fn a_kept_skill_that_the_removed_steering_file_resolves_to_is_refused_unchanged() {
        let project = tempfile::tempdir().unwrap();
        execute(&plain(project.path())).unwrap();
        wrap_block_over_marker(project.path());
        fs::remove_file(project.path().join("AGENTS.md")).unwrap();
        symlink(SKILL, project.path().join("AGENTS.md")).unwrap();
        // A non-empty override makes Codex's steering file a separate one with a block, so
        // removing the `agents` harness keeps the shared skill.
        fs::write(
            project.path().join("AGENTS.override.md"),
            content::steering_block(BlockKind::Standard),
        )
        .unwrap();
        let before = snapshot(project.path());
        let o = Options {
            remove: true,
            ..plain(project.path())
        };
        let err = execute(&o).unwrap_err();
        assert_eq!(err.code(), "steering-unsafe-target");
        assert_eq!(snapshot(project.path()), before);
    }

    #[test]
    fn a_kept_skill_symlinked_outside_the_project_does_not_block_removing_the_block() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        execute(&plain(project.path())).unwrap();
        let target = outside.path().join("unrelated.md");
        fs::write(&target, "unrelated\n").unwrap();
        let skill = project.path().join(SKILL);
        fs::remove_file(&skill).unwrap();
        symlink(&target, &skill).unwrap();
        // A non-empty override makes Codex's steering file a separate one with a block, so
        // removing the `agents` harness keeps the shared skill.
        fs::write(
            project.path().join("AGENTS.override.md"),
            content::steering_block(BlockKind::Standard),
        )
        .unwrap();
        let before = snapshot(project.path());
        let o = Options {
            remove: true,
            ..plain(project.path())
        };
        execute(&o).unwrap();
        let after = snapshot(project.path());
        let steering = "AGENTS.md".to_string();
        let others = |v: &[Entry]| {
            v.iter()
                .filter(|(n, _, _)| *n != steering)
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(others(&after), others(&before));
        assert!(
            !fs::read_to_string(project.path().join("AGENTS.md"))
                .unwrap_or_default()
                .contains(block::BEGIN),
            "the block must go"
        );
        assert_eq!(fs::read_link(&skill).unwrap(), target);
        assert_eq!(fs::read(&target).unwrap(), b"unrelated\n");
    }

    /// Install the `agents` harness, make the skill a link to `target`, and add a Codex
    /// override so that removing `agents` keeps the shared skill.
    fn keep_skill_linked_to(project: &Path, target: &Path) {
        execute(&plain(project)).unwrap();
        let skill = project.join(SKILL);
        fs::remove_file(&skill).unwrap();
        symlink(target, &skill).unwrap();
        fs::write(
            project.join("AGENTS.override.md"),
            content::steering_block(BlockKind::Standard),
        )
        .unwrap();
    }

    #[test]
    fn a_kept_skill_that_is_an_absolute_link_to_the_steering_file_is_refused_unchanged() {
        let project = tempfile::tempdir().unwrap();
        keep_skill_linked_to(project.path(), &project.path().join("AGENTS.md"));
        let before = snapshot(project.path());
        let o = Options {
            remove: true,
            ..plain(project.path())
        };
        let err = execute(&o).unwrap_err();
        assert_eq!(err.code(), "steering-unsafe-target");
        assert_eq!(snapshot(project.path()), before);
    }

    #[test]
    fn a_kept_skill_that_is_a_dangling_link_does_not_block_removing_the_block() {
        let project = tempfile::tempdir().unwrap();
        let gone = project.path().join("gone-dir/missing.md");
        keep_skill_linked_to(project.path(), &gone);
        let o = Options {
            remove: true,
            ..plain(project.path())
        };
        execute(&o).unwrap();
        assert_eq!(fs::read_link(project.path().join(SKILL)).unwrap(), gone);
        assert!(
            !fs::read_to_string(project.path().join("AGENTS.md"))
                .unwrap_or_default()
                .contains(block::BEGIN)
        );
    }

    #[test]
    fn spellings_that_differ_in_case_are_one_file_where_the_filesystem_folds_case() {
        let probe = tempfile::tempdir().unwrap();
        fs::write(probe.path().join("a"), "x").unwrap();
        if !probe.path().join("A").exists() {
            eprintln!(
                "skipped: this filesystem is case-sensitive, so `skill.md` and `SKILL.md` differ"
            );
            return;
        }
        for remove in [false, true] {
            let project = tempfile::tempdir().unwrap();
            execute(&plain(project.path())).unwrap();
            wrap_block_over_marker(project.path());
            fs::remove_file(project.path().join("AGENTS.md")).unwrap();
            symlink(
                SKILL.replace("SKILL.md", "skill.md"),
                project.path().join("AGENTS.md"),
            )
            .unwrap();
            let before = snapshot(project.path());
            let o = Options {
                remove,
                ..plain(project.path())
            };
            let err = execute(&o).unwrap_err();
            assert_eq!(err.code(), "steering-unsafe-target", "remove={remove}");
            assert_eq!(snapshot(project.path()), before, "remove={remove}");
        }
    }

    #[test]
    fn an_override_symlinked_to_agents_md_does_not_keep_the_skill_on_remove() {
        let project = tempfile::tempdir().unwrap();
        execute(&plain(project.path())).unwrap();
        symlink("AGENTS.md", project.path().join("AGENTS.override.md")).unwrap();
        let o = Options {
            remove: true,
            ..plain(project.path())
        };
        execute(&o).unwrap();
        assert!(!project.path().join(SKILL).exists(), "skill must go");
    }

    #[test]
    fn an_unreadable_override_refuses_the_removal_unchanged() {
        let project = tempfile::tempdir().unwrap();
        execute(&plain(project.path())).unwrap();
        let over = project.path().join("AGENTS.override.md");
        fs::write(&over, content::steering_block(BlockKind::Standard)).unwrap();
        fs::hard_link(&over, project.path().join("alias.md")).unwrap();
        let before = snapshot(project.path());
        let o = Options {
            remove: true,
            ..plain(project.path())
        };
        let err = execute(&o).unwrap_err();
        assert_eq!(err.code(), "steering-unsafe-target");
        assert_eq!(snapshot(project.path()), before);
    }

    #[test]
    fn an_override_linked_to_a_differently_cased_agents_md_is_one_user_where_case_folds() {
        let probe = tempfile::tempdir().unwrap();
        fs::write(probe.path().join("a"), "x").unwrap();
        if !probe.path().join("A").exists() {
            eprintln!(
                "skipped: this filesystem is case-sensitive, so `agents.md` is not `AGENTS.md`"
            );
            return;
        }
        let project = tempfile::tempdir().unwrap();
        execute(&plain(project.path())).unwrap();
        // Removing `agents` reaches the defect: Codex's override is the other user, and
        // its spelling differs from `AGENTS.md` while it names the same file.
        symlink("agents.md", project.path().join("AGENTS.override.md")).unwrap();
        let o = Options {
            remove: true,
            ..plain(project.path())
        };
        execute(&o).unwrap();
        assert!(!project.path().join(SKILL).exists(), "skill must go");
    }

    #[test]
    fn an_unsafe_agents_md_does_not_stop_codex_removing_its_override_block() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let codex = Options {
            agent: false,
            ..opts(project.path(), "codex")
        };
        let over = project.path().join("AGENTS.override.md");
        let unmanaged = "keep me\n";
        fs::write(&over, unmanaged).unwrap();
        execute(&codex).unwrap();
        assert_ne!(fs::read_to_string(&over).unwrap(), unmanaged, "seeded");
        let _ = fs::remove_file(project.path().join("AGENTS.md"));
        let target = outside.path().join("elsewhere.md");
        fs::write(&target, "outside\n").unwrap();
        symlink(&target, project.path().join("AGENTS.md")).unwrap();
        let o = Options {
            remove: true,
            ..codex
        };
        execute(&o).unwrap();
        assert_eq!(fs::read(&over).unwrap(), unmanaged.as_bytes());
        assert!(project.path().join(SKILL).exists(), "shared skill stays");
        assert_eq!(fs::read(&target).unwrap(), b"outside\n");
    }

    #[test]
    fn a_looping_untouched_peer_steering_file_does_not_stop_codex_removal() {
        let project = tempfile::tempdir().unwrap();
        let codex = Options {
            agent: false,
            ..opts(project.path(), "codex")
        };
        execute(&codex).unwrap();
        fs::remove_file(project.path().join("AGENTS.md")).unwrap();
        let over = project.path().join("AGENTS.override.md");
        fs::write(
            &over,
            format!(
                "keep me\n\n{}",
                content::steering_block(BlockKind::Standard)
            ),
        )
        .unwrap();
        symlink("AGENTS.md", project.path().join("AGENTS.md")).unwrap();
        let o = Options {
            remove: true,
            ..codex
        };
        execute(&o).unwrap();
        assert_eq!(fs::read(&over).unwrap(), b"keep me\n");
        assert!(project.path().join(SKILL).exists(), "shared skill stays");
        assert_eq!(
            fs::read_link(project.path().join("AGENTS.md")).unwrap(),
            Path::new("AGENTS.md")
        );
    }

    #[test]
    fn a_looping_kept_shared_skill_does_not_stop_agents_removal() {
        let project = tempfile::tempdir().unwrap();
        let agents = Options {
            agent: false,
            ..opts(project.path(), "agents")
        };
        execute(&agents).unwrap();
        let over = project.path().join("AGENTS.override.md");
        let over_bytes = format!(
            "keep me\n\n{}",
            content::steering_block(BlockKind::Standard)
        );
        fs::write(&over, &over_bytes).unwrap();
        let skill = project.path().join(SKILL);
        fs::remove_file(&skill).unwrap();
        symlink("SKILL.md", &skill).unwrap();
        assert!(is_eloop(&skill), "precondition: the skill link loops");
        let o = Options {
            remove: true,
            ..agents
        };
        let out = execute(&o).unwrap();
        assert_eq!(fs::read(project.path().join("AGENTS.md")).unwrap(), b"");
        assert_eq!(fs::read(&over).unwrap(), over_bytes.as_bytes());
        assert_eq!(fs::read_link(&skill).unwrap(), Path::new("SKILL.md"));
        assert!(
            out.lines.iter().any(|l| l.contains("SKILL.md")),
            "the skill is reported: {:?}",
            out.lines
        );
    }

    /// The longest path the OS takes in one call. Hard-coded here because the crate has no
    /// `libc` dependency: 1024 on macOS, 4096 on Linux.
    #[cfg(target_os = "macos")]
    const PATH_MAX: usize = 1024;
    #[cfg(not(target_os = "macos"))]
    const PATH_MAX: usize = 4096;

    const DEEP_CHILD: &str = "SLOPVAC_TEST_DEEP_PROJECT_CHILD";

    /// Run `body` in a project whose physical path is within `PATH_MAX` but whose steering
    /// file path is not, with the working directory at the project. macOS refuses a path whose
    /// symlinks expand past `PATH_MAX`, so a short symlink root cannot reach such a project
    /// there; a relative root from the working directory can. The test changes directory, so
    /// it re-runs itself in a child process, named by `name`, and leaves the working
    /// directory of this one alone. `body` gets a directory beside the project.
    fn in_deep_project(name: &str, body: impl FnOnce(&Path)) {
        if std::env::var_os(DEEP_CHILD).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    &format!("setup_safety::shared_destinations::{name}"),
                ])
                .args(["--test-threads=1", "--nocapture"])
                .env(DEEP_CHILD, "1")
                .output_fenced()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{text}");
            assert!(text.contains("1 passed"), "the child ran no test: {text}");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let outside = base.join("outside");
        fs::create_dir(&outside).unwrap();
        // Descend one name at a time, so no call passes `PATH_MAX`, until the project path
        // is 10 bytes under it: `AGENTS.override.md` then passes `PATH_MAX`.
        std::env::set_current_dir(&base).unwrap();
        let mut len = base.as_os_str().len();
        while len < PATH_MAX - 10 {
            let name = "d".repeat((PATH_MAX - 10 - len - 1).clamp(1, 200));
            fs::create_dir(&name).unwrap();
            std::env::set_current_dir(&name).unwrap();
            len += 1 + name.len();
        }
        let physical = fs::canonicalize(".").unwrap();
        assert!(physical.as_os_str().len() < PATH_MAX);
        assert!(physical.join("AGENTS.override.md").as_os_str().len() > PATH_MAX);
        body(&outside);
        std::env::set_current_dir(&base).unwrap();
    }

    #[test]
    fn a_deep_project_with_a_short_root_still_removes_with_an_outside_peer() {
        in_deep_project(
            "a_deep_project_with_a_short_root_still_removes_with_an_outside_peer",
            |outside| {
                let outside = outside.join("outside.md");
                fs::write(&outside, "other\n").unwrap();
                let root = Path::new(".");
                let codex = Options {
                    agent: false,
                    ..opts(root, "codex")
                };
                execute(&codex).unwrap();
                fs::remove_file("AGENTS.md").unwrap();
                let over = Path::new("AGENTS.override.md");
                fs::write(
                    over,
                    format!(
                        "keep me\n\n{}",
                        content::steering_block(BlockKind::Standard)
                    ),
                )
                .unwrap();
                // The peer leaves the project, so the confined resolver refuses it and the removal
                // falls back to the ambient lookup. It names a different file, so the removal goes on.
                // The confined reader cannot read that peer, so it counts as a possible user and
                // the skill stays.
                symlink(&outside, "AGENTS.md").unwrap();
                let o = Options {
                    remove: true,
                    ..codex
                };
                execute(&o).unwrap();
                assert_eq!(fs::read(over).unwrap(), b"keep me\n");
                assert!(
                    Path::new(SKILL).exists(),
                    "an unreadable peer keeps the skill"
                );
            },
        );
    }

    /// A looping peer steering file in a project near `PATH_MAX`, set up with `--root .`: the
    /// lookup relative to the project directory needs no long path and names no file.
    #[test]
    fn a_deep_project_with_a_short_root_removes_with_a_looping_peer() {
        in_deep_project(
            "a_deep_project_with_a_short_root_removes_with_a_looping_peer",
            |_| {
                let root = Path::new(".");
                let codex = Options {
                    agent: false,
                    ..opts(root, "codex")
                };
                execute(&codex).unwrap();
                fs::remove_file("AGENTS.md").unwrap();
                let over = Path::new("AGENTS.override.md");
                fs::write(
                    over,
                    format!(
                        "keep me\n\n{}",
                        content::steering_block(BlockKind::Standard)
                    ),
                )
                .unwrap();
                symlink("AGENTS.md", "AGENTS.md").unwrap();
                // The boundary the removal relies on: the lookup relative to the project meets the
                // loop (ELOOP), while a lookup from the physical root, the old retry, passes
                // PATH_MAX first (ENAMETOOLONG) and never reaches the link.
                let relative = fs::metadata("AGENTS.md").unwrap_err();
                assert!(slopvac_fs::is_symlink_loop(&relative), "{relative:?}");
                let physical = fs::canonicalize(".").unwrap().join("AGENTS.md");
                assert!(physical.as_os_str().len() >= PATH_MAX);
                let absolute = fs::metadata(&physical).unwrap_err();
                assert_eq!(
                    absolute.kind(),
                    std::io::ErrorKind::InvalidFilename,
                    "{absolute:?}"
                );
                let o = Options {
                    remove: true,
                    ..codex
                };
                execute(&o).unwrap();
                assert_eq!(fs::read(over).unwrap(), b"keep me\n");
                assert!(Path::new(SKILL).exists(), "a looping peer keeps the skill");
            },
        );
    }

    /// A project with Codex set up, its block in `AGENTS.override.md`, and the peer
    /// `AGENTS.md` replaced by a link to `target`, which leaves the project.
    fn codex_with_outside_peer(project: &Path, target: &Path) -> Options {
        let codex = Options {
            agent: false,
            ..opts(project, "codex")
        };
        execute(&codex).unwrap();
        fs::remove_file(project.join("AGENTS.md")).unwrap();
        fs::write(
            project.join("AGENTS.override.md"),
            format!(
                "keep me\n\n{}",
                content::steering_block(BlockKind::Standard)
            ),
        )
        .unwrap();
        symlink(target, project.join("AGENTS.md")).unwrap();
        Options {
            remove: true,
            ..codex
        }
    }

    #[test]
    fn an_outside_peer_through_a_regular_file_names_no_file_and_does_not_stop_removal() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let file = outside.path().join("file.txt");
        fs::write(&file, "x\n").unwrap();
        // `file.txt/x` fails with ENOTDIR: an ancestor is a file, so no file is named.
        let o = codex_with_outside_peer(project.path(), &file.join("x"));
        execute(&o).unwrap();
        assert_eq!(
            fs::read(project.path().join("AGENTS.override.md")).unwrap(),
            b"keep me\n"
        );
        assert!(
            project.path().join(SKILL).exists(),
            "the peer may still use it"
        );
    }

    #[test]
    fn an_outside_peer_that_cannot_be_examined_refuses_the_removal_unchanged() {
        use std::os::unix::fs::PermissionsExt;
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let locked = outside.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("peer.md"), "x\n").unwrap();
        let o = codex_with_outside_peer(project.path(), &locked.join("peer.md"));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let before = snapshot(project.path());
        // The fixture must deny this user, or the removal below proves nothing: a runner that
        // the permission bits do not stop (root, or a capability such as CAP_DAC_OVERRIDE)
        // fails here instead of passing without the refusal.
        let probe = fs::metadata(locked.join("peer.md")).map(drop);
        let result = probe.is_err().then(|| execute(&o));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            probe.map_err(|e| e.kind()),
            Err(std::io::ErrorKind::PermissionDenied),
            "the 000 directory must deny this runner; run this test as an unprivileged user"
        );
        let err = result.unwrap().unwrap_err();
        assert_eq!(err.code(), "setup-io");
        assert_eq!(snapshot(project.path()), before);
    }

    /// Build `AGENTS.md -> ../outside/c1 -> ... -> cN -> ../real/AGENTS.override.md`. The
    /// chain runs through a directory beside the project, so the confined resolver refuses it.
    fn link_chain(real: &Path, outside: &Path, n: usize) {
        let _ = fs::remove_file(real.join("AGENTS.md"));
        let _ = fs::remove_dir_all(outside);
        fs::create_dir(outside).unwrap();
        symlink("../outside/c1", real.join("AGENTS.md")).unwrap();
        for i in 1..n {
            symlink(format!("c{}", i + 1), outside.join(format!("c{i}"))).unwrap();
        }
        symlink("../real/AGENTS.override.md", outside.join(format!("c{n}"))).unwrap();
    }

    fn is_eloop(path: &Path) -> bool {
        fs::metadata(path).is_err_and(|e| slopvac_fs::is_symlink_loop(&e))
    }

    /// How many fixtures are tried until the OS answers the probe chain consistently.
    const LIMIT_ATTEMPTS: usize = 32;

    /// Build `<name> -> ../<name>-outside/c1 -> ... -> cN -> ../real/<name>-target` beside the
    /// fixture's chain. It has as many links as the `AGENTS.md` chain, and the product never
    /// reads or writes it, so it shows where the OS puts the link limit without depending on
    /// what the removal did.
    fn probe_chain(real: &Path, name: &str, n: usize) {
        let outside = real.parent().unwrap().join(format!("{name}-outside"));
        let _ = fs::remove_file(real.join(name));
        let _ = fs::remove_dir_all(&outside);
        fs::create_dir(&outside).unwrap();
        fs::write(real.join(format!("{name}-target")), b"probe\n").unwrap();
        symlink(format!("../{name}-outside/c1"), real.join(name)).unwrap();
        for i in 1..n {
            symlink(format!("c{}", i + 1), outside.join(format!("c{i}"))).unwrap();
        }
        symlink(
            format!("../real/{name}-target"),
            outside.join(format!("c{n}")),
        )
        .unwrap();
    }

    /// Whether `path` hits the link limit (`Some(true)`) or resolves (`Some(false)`), when
    /// five lookups in a row agree; `None` when they differ or the path fails another way.
    fn link_state(path: &Path) -> Option<bool> {
        let first = is_eloop(path);
        for _ in 1..5 {
            if is_eloop(path) != first {
                return None;
            }
        }
        if !first {
            fs::metadata(path).ok()?;
        }
        Some(first)
    }

    /// The probe chain resolves from the real directory and hits the OS limit from the linked
    /// one, one link longer, on every one of several lookups.
    fn probe_holds(real: &Path, linked: &Path) -> bool {
        link_state(&real.join(PROBE)) == Some(false)
            && link_state(&linked.join(PROBE)) == Some(true)
    }

    /// The name of the probe chain, which no agent destination uses.
    const PROBE: &str = "limit-probe";

    /// Every link of the `AGENTS.md` chain, with its target.
    fn chain_links(
        real: &Path,
        outside: &Path,
        n: usize,
    ) -> Vec<(std::path::PathBuf, std::path::PathBuf)> {
        std::iter::once(real.join("AGENTS.md"))
            .chain((1..=n).map(|i| outside.join(format!("c{i}"))))
            .map(|link| {
                let target = fs::read_link(&link).unwrap();
                (link, target)
            })
            .collect()
    }

    /// One run of the scenario. The override and the `AGENTS.md` chain are checked on every
    /// run. Returns `false`, before the skill is checked, only when the probe chain, which the
    /// product never touches, did not sit on the same side of the OS limit before and after
    /// the removal.
    fn link_limit_run() -> bool {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        let outside = tmp.path().join("outside");
        let linked = tmp.path().join("linked");
        fs::create_dir(&real).unwrap();
        symlink("real", &linked).unwrap();
        let codex = Options {
            agent: false,
            ..opts(&linked, "codex")
        };
        execute(&codex).unwrap();
        let over = real.join("AGENTS.override.md");
        fs::write(
            &over,
            format!(
                "keep me\n\n{}",
                content::steering_block(BlockKind::Standard)
            ),
        )
        .unwrap();
        // The longest chain the OS resolves from the real directory.
        let mut longest = 0;
        for n in 1..=256 {
            probe_chain(&real, PROBE, n);
            if is_eloop(&real.join(PROBE)) {
                break;
            }
            longest = n;
        }
        assert!(longest > 0 && longest < 256, "probe found no limit");
        probe_chain(&real, PROBE, longest);
        link_chain(&real, &outside, longest);
        let links = chain_links(&real, &outside, longest);
        let before = probe_holds(&real, &linked);
        let o = Options {
            remove: true,
            ..codex
        };
        execute(&o).unwrap();
        assert_eq!(fs::read(&over).unwrap(), b"keep me\n");
        assert_eq!(
            chain_links(&real, &outside, longest),
            links,
            "the removal must leave the chain of links alone"
        );
        if !(before && probe_holds(&real, &linked)) {
            return false;
        }
        assert!(
            !real.join(SKILL).exists(),
            "AGENTS.md is the override, so its only user went and the skill goes"
        );
        true
    }

    /// Linux does not always give the same answer for the same chain of links near its limit:
    /// the chain can resolve on one lookup and fail with ELOOP on the next. The override and the
    /// chain are checked on every run; the skill is checked on the first run whose probe chain
    /// answered the same way across several lookups before and after the removal.
    #[test]
    fn an_acyclic_link_chain_past_the_limit_from_a_linked_root_is_still_the_override() {
        assert!(
            (0..LIMIT_ATTEMPTS).any(|_| link_limit_run()),
            "the probe chain must resolve from the real directory and pass the OS link limit \
             from the linked one"
        );
    }

    #[test]
    fn a_dotdot_override_link_to_agents_md_counts_as_one_user() {
        let project = tempfile::tempdir().unwrap();
        execute(&plain(project.path())).unwrap();
        symlink(
            "missing/../AGENTS.md",
            project.path().join("AGENTS.override.md"),
        )
        .unwrap();
        let o = Options {
            remove: true,
            ..plain(project.path())
        };
        execute(&o).unwrap();
        assert!(!project.path().join(SKILL).exists(), "skill must go");
    }

    #[test]
    fn a_looping_selected_steering_file_refuses_as_unsafe_target() {
        let project = tempfile::tempdir().unwrap();
        execute(&plain(project.path())).unwrap();
        fs::remove_file(project.path().join("AGENTS.md")).unwrap();
        symlink("AGENTS.md", project.path().join("AGENTS.md")).unwrap();
        let before = snapshot(project.path());
        let o = Options {
            remove: true,
            ..plain(project.path())
        };
        let err = execute(&o).unwrap_err();
        assert!(matches!(err, AgentsError::UnsafeTarget(_)), "{err:?}");
        assert_eq!(snapshot(project.path()), before);
    }
}
