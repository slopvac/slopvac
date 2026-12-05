//! `slopvac plugins publish`: sign nothing, check everything. Read the layout that `plugins
//! build` wrote, add the signature that the publisher made with minisign, check it as sync
//! checks a fetched artifact, and push the artifact with the version as its only tag.

use std::io::Write;
use std::path::Path;

use clap::ArgMatches;
use slopvac_messages::Catalog as _;
use slopvac_plugins::author;
use slopvac_plugins::publish::{self, LayoutError, PushError, Pushed, VerifyError};
use slopvac_plugins::sign::{DEFAULT_REGISTRY, SignError};
use slopvac_plugins::sync::SyncError;
use slopvac_update::messages::UpdateMessage;

use super::build::Destination;
use super::messages::AuthorText;
use super::{refusal, say, shown};
use crate::env::Env;
use crate::errors::CliError;
use crate::exit;

/// The largest signature file that publish reads, as sync caps a signature blob.
const MAX_SIGNATURE_BYTES: u64 = 4 * 1024;
/// The command as offline mode names it.
const COMMAND: &str = "plugins publish";

/// Read the minisign signature at `path`.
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
    let meta = std::fs::metadata(path).map_err(|e| unreadable(e.kind().to_string()))?;
    if !meta.is_file() || meta.len() > MAX_SIGNATURE_BYTES {
        return Err(unreadable(std::io::ErrorKind::InvalidData.to_string()));
    }
    let bytes = std::fs::read(path).map_err(|e| unreadable(e.kind().to_string()))?;
    String::from_utf8(bytes).map_err(|_| unreadable(std::io::ErrorKind::InvalidData.to_string()))
}

/// The refusal of the artifact check, redacted as `plugins sync` redacts it. A key that the trust
/// store does not pin gets the pin command for the registry host and namespace of `--to`, which
/// the user gave, and not for the unverified statement.
fn verify_refused(e: &VerifyError, project_root: &Path, destination: &Destination) -> CliError {
    let reported = slopvac_plugins::RunError::publish_refused(project_root, e);
    let unpinned = matches!(
        e,
        VerifyError::Refused(SyncError::Sign {
            source: SignError::KeyNotPinned { .. },
            ..
        })
    );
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

/// `plugins publish [path] --to oci://<host>/<namespace>/<name> --signature <file>`.
pub(super) fn publish(
    m: &ArgMatches,
    dir: &Path,
    cwd: &Path,
    offline: bool,
    env: &dyn Env,
    out: &mut dyn Write,
) -> Result<u8, CliError> {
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
    let dirs = crate::run::plugin_dirs(env, cwd.to_path_buf())?;
    let (policy, revocations, _) = crate::run::trust_inputs(env, &dirs.state_dir, cwd)?;
    let verified = layout
        .verify(
            &destination.reference(layout.version()),
            &minisig,
            &policy,
            &revocations,
        )
        .map_err(|e| verify_refused(&e, cwd, &destination))?;
    if crate::offline::project(offline, env, None) {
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
    say(
        out,
        &AuthorText::Publishing {
            id: layout.id().to_owned(),
            version: version.clone(),
            destination: destination.clone(),
        },
    )?;
    let client = slopvac_plugins::oci::Client::new(cwd);
    let digest = verified.digest().to_string();
    let version_exists = |detail: &AuthorText| {
        refusal(&AuthorText::VersionExists {
            detail: slopvac_messages::render(detail),
        })
    };
    match publish::push(&client, &verified) {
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
        Err(PushError::VersionExists { existing }) => {
            return Err(version_exists(&AuthorText::VersionTagged {
                destination,
                version,
                existing: existing.to_string(),
            }));
        }
        Err(PushError::TagChanged { existing }) => {
            return Err(version_exists(&AuthorText::VersionRaced {
                destination,
                version,
                existing: existing.to_string(),
            }));
        }
        Err(PushError::WriteDenied) => {
            return Err(refusal(&AuthorText::WriteDenied { destination }));
        }
        Err(e) => {
            return Err(refusal(&AuthorText::PublishFailed {
                destination,
                reason: e.to_string(),
            }));
        }
    }
    Ok(exit::PASS)
}
