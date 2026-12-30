//! The trust key of a data plugin read in place from a project directory: the trust store
//! records its id and canonical location, `SLOPVAC_TRUST` names its id and path text, and no
//! trust hash reads a digest from its lock entry (plugins.md, section 8; policies.md, section 1.6).

use super::*;

impl Sandbox {
    /// Put data plugin `acme` with `files` in the project `project` as the directory
    /// `plugins/acme`, list it in the config, and lock it by its path, with the digest line
    /// `digest` when given, as an earlier or a crafted lock holds one. Writes `doc.md`, which
    /// holds [`WORD`]. Neither syncs nor trusts it.
    fn place_dir(project: &std::path::Path, files: &[(&str, String)], digest: Option<&str>) {
        let dir = project.join("plugins/acme");
        let manifest = "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"data\"\n\n[provides]\ncategories = [\"categories/c.json\"]\n"
            .to_owned();
        for (name, text) in std::iter::once(&("slopvac-plugin.toml", manifest)).chain(files) {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        fs::create_dir_all(project.join(".slopvac")).unwrap();
        fs::write(
            project.join("slopvac.toml"),
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
        )
        .unwrap();
        let digest = digest.map_or_else(String::new, |d| format!("digest = \"{d}\"\n"));
        fs::write(
            project.join(".slopvac/plugins.lock"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n{digest}"
            ),
        )
        .unwrap();
        fs::write(
            project.join("doc.md"),
            format!("# Title\n\nA {WORD} here.\n"),
        )
        .unwrap();
    }

    /// `slopvac <args>` run in `project`, which must succeed.
    fn ok_in(&self, project: &std::path::Path, args: &[&str]) {
        self.slopvac()
            .current_dir(project)
            .args(args)
            .assert()
            .success();
    }

    /// [`Sandbox::lint`] run in `project`, with `SLOPVAC_TRUST` set to `trust` when given.
    fn lint_in(
        &self,
        project: &std::path::Path,
        trust: Option<&str>,
    ) -> (Option<i32>, Value, String) {
        let mut cmd = self.slopvac();
        cmd.current_dir(project);
        if let Some(trust) = trust {
            cmd.env("SLOPVAC_TRUST", trust);
        }
        Self::lint_output(cmd)
    }
}

/// Assert that a lint run refused plugin `acme` as untrusted: exit 2, `plugin-untrusted`, and no
/// finding of the plugin.
fn assert_acme_untrusted(run: &(Option<i32>, Value, String)) {
    let (code, report, stderr) = run;
    assert_eq!(*code, Some(2), "{stderr}");
    assert!(stderr.starts_with("error[plugin-untrusted]: "), "{stderr}");
    assert!(
        !rule_ids(report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
}

/// Assert that a lint run loaded plugin `acme`, whose rule `rule` reports the finding.
fn assert_acme_loaded(run: &(Option<i32>, Value, String), rule: &str) {
    let (code, report, stderr) = run;
    assert_ne!(*code, Some(2), "{stderr}");
    assert!(
        rule_ids(report)
            .iter()
            .any(|id| id == &format!("acme:c.{rule}")),
        "{report}\n{stderr}"
    );
}

/// The trust record of a data plugin read in place names its directory, never a digest of the
/// lock: a repository that ships the id of a plugin the user trusted, as a directory of its own
/// files, with the trusted digest in its lock, is untrusted, through the store and through a
/// `SLOPVAC_TRUST` that names the hash of that digest (plugins.md, section 5).
#[test]
fn heavy_a_lock_digest_the_user_trusted_does_not_trust_a_directory_plugin() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );
    let lock = slopvac_plugins::lock::read_project_lock(&sandbox.project(), false).unwrap();
    let trusted = lock.plugins()[0].digest.to_string();
    assert_acme_loaded(&sandbox.lint(), "hit");

    Sandbox::place_dir(
        &sandbox.project(),
        &[("categories/c.json", category_with("c", "theirs"))],
        Some(&trusted),
    );
    sandbox.ok_in(&sandbox.project(), &["--offline", "plugins", "sync"]);

    assert_acme_untrusted(&sandbox.lint());
    let env = slopvac_plugins::trust::data_trust_hash("acme", &trusted).to_string();
    assert_acme_untrusted(&sandbox.lint_in(&sandbox.project(), Some(&env)));
}

/// Trust in a directory plugin covers its canonical location: the same id and relative path in
/// another project is untrusted there until `plugins trust` runs in it, and the first project
/// keeps its trust.
#[test]
fn heavy_a_directory_plugin_trusted_in_one_project_is_untrusted_in_another() {
    let sandbox = Sandbox::new();
    sandbox.install_dir(&[("categories/c.json", category())]);
    let other = sandbox.dir.path().join("other");
    // The same bytes: only the location differs, so a key on the content would trust it.
    Sandbox::place_dir(&other, &[("categories/c.json", category())], None);

    assert_acme_untrusted(&sandbox.lint_in(&other, None));

    sandbox.ok_in(&other, &["--offline", "plugins", "trust", "acme"]);
    assert_acme_loaded(&sandbox.lint_in(&other, None), "hit");
    assert_acme_loaded(&sandbox.lint(), "hit");
}

/// A trusted directory plugin that moves, with its project, is untrusted at the new location
/// until it is trusted there, and trusted again once it is back.
#[test]
fn heavy_a_moved_directory_plugin_is_untrusted_until_trusted_again() {
    let sandbox = Sandbox::new();
    sandbox.install_dir(&[("categories/c.json", category())]);
    let moved = sandbox.dir.path().join("moved");
    fs::rename(sandbox.project(), &moved).unwrap();

    assert_acme_untrusted(&sandbox.lint_in(&moved, None));

    fs::rename(&moved, sandbox.project()).unwrap();
    assert_acme_loaded(&sandbox.lint(), "hit");
}

/// The location is canonical: a project reached through a link to it is the same location, and
/// a link pointed at another copy of the project names that copy, which is untrusted.
#[test]
fn heavy_a_project_reached_through_a_link_is_trusted_at_the_path_the_link_resolves_to() {
    let sandbox = Sandbox::new();
    sandbox.install_dir(&[("categories/c.json", category())]);
    let link = sandbox.dir.path().join("link");
    std::os::unix::fs::symlink(sandbox.project(), &link).unwrap();
    assert_acme_loaded(&sandbox.lint_in(&link, None), "hit");

    let twin = sandbox.dir.path().join("twin");
    Sandbox::place_dir(&twin, &[("categories/c.json", category())], None);
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&twin, &link).unwrap();
    assert_acme_untrusted(&sandbox.lint_in(&link, None));
}

/// `SLOPVAC_TRUST` names a directory plugin by the portable hash of its id and its path text
/// (policies.md, section 1.6), so CI trusts it in a fresh state directory wherever the checkout
/// is. The lock's digest never enters that hash: a lock with another digest line is trusted by
/// the same value, and the hash of that digest trusts nothing.
#[rstest]
#[case::path_only(None)]
#[case::stale_digest(Some(
    "sha256:0000000000000000000000000000000000000000000000000000000000000000"
))]
fn the_portable_env_hash_trusts_a_directory_plugin_wherever_it_is(#[case] digest: Option<&str>) {
    let sandbox = Sandbox::new();
    Sandbox::place_dir(
        &sandbox.project(),
        &[("categories/c.json", category())],
        digest,
    );
    // Written out, not derived from the helpers the binary uses: the SHA-256 of the canonical
    // JSON `{"kind":"data","name":"acme","tree":<sha256 of "slopvac-path-source:plugins/acme">,
    // "v":3}`, computed apart from this crate.
    let portable = "sha256:d9c05cd5b8ca9dbe37449af5e9d18bf35f6e98292026f026a009d75b6c121489";

    assert_acme_loaded(&sandbox.lint_in(&sandbox.project(), Some(portable)), "hit");
    if let Some(digest) = digest {
        let of_lock = slopvac_plugins::trust::data_trust_hash("acme", digest).to_string();
        assert_acme_untrusted(&sandbox.lint_in(&sandbox.project(), Some(&of_lock)));
    }
}

/// `plugins list --format json` gives a directory plugin's `SLOPVAC_TRUST` value as `env_hash`,
/// apart from the location hash that the trust store records. After `plugins untrust`, a lint
/// refuses the plugin, also with the store's hash in `SLOPVAC_TRUST`; with `env_hash` there, it
/// loads the plugin (policies.md, section 1.6).
///
/// PR-justified: eight binary runs, about 2.8 s on a debug build. It is the regression this
/// change fixes, and only the binary's output gives the value that a user copies.
#[test]
fn heavy_the_listed_env_hash_trusts_a_directory_plugin_after_untrust() {
    let sandbox = Sandbox::new();
    sandbox.install_dir(&[("categories/c.json", category())]);
    let (code, stdout, stderr) = sandbox.run(&["--offline", "plugins", "list", "--format", "json"]);
    assert_eq!(code, Some(0), "{stderr}");
    let listed: Value = serde_json::from_str(&stdout).unwrap();
    let env_hash = listed["result"]["plugins"][0]["env_hash"]
        .as_str()
        .unwrap_or_else(|| panic!("no env_hash: {listed}"));
    let store_hash = sandbox.trust_hash_of_acme();

    assert_acme_untrusted(&sandbox.lint_in(&sandbox.project(), None));
    assert_acme_untrusted(&sandbox.lint_in(&sandbox.project(), Some(&store_hash)));
    assert_acme_loaded(&sandbox.lint_in(&sandbox.project(), Some(env_hash)), "hit");
}

/// Every file under `dir` with its bytes, by path; empty when `dir` does not exist.
fn files_under(dir: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                out.insert(path.clone(), fs::read(&path).unwrap());
            }
        }
    }
    out
}

/// The lock pins no content for a directory plugin, so `plugins trust` checks the directory as
/// a load checks it before it records the location: a manifest that is missing, does not parse
/// or no longer matches the lock after sync exits 2 and leaves the trust store as it was, byte
/// for byte (cli.md, `plugins trust`).
#[rstest]
#[case::missing(None)]
#[case::not_toml(Some("schema_version = [\n"))]
#[case::other_version(Some(
    "schema_version = 3\nid = \"acme\"\nversion = \"2.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\n\
     [provides]\ncategories = [\"categories/c.json\"]\n"
))]
fn trust_of_a_directory_plugin_whose_manifest_a_load_refuses_records_nothing(
    #[case] manifest: Option<&str>,
) {
    let sandbox = Sandbox::new();
    Sandbox::place_dir(
        &sandbox.project(),
        &[("categories/c.json", category())],
        None,
    );
    sandbox.ok_in(&sandbox.project(), &["--offline", "plugins", "sync"]);
    let path = sandbox.project().join("plugins/acme/slopvac-plugin.toml");
    match manifest {
        Some(text) => fs::write(&path, text).unwrap(),
        None => fs::remove_file(&path).unwrap(),
    }
    let state = sandbox.home().join("state/slopvac");
    let before = files_under(&state);

    let refused = sandbox
        .slopvac()
        .args(["--offline", "plugins", "trust", "acme"])
        .output()
        .unwrap();

    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert_eq!(files_under(&state), before);
}
