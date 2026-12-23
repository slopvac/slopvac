//! The messages `slopvac-plugins` reports: error codes and the text of every failure, notice and
//! summary line.
//!
//! The catalogs sit in nine files by area: [`cli`] (the `plugins` command group), [`host`] (the plugin host, its protocol and its
//! process), [`trust`] (trust store, signatures, revocation and strict mode), [`transport`]
//! (the OCI client, safe extraction and applying fixes), [`sync`] (sync, the lock and update),
//! [`pyenv`] (the plugin index and managed Python environments), [`provenance`] (the
//! lock provenance floor), [`author`] (the artifact that `plugins build` writes), and [`sdk`]
//! (the TypeScript SDK, which renders its messages from a generated module). Each file derives `Catalog`
//! for three kinds of entry: one per published error code, sentences with parameters, and fixed phrases
//! that callers read as `&'static str`. The binary registers all of them through
//! [`message_entries`].
//!
//! A published code that several failures share has one entry whose template is the wrapped
//! text, so the entry keeps the code and each failure keeps its own sentence.

use std::sync::OnceLock;

use slopvac_messages::Entry;
use slopvac_update::messages::UpdateMessage;

pub(crate) mod author;
pub(crate) mod cli;
pub(crate) mod host;
pub(crate) mod provenance;
pub(crate) mod pyenv;
pub(crate) mod sdk;
pub(crate) mod sync;
pub(crate) mod transport;
pub(crate) mod trust;

/// `offline-network-needed`, as `slopvac-update` defines it, for the command that needs the
/// network. The code has one home, in the catalog of `slopvac-update`.
pub(crate) fn offline_network_needed(command: &str) -> String {
    UpdateMessage::OfflineNetworkNeeded {
        command: command.to_owned(),
    }
    .to_string()
}

/// The entries of every plugins catalog, for the one registration of `slopvac-plugins`: the
/// command group, the host, trust, transport, pyenv, sync, provenance, author and SDK catalogs in
/// that order.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    static ALL: OnceLock<Vec<Entry>> = OnceLock::new();
    ALL.get_or_init(|| {
        [
            cli::entries(),
            host::entries(),
            trust::entries(),
            transport::entries(),
            pyenv::entries(),
            sync::entries(),
            provenance::entries(),
            author::entries(),
            sdk::entries(),
        ]
        .concat()
    })
}

#[cfg(test)]
mod tests {
    use slopvac_plugin::OutputRule;

    /// The driver of both plugin SDKs logs a broken output rule by its code alone, so each code
    /// must be an entry here: the registry owns the wording.
    #[test]
    fn every_output_rule_the_driver_logs_is_a_registry_entry() {
        let missing: Vec<&str> = OutputRule::ALL
            .iter()
            .map(|rule| rule.code())
            .filter(|code| !super::message_entries().iter().any(|e| e.code == *code))
            .collect();
        assert!(missing.is_empty(), "no registry entry for {missing:?}");
    }
}
