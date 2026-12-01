//! `slopvac plugins publish`: sign nothing, check everything. Read the layout that `plugins
//! build` wrote, add the signature that the publisher made with minisign, check it as sync
//! checks a fetched artifact, and push the artifact with the version as its only tag.

use std::io::Write;
use std::path::Path;

use clap::ArgMatches;
use slopvac_messages::Catalog as _;
use slopvac_plugins::author;
use slopvac_plugins::publish::{self, LayoutError, PushError, Pushed};
use slopvac_update::messages::UpdateMessage;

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

/// `plugins publish [path] --signature <file>`.
pub(super) fn publish(
    m: &ArgMatches,
    dir: &Path,
    cwd: &Path,
    offline: bool,
    env: &dyn Env,
    out: &mut dyn Write,
) -> Result<u8, CliError> {
    let layout_dir = dir.join(author::LAYOUT_DIR);
    let layout = publish::read_layout(&layout_dir).map_err(|e| {
        let path = shown(&layout_dir, cwd);
        let reason = match e {
            LayoutError::Io(_) => AuthorText::LayoutMissing { path: path.clone() },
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
    let signed = layout.sign(&minisig);
    let dirs = crate::run::plugin_dirs(env, cwd.to_path_buf())?;
    let (policy, revocations, _) = crate::run::trust_inputs(env, &dirs.state_dir, cwd)?;
    layout
        .verify(&signed, &minisig, &policy, &revocations)
        .map_err(|e| CliError::new(e.code(), e.to_string()))?;
    if crate::offline::project(offline, env, None) {
        let message = UpdateMessage::OfflineNetworkNeeded {
            command: COMMAND.to_owned(),
        };
        return Err(CliError::new(
            message.code(),
            slopvac_messages::render(&message),
        ));
    }
    let reference = layout.reference();
    let destination = format!("oci://{}/{}", reference.registry, reference.repository);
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
    let digest = signed.digest().to_string();
    match publish::push(&client, reference, &signed) {
        Ok(Pushed::Unchanged) => say(
            out,
            &AuthorText::PublishUnchanged {
                destination,
                version,
                digest,
            },
        )?,
        Ok(Pushed::Published) => say(
            out,
            &AuthorText::Published {
                destination,
                version,
                digest,
            },
        )?,
        Err(PushError::VersionExists { existing }) => {
            return Err(refusal(&AuthorText::VersionExists {
                destination,
                version,
                existing: existing.to_string(),
            }));
        }
        Err(PushError::WriteDenied) => {
            return Err(refusal(&AuthorText::WriteDenied { destination }));
        }
        Err(PushError::Oci(e)) => {
            return Err(refusal(&AuthorText::PublishFailed {
                destination,
                reason: e.to_string(),
            }));
        }
    }
    Ok(exit::PASS)
}
