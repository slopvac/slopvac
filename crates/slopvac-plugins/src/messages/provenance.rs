//! The messages of the lock provenance floor: the sentences that a refused lock change and a
//! damaged provenance record report, and the fixed phrases that they name.
//!
//! [`ProvenanceText`] holds sentences with named parameters. [`ProvenancePhrase`] holds fixed
//! phrases, which callers read as `&'static str` through `as_static`. The published code of the
//! refusal, `lock-provenance-downgrade`, belongs to the command group's `RunError`.

use slopvac_messages::{Catalog, Entry};
use slopvac_sanitize::line;

/// Sentences of the provenance floor.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum ProvenanceText {
    /// A lock entry that no longer meets the floor that a verified signature set.
    #[code("plugins-provenance-downgrade")]
    #[text(
        "`{id}` was locked from `{origin}` with a verified signature, and {change}; check who changed the lock, then pass `--allow-provenance-downgrade` to accept it"
    )]
    Downgrade {
        id: String,
        origin: String,
        change: String,
    },
    /// The synced-plugin load, which `lint` and `doctor` run, refused a lock entry below the
    /// floor. Those commands take no flag, so the text sends the user to `plugins sync`.
    #[code("plugins-provenance-downgrade-at-load")]
    #[text(
        "`{id}` was locked from `{origin}` with a verified signature, and {change}; lint and doctor do not accept a lower provenance. Check who changed the lock, then, if you accept it, run `slopvac plugins sync --allow-provenance-downgrade`."
    )]
    DowngradeAtLoad {
        id: String,
        origin: String,
        change: String,
    },
    /// The synced-plugin load refused a signed OCI lock entry that records no signature any
    /// more. `plugins sync` refuses an unsigned OCI entry even with the flag, so the text sends
    /// the user to restore the verified entry.
    #[code("plugins-provenance-downgrade-at-load-unsigned")]
    #[text(
        "`{id}` was locked from `{origin}` with a verified signature, and the lock entry now records no signature; lint and doctor do not accept a lower provenance, and `slopvac plugins sync` cannot accept an unsigned entry for it. Check who changed the lock, then restore the lock entry that records the verified signature."
    )]
    DowngradeAtLoadUnsigned { id: String, origin: String },
    /// `plugins sync` refused a lock entry that records no signature any more for an id locked
    /// with a verified signature. The flag cannot help: sync refuses an unsigned OCI entry even
    /// with it, so the text sends the user to restore the verified entry.
    #[code("plugins-provenance-downgrade-at-sync-unsigned")]
    #[text(
        "`{id}` was locked from `{origin}` with a verified signature, and the lock entry now records no signature; `--allow-provenance-downgrade` cannot accept it, because sync refuses an unsigned entry of that source. Check who changed the lock, then restore the lock entry that records the verified signature."
    )]
    DowngradeAtSyncUnsigned { id: String, origin: String },
    /// The synced-plugin load refused a signed OCI lock entry whose source is no longer a valid
    /// reference with a tag or digest. `plugins sync` rejects the same reference even with the
    /// flag, so the text sends the user to correct or restore the lock entry.
    #[code("plugins-provenance-downgrade-at-load-invalid-reference")]
    #[text(
        "`{id}` was locked from `{origin}` with a verified signature, and the lock entry's source is no longer a valid OCI reference with a tag or digest; lint and doctor do not accept a lower provenance, and `slopvac plugins sync` rejects that source too. Check who changed the lock, then correct or restore the lock entry's source."
    )]
    DowngradeAtLoadInvalidReference { id: String, origin: String },
    /// `plugins sync`, `plugins trust` or an online `plugins update` refused a signed OCI lock
    /// entry whose source is no longer a valid reference with a tag or digest. The flag skips the
    /// floor check but cannot make the reference parse, so the text names no flag and sends the
    /// user to correct or restore the lock entry.
    #[code("plugins-provenance-downgrade-invalid-reference")]
    #[text(
        "`{id}` was locked from `{origin}` with a verified signature, and the lock entry's source is no longer a valid OCI reference with a tag or digest; check who changed the lock, then correct or restore the lock entry's source"
    )]
    DowngradeInvalidReference { id: String, origin: String },
    /// `plugins add` resolved a version below the floor of its id. `add` takes no flag that
    /// accepts it.
    #[code("plugins-provenance-add-downgrade")]
    #[text(
        "`{id}` was locked from `{origin}` with a verified signature in this project, and the version that `plugins add` resolved comes from another registry host or namespace; the add is refused because of the recorded provenance floor"
    )]
    AddDowngrade { id: String, origin: String },
    /// The lock entry now has a source of another kind.
    #[code("plugins-provenance-kind-changed")]
    #[text("the lock entry now has a {kind} source")]
    KindChanged { kind: String },
    /// The lock entry now names another registry host or namespace.
    #[code("plugins-provenance-origin-changed")]
    #[text("the lock entry now names `{origin}`")]
    OriginChanged { origin: String },
    /// The provenance record is unreadable or invalid.
    #[code("plugins-provenance-damaged")]
    #[text("the provenance record {path} is damaged: {why}")]
    Damaged {
        #[display_path]
        path: String,
        why: String,
    },
    /// A file system operation on the provenance record failed.
    #[code("plugins-provenance-io")]
    #[text("{what}: {cause}")]
    Io { what: String, cause: String },
}

/// Fixed phrases of the provenance floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Catalog)]
pub(crate) enum ProvenancePhrase {
    /// The lock entry records no signature any more.
    #[code("plugins-provenance-phrase-signature-dropped")]
    #[text("the lock entry now records no signature")]
    SignatureDropped,
    /// The lock entry's OCI source is not a valid reference with a tag or digest.
    #[code("plugins-provenance-phrase-invalid-reference")]
    #[text("the lock entry's source is not a valid OCI reference")]
    InvalidReference,
    /// A record file past the size cap.
    #[code("plugins-provenance-phrase-over-cap")]
    #[text("larger than 1 MiB")]
    OverCap,
    /// A record file that is not JSON or does not have the shape of the record.
    #[code("plugins-provenance-phrase-invalid")]
    #[text("it does not hold a valid provenance record")]
    Invalid,
    /// A record file with another schema version.
    #[code("plugins-provenance-phrase-schema")]
    #[text("unsupported schema_version")]
    Schema,
    /// A record file that is not a regular file, or that has more than one link.
    #[code("plugins-provenance-phrase-not-regular")]
    #[text("it is not a regular file with one link")]
    NotRegular,
    /// The operation of reading the record.
    #[code("plugins-provenance-phrase-read")]
    #[text("reading the provenance record")]
    Read,
    /// The operation of creating the state directory.
    #[code("plugins-provenance-phrase-create-dir")]
    #[text("creating the state directory")]
    CreateDir,
    /// The operation of opening or taking the guard lock.
    #[code("plugins-provenance-phrase-lock")]
    #[text("locking the provenance record")]
    Lock,
    /// The operation of writing the record.
    #[code("plugins-provenance-phrase-write")]
    #[text("writing the provenance record")]
    Write,
    /// The operation of resolving the project root to the path the record keys it by.
    #[code("plugins-provenance-phrase-project")]
    #[text("resolving the project root")]
    Project,
}

/// The refusal sentence for plugin `id`, locked from `origin`, whose entry changed as `change`
/// says.
pub(crate) fn downgrade(id: &str, origin: &str, change: &str) -> String {
    ProvenanceText::Downgrade {
        id: line(id),
        origin: line(origin),
        change: line(change),
    }
    .to_string()
}

/// The refusal sentence of the synced-plugin load for plugin `id`, locked from `origin`, whose
/// entry changed as `change` says.
pub(crate) fn downgrade_at_load(id: &str, origin: &str, change: &str) -> String {
    ProvenanceText::DowngradeAtLoad {
        id: line(id),
        origin: line(origin),
        change: line(change),
    }
    .to_string()
}

/// The refusal sentence of the synced-plugin load for plugin `id`, locked from `origin`, whose
/// entry lost its signature.
pub(crate) fn downgrade_at_load_unsigned(id: &str, origin: &str) -> String {
    ProvenanceText::DowngradeAtLoadUnsigned {
        id: line(id),
        origin: line(origin),
    }
    .to_string()
}

/// The refusal sentence of `plugins sync` for plugin `id`, locked from `origin`, whose entry
/// lost its signature.
pub(crate) fn downgrade_at_sync_unsigned(id: &str, origin: &str) -> String {
    ProvenanceText::DowngradeAtSyncUnsigned {
        id: line(id),
        origin: line(origin),
    }
    .to_string()
}

/// The refusal sentence of the synced-plugin load for plugin `id`, locked from `origin`, whose
/// entry kept its signature but lost a valid OCI reference.
pub(crate) fn downgrade_at_load_invalid_reference(id: &str, origin: &str) -> String {
    ProvenanceText::DowngradeAtLoadInvalidReference {
        id: line(id),
        origin: line(origin),
    }
    .to_string()
}

/// The refusal sentence of `plugins sync`, `plugins trust` and `plugins add` for plugin `id`,
/// locked from `origin`, whose entry kept its signature but lost a valid OCI reference.
pub(crate) fn downgrade_invalid_reference(id: &str, origin: &str) -> String {
    ProvenanceText::DowngradeInvalidReference {
        id: line(id),
        origin: line(origin),
    }
    .to_string()
}

/// The refusal sentence of `plugins add` for plugin `id`, whose floor names `origin`.
pub(crate) fn add_downgrade(id: &str, origin: &str) -> String {
    ProvenanceText::AddDowngrade {
        id: line(id),
        origin: line(origin),
    }
    .to_string()
}

/// The change of a lock entry that now has a source of `kind`.
pub(crate) fn kind_changed(kind: &str) -> String {
    ProvenanceText::KindChanged { kind: line(kind) }.to_string()
}

/// The change of a lock entry that now names `origin`.
pub(crate) fn origin_changed(origin: &str) -> String {
    ProvenanceText::OriginChanged {
        origin: line(origin),
    }
    .to_string()
}

/// The record at `path`, shown as policies section 1.7 asks, is damaged for the fixed reason
/// `why`.
pub(crate) fn damaged(path: &str, why: &str) -> String {
    ProvenanceText::Damaged {
        path: line(path),
        why: line(why),
    }
    .to_string()
}

/// The operation `what` failed with `cause`.
pub(crate) fn io(what: &str, cause: &str) -> String {
    ProvenanceText::Io {
        what: line(what),
        cause: line(cause),
    }
    .to_string()
}

/// The entries of this area, for the crate registration.
pub(super) fn entries() -> Vec<Entry> {
    [ProvenanceText::entries(), ProvenancePhrase::entries()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provenance_sentences_keep_their_text_and_are_registered() {
        let texts = [
            (
                downgrade(
                    "fake",
                    "ghcr.io/slopvac",
                    "the lock entry now has a git source",
                ),
                "`fake` was locked from `ghcr.io/slopvac` with a verified signature, and the lock entry now has a git source; check who changed the lock, then pass `--allow-provenance-downgrade` to accept it",
            ),
            (
                downgrade_at_load(
                    "fake",
                    "ghcr.io/slopvac",
                    "the lock entry now has a git source",
                ),
                "`fake` was locked from `ghcr.io/slopvac` with a verified signature, and the lock entry now has a git source; lint and doctor do not accept a lower provenance. Check who changed the lock, then, if you accept it, run `slopvac plugins sync --allow-provenance-downgrade`.",
            ),
            (
                downgrade_at_load_unsigned("fake", "ghcr.io/slopvac"),
                "`fake` was locked from `ghcr.io/slopvac` with a verified signature, and the lock entry now records no signature; lint and doctor do not accept a lower provenance, and `slopvac plugins sync` cannot accept an unsigned entry for it. Check who changed the lock, then restore the lock entry that records the verified signature.",
            ),
            (
                downgrade_at_sync_unsigned("fake", "ghcr.io/slopvac"),
                "`fake` was locked from `ghcr.io/slopvac` with a verified signature, and the lock entry now records no signature; `--allow-provenance-downgrade` cannot accept it, because sync refuses an unsigned entry of that source. Check who changed the lock, then restore the lock entry that records the verified signature.",
            ),
            (
                downgrade_at_load_invalid_reference("fake", "ghcr.io/slopvac"),
                "`fake` was locked from `ghcr.io/slopvac` with a verified signature, and the lock entry's source is no longer a valid OCI reference with a tag or digest; lint and doctor do not accept a lower provenance, and `slopvac plugins sync` rejects that source too. Check who changed the lock, then correct or restore the lock entry's source.",
            ),
            (
                downgrade_invalid_reference("fake", "ghcr.io/slopvac"),
                "`fake` was locked from `ghcr.io/slopvac` with a verified signature, and the lock entry's source is no longer a valid OCI reference with a tag or digest; check who changed the lock, then correct or restore the lock entry's source",
            ),
            (
                add_downgrade("fake", "ghcr.io/slopvac"),
                "`fake` was locked from `ghcr.io/slopvac` with a verified signature in this project, and the version that `plugins add` resolved comes from another registry host or namespace; the add is refused because of the recorded provenance floor",
            ),
            (kind_changed("path"), "the lock entry now has a path source"),
            (
                origin_changed("ghcr.io/acme"),
                "the lock entry now names `ghcr.io/acme`",
            ),
            (
                damaged("<external>/provenance.json", "bad"),
                "the provenance record <external>/provenance.json is damaged: bad",
            ),
            (io("writing", "denied"), "writing: denied"),
        ];
        for (text, expected) in &texts {
            assert_eq!(text, expected);
        }
        assert_eq!(ProvenanceText::entries().len(), texts.len());
    }

    #[test]
    fn provenance_phrases_keep_their_text() {
        let phrases = [
            (
                ProvenancePhrase::SignatureDropped,
                "the lock entry now records no signature",
            ),
            (
                ProvenancePhrase::InvalidReference,
                "the lock entry's source is not a valid OCI reference",
            ),
            (ProvenancePhrase::OverCap, "larger than 1 MiB"),
            (
                ProvenancePhrase::Invalid,
                "it does not hold a valid provenance record",
            ),
            (ProvenancePhrase::Schema, "unsupported schema_version"),
            (
                ProvenancePhrase::NotRegular,
                "it is not a regular file with one link",
            ),
            (ProvenancePhrase::Read, "reading the provenance record"),
            (ProvenancePhrase::CreateDir, "creating the state directory"),
            (ProvenancePhrase::Lock, "locking the provenance record"),
            (ProvenancePhrase::Write, "writing the provenance record"),
            (ProvenancePhrase::Project, "resolving the project root"),
        ];
        for (phrase, expected) in phrases {
            assert_eq!(phrase.as_static(), expected);
        }
        assert_eq!(ProvenancePhrase::entries().len(), phrases.len());
    }

    #[test]
    fn a_parameter_cannot_break_the_line() {
        let text = downgrade("fa\nke", "o\rrigin", "c\u{1b}[31m");
        assert!(!text.contains(['\n', '\r', '\u{1b}']), "{text}");
    }
}
