//! `slopvac plugins publish`: sign nothing, check everything. Read the layout that `plugins
//! build` wrote, add the signature that the publisher made with minisign, check it as sync
//! checks a fetched artifact, and push the artifact with the version as its only tag.

use std::io::Write;
use std::path::Path;

use clap::ArgMatches;
use slopvac_config::LoadedConfig;
use slopvac_fs::{InputKind, ReadOptions};
use slopvac_messages::Catalog as _;
use slopvac_plugins::oci::{Client, DefaultCredentials};
use slopvac_plugins::publish::{self, LayoutError, PushError, Pushed, VerifyError};
use slopvac_plugins::sign::{DEFAULT_REGISTRY, KeyPolicy, MAX_MINISIG_BYTES, SignError};
use slopvac_plugins::sync::SyncError;
use slopvac_plugins::{PublishResult, author};
use slopvac_update::messages::UpdateMessage;

use super::build::Destination;
use super::messages::AuthorText;
use super::{refusal, say, shown};
use crate::env::Env;
use crate::errors::CliError;
use crate::exit;

/// The command as offline mode names it.
const COMMAND: &str = "plugins publish";

/// Read the minisign signature at `path`: a regular file that is not a link, of at most
/// [`MAX_MINISIG_BYTES`], the cap of sync's signature blob, in one capped read.
fn signature(path: &Path, cwd: &Path) -> Result<String, CliError> {
    let unreadable = |kind: String| {
        refusal(&AuthorText::Invalid {
            path: shown(path, cwd),
            reason: slopvac_messages::render(&AuthorText::SignatureUnreadable {
                path: shown(path, cwd),
                kind,
            }),
        })
    };
    let cap = u64::try_from(MAX_MINISIG_BYTES).unwrap_or(u64::MAX);
    slopvac_fs::read_capped_regular_to_string(path, cap, ReadOptions::new()).map_err(|e| {
        let kind = e.input_kind().unwrap_or(InputKind::Io);
        unreadable(kind.as_str().to_owned())
    })
}

/// The refusal of the artifact check, redacted as `plugins sync` redacts it. When `policy` holds
/// no key at all for the registry host and namespace of `--to`, which the user gave, a statement
/// key that no key matches gets the pin command for that pair. A pair that has a key, pinned or
/// first-party, gets no pin command: the statement names another key, and a pin cannot fix that.
fn verify_refused(
    e: &VerifyError,
    project_root: &Path,
    destination: &Destination,
    policy: &KeyPolicy,
) -> CliError {
    let reported = slopvac_plugins::RunError::publish_refused(project_root, e);
    let unpinned = matches!(
        e,
        VerifyError::Refused(SyncError::Sign {
            source: SignError::KeyNotPinned { .. },
            ..
        })
    ) && !policy.holds_keys_for(destination.registry(), destination.namespace());
    if !unpinned {
        return CliError::new(reported.code(), reported.to_string());
    }
    let (refusal, namespace) = (reported.to_string(), destination.namespace().to_owned());
    let message = if destination.registry() == DEFAULT_REGISTRY {
        AuthorText::PinKey { refusal, namespace }
    } else {
        AuthorText::PinKeyOn {
            refusal,
            namespace,
            registry: destination.registry().to_owned(),
        }
    };
    CliError::new(reported.code(), slopvac_messages::render(&message))
}

/// Where a publish runs: the working directory and the project config around it.
pub(super) struct Place<'a> {
    /// The working directory.
    pub(super) cwd: &'a Path,
    /// The project config around `cwd`, if there is one.
    pub(super) config: Option<&'a LoadedConfig>,
}

/// The registry logins of a publish of the plugin in `dir`. No credential helper runs from the
/// project, whose root is that of the config around the working directory as for `plugins sync`,
/// or from the plugin tree, which may lie outside the project.
fn credentials(at: &Place<'_>, dir: &Path) -> DefaultCredentials {
    DefaultCredentials::from_env(crate::run::project_root(at.cwd, at.config))
        .excluding(at.cwd.join(dir))
}

/// `plugins publish [path] --to oci://<host>/<namespace>/<name> --signature <file>`. The
/// notices of the push, such as a registry reached without a login, go to `err_out`. With
/// `--format json`, the push prints the document and no text line; a failure before the push
/// prints no document here, and the caller prints it.
pub(super) fn publish(
    m: &ArgMatches,
    dir: &Path,
    at: &Place<'_>,
    how: super::Publish<'_>,
    env: &dyn Env,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<u8, CliError> {
    let cwd = at.cwd;
    let project_root = crate::run::project_root(cwd, at.config);
    // The destination comes from the user, not from the layout: the signature does not cover
    // the repository, so a layout that names another one is refused before any network access.
    let to = m.get_one::<String>("to").map_or("", String::as_str);
    let destination =
        Destination::parse(to).ok_or_else(|| refusal(&AuthorText::DestinationInvalid))?;
    let layout_dir = dir.join(author::LAYOUT_DIR);
    let layout = publish::read_layout(&layout_dir).map_err(|e| {
        let path = shown(&layout_dir, cwd);
        let reason = match e {
            LayoutError::Read(_) => AuthorText::LayoutMissing { path: path.clone() },
            _ => AuthorText::LayoutDamaged { path: path.clone() },
        };
        refusal(&AuthorText::Invalid {
            path: shown(dir, cwd),
            reason: slopvac_messages::render(&reason),
        })
    })?;
    let minisig_path = m
        .get_one::<std::path::PathBuf>("signature")
        .cloned()
        .unwrap_or_default();
    let minisig = signature(&minisig_path, cwd)?;
    let dirs = crate::run::plugin_dirs(env, project_root.clone())?;
    let (policy, revocations, _) = crate::run::trust_inputs(env, &dirs.state_dir, &project_root)?;
    let verified = layout
        .verify(
            &destination.reference(layout.version()),
            &minisig,
            &policy,
            &revocations,
        )
        .map_err(|e| verify_refused(&e, &project_root, &destination, &policy))?;
    if crate::offline::project(how.offline, env, None) {
        let message = UpdateMessage::OfflineNetworkNeeded {
            command: COMMAND.to_owned(),
        };
        return Err(CliError::new(
            message.code(),
            slopvac_messages::render(&message),
        ));
    }
    let destination = destination.to_string();
    let version = layout.version().to_owned();
    let client = Client::with_credentials(Box::new(credentials(at, dir)));
    let digest = verified.digest().to_string();
    if let Some(printed) = how.json {
        let (document, ran) = match publish::push(&client, &verified) {
            Ok(pushed) => (
                Ok(PublishResult::new(
                    layout.id(),
                    &version,
                    &destination,
                    &digest,
                    pushed,
                )),
                Ok(exit::PASS),
            ),
            Err(e) => {
                let e = push_refused(e, destination, version);
                let code = slopvac_model::KebabName::new(e.code)
                    .map_err(|v| CliError::new(e.code, v.to_string()))?;
                let message = crate::redact::strip_url_userinfo(&e.message);
                (Err((code, message)), Err(e))
            }
        };
        *printed = true;
        let written = slopvac_plugins::write_publish_json(&client, document, out);
        let status = ran?;
        written.map_err(|w| CliError::new(w.code(), w.to_string()))?;
        return Ok(status);
    }
    say(
        out,
        &AuthorText::Publishing {
            id: layout.id().to_owned(),
            version: version.clone(),
            destination: destination.clone(),
        },
    )?;
    match slopvac_plugins::push_with_notices(&client, &verified, err_out) {
        Ok(Pushed::Unchanged) => say(
            out,
            &AuthorText::PublishUnchanged {
                destination,
                version,
                digest,
            },
        )?,
        // `Pushed` is non-exhaustive: an outcome other than `Unchanged` stored the artifact.
        Ok(_) => say(
            out,
            &AuthorText::Published {
                destination,
                version,
                digest,
            },
        )?,
        Err(e) => return Err(push_refused(e, destination, version)),
    }
    Ok(exit::PASS)
}

/// The failure of a push to `destination` of `version`. A credential helper that slopvac refused
/// to start keeps its own code and its text, which shows the helper's directory only under the
/// project root (policies.md, section 3.5).
fn push_refused(e: PushError, destination: String, version: String) -> CliError {
    let version_exists = |detail: &AuthorText| {
        refusal(&AuthorText::VersionExists {
            detail: slopvac_messages::render(detail),
        })
    };
    match e {
        PushError::VersionExists { existing } => version_exists(&AuthorText::VersionTagged {
            destination,
            version,
            existing: existing.to_string(),
        }),
        PushError::TagChanged { existing } => version_exists(&AuthorText::VersionRaced {
            destination,
            version,
            existing: existing.to_string(),
        }),
        PushError::WriteDenied => refusal(&AuthorText::WriteDenied { destination }),
        e => {
            let code = AuthorText::PublishFailed {
                destination: String::new(),
                reason: String::new(),
            }
            .code();
            // The text of the failure is withheld, unless it is a typed helper refusal.
            let reported = slopvac_plugins::RunError::push_failed(&e, code);
            if reported.code() == code {
                refusal(&AuthorText::PublishFailed {
                    destination,
                    reason: reported.to_string(),
                })
            } else {
                CliError::new(reported.code(), reported.to_string())
            }
        }
    }
}

#[cfg(all(test, unix))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use slopvac_plugins::oci::{CredentialSource, OciError};

    use super::*;

    /// The store that the Docker config of each test names.
    const STORE: &str = "planted";

    /// A scratch tree with a Docker config that names [`STORE`], and the file that the planted
    /// helper creates when it runs.
    struct Scratch {
        _dir: tempfile::TempDir,
        base: PathBuf,
        marker: PathBuf,
    }

    fn scratch() -> Scratch {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(base.join("docker")).unwrap();
        std::fs::write(
            base.join("docker/config.json"),
            format!("{{\"credsStore\":\"{STORE}\"}}"),
        )
        .unwrap();
        let marker = base.join("ran");
        Scratch {
            _dir: dir,
            base,
            marker,
        }
    }

    impl Scratch {
        /// A helper in `rel`, a directory that only its owner can change, which marks that it ran.
        fn plant(&self, rel: &str) -> PathBuf {
            let dir = self.base.join(rel);
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join(format!("docker-credential-{STORE}"));
            std::fs::write(
                &file,
                format!(
                    "#!/bin/sh\ntouch '{}'\ncat >/dev/null\necho '{{\"Username\":\"bob\",\"Secret\":\"tok\"}}'\n",
                    self.marker.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            dir
        }

        /// The logins of a publish at `at` of the plugin `dir`, with the process environment
        /// replaced by this tree: the helper is looked up in `search` only.
        fn lookup(&self, at: &Place<'_>, dir: &Path, search: &Path) -> Result<bool, OciError> {
            let mut creds = credentials(at, dir);
            creds.env = slopvac_plugins::oci::EnvCredentials::default();
            creds.docker_config_dir = Some(self.base.join("docker"));
            creds.auth_files = Vec::new();
            creds.helper_search_path = Some(search.as_os_str().to_owned());
            creds.helper_timeout = Some(std::time::Duration::from_secs(30));
            creds.credential("ghcr.io").map(|c| c.is_some())
        }
    }

    fn refused(got: Result<bool, OciError>, marker: &Path) {
        let err = got.expect_err("the helper was not refused");
        assert_eq!(err.code(), Some("credential-helper-untrusted"), "{err:?}");
        assert!(!marker.exists(), "the planted helper ran");
    }

    /// A helper outside the project and the plugin runs, so the refusals below are the
    /// project's and the plugin's, not those of a directory that is never trusted.
    #[test]
    fn a_helper_outside_the_project_and_the_plugin_runs() {
        let s = scratch();
        let bin = s.plant("bin");
        let cwd = s.base.join("project");
        std::fs::create_dir_all(&cwd).unwrap();
        let at = Place {
            cwd: &cwd,
            config: None,
        };
        assert!(s.lookup(&at, Path::new("acme"), &bin).unwrap());
        assert!(s.marker.exists());
    }

    /// From a subdirectory of the project, no helper runs from elsewhere in the project: the
    /// project is the root of the config around the working directory, as for `plugins sync`,
    /// not the working directory.
    #[test]
    fn publish_from_a_subdirectory_runs_no_helper_from_elsewhere_in_the_project() {
        let s = scratch();
        let bin = s.plant("project/bin");
        std::fs::write(s.base.join("project/slopvac.toml"), "schema_version = 3\n").unwrap();
        let cwd = s.base.join("project/sub");
        std::fs::create_dir_all(&cwd).unwrap();
        let config = slopvac_config::Discovery::new(crate::lint_settings::presets())
            .nearest(&cwd)
            .unwrap();
        assert!(config.is_some(), "no config found");
        let at = Place {
            cwd: &cwd,
            config: config.as_deref(),
        };
        refused(s.lookup(&at, Path::new("acme"), &bin), &s.marker);
    }

    fn refusal_of(e: PushError) -> CliError {
        push_refused(e, "oci://ghcr.io/acme/x".into(), "1.0.0".into())
    }

    /// A credential helper that slopvac did not start keeps its own code when the registry then
    /// demands a login, as policies.md (section 3.5) says, with the text that shows its directory
    /// under the project root. Any other registry failure is `plugin-publish-failed`.
    /// The codes that `RunError` forwards from the catalogs of crates that depend on
    /// `slopvac-plugins`, which it keeps in a hand-written list. Each one must be published by
    /// its own catalog and must come back from `RunError::push_failed` unchanged, so a rename,
    /// a removal or a code missing from that list fails here.
    #[test]
    fn the_codes_that_run_error_forwards_are_published_and_kept() {
        use slopvac_messages::Catalog as _;

        let publish = AuthorText::PublishFailed {
            destination: String::new(),
            reason: String::new(),
        }
        .code();
        let published = |entries: &[slopvac_messages::Entry], code: &str| {
            entries.iter().any(|entry| entry.code == code)
        };
        assert!(published(
            slopvac_config::error_entries(),
            "config-invalid-value"
        ));
        for code in [
            "plugin-api-unsupported",
            "plugin-manifest-mismatch",
            "plugin-store-unreadable",
        ] {
            assert!(
                published(slopvac_plugin_loader::message_entries(), code),
                "{code}"
            );
        }
        for code in [
            "config-invalid-value",
            "plugin-api-unsupported",
            "plugin-manifest-mismatch",
            publish,
            "plugin-store-unreadable",
        ] {
            let kept = slopvac_plugins::RunError::push_failed(&PushError::WriteDenied, code);
            assert_eq!(
                kept.code(),
                code,
                "RunError drops the forwarded code {code}"
            );
        }
    }

    #[test]
    fn a_refused_credential_helper_keeps_its_code() {
        let untrusted = refusal_of(PushError::Oci(OciError::HelperUntrusted {
            program: "docker-credential-planted".into(),
            dir: "<external>/bin".into(),
        }));
        assert_eq!(untrusted.code, "credential-helper-untrusted");
        assert!(
            untrusted.to_string().contains("<external>/bin"),
            "{untrusted}"
        );
        let unknown = refusal_of(PushError::Oci(OciError::HelperProjectUnknown(
            "docker-credential-planted".into(),
        )));
        assert_eq!(unknown.code, "credential-helper-project-unknown");
        let other = refusal_of(PushError::Oci(OciError::NotFound("blob".into())));
        assert_eq!(other.code, "plugin-publish-failed");
        assert_eq!(
            refusal_of(PushError::WriteDenied).code,
            "registry-write-denied"
        );
    }

    /// A registry failure with no code of its own prints none of its text: a Docker config that
    /// names a helper the name check refuses gives a failure that quotes the name, and stderr
    /// shows `plugin-publish-failed` and the withheld sentence, never the name.
    #[test]
    fn an_untyped_registry_failure_does_not_print_the_helper_name_from_the_docker_config() {
        let s = scratch();
        let name = "Evil$Helper-From-Config";
        std::fs::write(
            s.base.join("docker/config.json"),
            format!("{{\"credsStore\":\"{name}\"}}"),
        )
        .unwrap();
        let cwd = s.base.join("project");
        std::fs::create_dir_all(&cwd).unwrap();
        let at = Place {
            cwd: &cwd,
            config: None,
        };
        let err = s
            .lookup(&at, Path::new("acme"), &s.base)
            .expect_err("the helper name was not refused");
        assert!(err.code().is_none(), "{err:?}");
        assert!(
            err.to_string().contains(name),
            "the cause no longer quotes the name: {err}"
        );
        let shown = refusal_of(PushError::Oci(err));
        assert_eq!(shown.code, "plugin-publish-failed");
        let stderr = shown.to_string();
        assert!(!stderr.contains(name), "{stderr}");
        assert!(stderr.contains("plugin-publish-failed"), "{stderr}");
    }

    /// A tag that names another artifact on the read back is reported as what the read saw:
    /// the digest it names, not a writer that nothing proved.
    #[test]
    fn a_tag_that_changed_reports_the_digest_it_names_and_no_writer() {
        let existing = slopvac_plugins::oci::Digest::of(b"their artifact");
        let raced = refusal_of(PushError::TagChanged {
            existing: existing.clone(),
        });
        assert_eq!(raced.code, "plugin-version-exists");
        let text = raced.to_string();
        assert!(text.contains(&existing.to_string()), "{text}");
        assert!(text.contains("oci://ghcr.io/acme/x:1.0.0"), "{text}");
        assert!(!text.contains("another publish"), "{text}");
    }

    /// No helper runs from the plugin tree either, when it lies outside the project.
    #[test]
    fn no_helper_runs_from_a_plugin_outside_the_project() {
        let s = scratch();
        let bin = s.plant("plugin/bin");
        let cwd = s.base.join("project");
        std::fs::create_dir_all(&cwd).unwrap();
        let at = Place {
            cwd: &cwd,
            config: None,
        };
        refused(s.lookup(&at, &s.base.join("plugin"), &bin), &s.marker);
    }
}
