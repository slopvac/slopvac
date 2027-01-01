//! A route setting that a nested config holds is refused at the place of that config, relative to
//! the project root, in the JSON report and on standard error alike (config.md, sections 1.3.4
//! and 1.4). The run lints from the project root, whose own config is valid; `b/slopvac.toml`
//! holds the invalid setting on line 4. A setting that a file outside the project holds is
//! refused at that file's redacted label, `<external>/<name>`. A run that selects a plugin
//! reporter names the same place, on standard error only: it stops before a reporter renders.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use rstest::rstest;

use crate::binary_run::{self, Run};

/// A project at `<root>/project`, a repository with a one-line root config, `a/x.md` and
/// `b/y.md`, and `<dir>/slopvac.toml` with the table `setting` after two lines, so the table's
/// first key is on line 4.
#[expect(
    clippy::unwrap_used,
    reason = "test helper: a failed set-up is a failed test"
)]
fn project(root: &Path, dir: &str, setting: &str) -> PathBuf {
    let project = root.join("project");
    for sub in [".git", "a", "b"] {
        fs::create_dir_all(project.join(sub)).unwrap();
    }
    fs::write(project.join("slopvac.toml"), "schema_version = 3\n").unwrap();
    fs::write(
        project.join(dir).join("slopvac.toml"),
        format!("schema_version = 3\n\n{setting}"),
    )
    .unwrap();
    fs::write(project.join("a/x.md"), "# Title\n\nThe cat sat.\n").unwrap();
    fs::write(project.join("b/y.md"), "# Title\n\nThe dog sat.\n").unwrap();
    project
}

/// `slopvac --offline lint --format json a/x.md b/y.md` in `project`, with `HOME` and each XDG
/// directory below `root`, outside the project.
fn lint(root: &Path, project: &Path) -> Run {
    binary_run::lint_at(
        &root.join("home"),
        project,
        &["--offline", "a/x.md", "b/y.md"],
    )
}

/// The run exits 2, and its `code` notice and the `error[<code>]` line of standard error each
/// start with `place`.
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "test helper: a missing notice is a failed test"
)]
fn assert_refused_at(run: &Run, code: &str, place: &str) {
    let Run {
        code: exit,
        report,
        stderr,
    } = run;
    assert_eq!(*exit, Some(2), "{stderr}");
    let notice = report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .find(|n| n["code"] == code)
        .unwrap_or_else(|| panic!("no {code} notice: {report}"));
    let message = notice["message"].as_str().expect("a message");
    assert!(message.starts_with(place), "{message}");
    assert!(
        stderr.contains(&format!("error[{code}]: {place}")),
        "{stderr}"
    );
}

/// Each route check of a nested config, and the root config as the control, whose place was
/// right before.
#[rstest]
#[case::format_unclaimed(
    "config-format-unclaimed",
    "[formats]\ndocx = \"core:diagrams\"\n",
    "b",
    "b/slopvac.toml:4:1: "
)]
#[case::hook_unclaimed(
    "config-hook-unclaimed",
    "[hooks]\ntaggers = [\"zz:h\"]\n",
    "b",
    "b/slopvac.toml:4:1: "
)]
#[case::hook_options_invalid(
    "config-hook-options-invalid",
    "[hooks.options.\"zz:h\"]\nk = 1\n",
    "b",
    "b/slopvac.toml:4:1: "
)]
#[case::root_config(
    "config-format-unclaimed",
    "[formats]\ndocx = \"core:diagrams\"\n",
    ".",
    "slopvac.toml:4:1: "
)]
fn a_route_setting_in_a_nested_config_is_refused_at_that_config(
    #[case] code: &str,
    #[case] setting: &str,
    #[case] dir: &str,
    #[case] place: &str,
) {
    let root = tempfile::tempdir().unwrap();
    let project = project(root.path(), dir, setting);

    let run = lint(root.path(), &project);

    assert_refused_at(&run, code, place);
}

/// `b/slopvac.toml` extends `<root>/private/base.toml`, outside the project, which holds the
/// unclaimed format on line 4: the refusal names that file by its redacted label, never by the
/// path the config names it with.
#[test]
fn a_route_setting_in_an_external_base_of_a_nested_config_is_refused_at_its_redacted_label() {
    let root = tempfile::tempdir().unwrap();
    let project = project(
        root.path(),
        "b",
        "extends = [\"../../private/base.toml\"]\n",
    );
    fs::create_dir_all(root.path().join("private")).unwrap();
    fs::write(
        root.path().join("private/base.toml"),
        "schema_version = 3\n\n[formats]\ndocx = \"core:diagrams\"\n",
    )
    .unwrap();

    let run = lint(root.path(), &project);

    assert_refused_at(
        &run,
        "config-format-unclaimed",
        "<external>/base.toml:4:1: ",
    );
    let shown = format!("{}\n{}", run.report, run.stderr);
    assert!(!shown.contains("../../private"), "{shown}");
}

/// Write the code plugin `acme`, which declares the reporter hook `html`, at `<dir>/plugins/acme`,
/// lock it in `<dir>/.slopvac/plugins.lock` and sync it into the per-user directories of `home`.
/// The refusal under test comes before any plugin starts, so the program is never run.
#[expect(
    clippy::unwrap_used,
    reason = "test helper: a failed set-up is a failed test"
)]
fn sync_reporter(home: &Path, dir: &Path) {
    let plugin = dir.join("plugins/acme");
    fs::create_dir_all(plugin.join("bin")).unwrap();
    fs::create_dir_all(dir.join(".slopvac")).unwrap();
    fs::write(
        plugin.join("slopvac-plugin.toml"),
        "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\
         [provides]\n[plugin]\ncommand = \"bin/reporter\"\nnetwork = false\n\
         hooks = [{ kind = \"reporter\", id = \"html\" }]\n\
         features = { required = [], optional = [] }\n",
    )
    .unwrap();
    fs::write(plugin.join("bin/reporter"), "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(
        plugin.join("bin/reporter"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::write(plugin.join(".slopvac-exec"), "bin/reporter\n").unwrap();
    let digest = slopvac_plugins::extract::tree_hash_as(
        &plugin,
        slopvac_plugins::extract::ExecSource::Modes,
    )
    .unwrap();
    fs::write(
        dir.join(".slopvac/plugins.lock"),
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"code\"\n\
             version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
             digest = \"{digest}\"\n"
        ),
    )
    .unwrap();
    binary_run::command(home)
        .current_dir(dir)
        .args(["--offline", "plugins", "sync"])
        .assert()
        .success();
}

/// A run with `--format plugin:acme:html` whose one input is `b/y.md`, under a config that lists
/// the reporter and holds an unclaimed `[formats]` entry on line 4.
#[rstest]
#[case::nested_config("b", "b/slopvac.toml:4:1: ")]
#[case::root_config(".", "slopvac.toml:4:1: ")]
fn a_reporter_run_refuses_an_unclaimed_format_at_the_config_that_sets_it(
    #[case] dir: &str,
    #[case] place: &str,
) {
    let root = tempfile::tempdir().unwrap();
    let project = project(
        root.path(),
        dir,
        "[formats]\ndocx = \"core:diagrams\"\n\n[hooks]\nreporters = [\"acme:html\"]\n\n\
         [[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
    );
    let home = root.path().join("home");
    sync_reporter(&home, &project.join(dir));

    let output = binary_run::command(&home)
        .current_dir(&project)
        .args([
            "--offline",
            "lint",
            "--format",
            "plugin:acme:html",
            "b/y.md",
        ])
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains(&format!("error[config-format-unclaimed]: {place}")),
        "{stderr}"
    );
}
