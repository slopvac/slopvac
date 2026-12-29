//! The model provider of `slopvac review`: the code plugin named under `[review] provider`,
//! asked through `provider/complete`.
//!
//! Nothing starts when the provider is built. `review` calls it only after the dry-run,
//! mechanical, offline, provider and reviewer-model gates, and the trust gate then refuses an
//! untrusted or revoked plugin before a process is spawned (policies.md N11 and N12). The
//! plugin is found, loaded and started through the same runner and loader as
//! `slopvac plugins`, built from the project config that `review` resolved once.

use std::path::{Path, PathBuf};

use slopvac_agents::AgentsError;
use slopvac_agents::review::{self, ModelProvider, ProviderReply, ProviderRequest, ReplyItem};
use slopvac_config::LoadedConfig;
use slopvac_plugins::{CompleteError, HookKind, HostConfig, PluginError, Shutdown, StderrLog};

use crate::env::Env;
use crate::errors::CliError;
use crate::plugin_loader::{InstalledPlugins, LoadRefusal};
use crate::redact;

/// Why a step of the provider plugin failed, kept typed as the cause of the review error: the
/// stable code, and the text with every absolute path redacted and escaped once for the
/// terminal, so the error chain names no path (policies.md section 1.7). The raw loader or
/// runner error is not kept, because its text and its own source chain can name paths.
#[derive(Debug, thiserror::Error)]
#[error("{text}")]
pub(crate) struct ProviderCause {
    code: &'static str,
    text: String,
}

impl ProviderCause {
    /// The cause of a failure under `code` with the raw `text`, with paths shown relative to
    /// `cwd`.
    fn new(code: &'static str, text: &str, cwd: &Path) -> Self {
        let shown = redact::redact_absolute(text, cwd);
        Self {
            code,
            text: slopvac_sanitize::line(&shown),
        }
    }

    /// The stable code of the failure.
    pub(crate) fn code(&self) -> &'static str {
        self.code
    }
}

/// The plugin named under `[review] provider`, resolved and started only when a call is due.
pub(crate) struct PluginProvider<'a> {
    id: String,
    offline: bool,
    env: &'a dyn Env,
    cwd: PathBuf,
    config: Option<&'a LoadedConfig>,
}

impl<'a> PluginProvider<'a> {
    /// The provider plugin `id` of the project around `cwd`, with the project config that
    /// `review` already resolved. The runner reads the same snapshot, never the files again.
    pub(crate) fn new(
        id: String,
        offline: bool,
        env: &'a dyn Env,
        cwd: &Path,
        config: Option<&'a LoadedConfig>,
    ) -> Self {
        Self {
            id,
            offline,
            env,
            cwd: cwd.to_path_buf(),
            config,
        }
    }

    /// A failure of the plugin layer under its own code, with every absolute path redacted and
    /// the text escaped once for the terminal, and its redacted cause kept.
    fn failure(&self, code: &'static str, text: &str) -> AgentsError {
        let cause = ProviderCause::new(code, text, &self.cwd);
        AgentsError::new_coded(cause.code(), cause.text.clone()).with_source(cause)
    }

    /// A failure of the call itself. The host's text is shown, except where it can carry what
    /// the plugin sent ([`PluginError::text_is_host_only`]). That text can quote the document
    /// (policies.md section 1.7), so only the code shows.
    fn call_failure(&self, error: &PluginError) -> AgentsError {
        if error.text_is_host_only() {
            self.failure(error.slopvac_code(), &error.to_string())
        } else {
            review::request_failed(error.slopvac_code())
        }
    }

    /// A refusal of the loader, under its own code, with its typed cause kept.
    fn load_failure(&self, refusal: &LoadRefusal) -> AgentsError {
        self.failure(refusal.code(), &refusal.to_string())
    }

    fn ask(
        &self,
        runner: &slopvac_plugins::Runner<'_>,
        loader: &InstalledPlugins<'_>,
        request: &ProviderRequest<'_>,
    ) -> Result<ProviderReply, AgentsError> {
        let locked = runner
            .locked_code(&self.id)
            .map_err(|e| self.failure(e.code(), &e.to_string()))?;
        // Contract rule (policies.md, `review`): a bad `SLOPVAC_TRUST` reports
        // `trust-env-invalid` before the install is read, so it also wins over a missing
        // provider hook.
        runner
            .require_trust_env()
            .map_err(|e| self.failure(e.code(), &e.to_string()))?;
        let (plugin, spec) = loader
            .try_load(&locked)
            .map_err(|e| self.load_failure(&e))?;
        // Before the start: a plugin that declares no provider hook is not a model provider.
        if !spec
            .declaration
            .hooks
            .iter()
            .any(|h| h.kind == HookKind::Provider.as_str())
        {
            return Err(review::not_a_provider());
        }
        let host = runner
            .start(&plugin, spec, &provider_host_config())
            .map_err(|e| self.failure(e.code(), &e.to_string()))?;
        // After the handshake: the first provider hook the plugin offered answers.
        let hook = host
            .negotiated()
            .hooks
            .iter()
            .find(|h| h.kind == HookKind::Provider.as_str())
            .map(|h| h.id.clone());
        // The plan's own request goes out as it is (threat model TM-19).
        let answers = hook
            .as_deref()
            .map(|hook| host.complete_checked(hook, request.call));
        // The models of a successful reply reach the review as they are, for its comparison,
        // but no notice may show one when the plugin receives variables (config.md, section
        // 1.3.1).
        let withheld = host.withholds_text();
        let shutdown = host.shutdown();
        // A failure of the request comes first, then an item the provider failed; the shutdown
        // can only add to a reply that is clean.
        let answers = match answers {
            None => return Err(review::not_a_provider()),
            Some(Err(CompleteError::Refused(_))) => {
                // The one stage that plugin-protocol.md section 5.3 reports under the review code.
                return Err(review::reply_invalid(request.items.len()));
            }
            Some(Err(other)) => return Err(self.call_failure(&PluginError::from(other))),
            Some(Ok(answers)) => answers,
        };
        if let Some(code) = shutdown_code(&shutdown)
            && answers.iter().all(Result::is_ok)
        {
            return Err(review::shutdown_failed(code));
        }
        Ok(ProviderReply::new(
            answers
                .into_iter()
                .enumerate()
                .map(|(index, answer)| match answer {
                    Ok(done) => ReplyItem::text(index, done.text, done.model),
                    Err(failed) => ReplyItem::failed(index, failed.code_name()),
                })
                .collect(),
        )
        .with_models_withheld(withheld))
    }
}

/// The host settings for a provider: its standard error reaches the debug log by length only,
/// because a provider receives the document and can echo it (policies.md section 1.7).
fn provider_host_config() -> HostConfig {
    HostConfig {
        stderr_log: StderrLog::Lengths,
        ..HostConfig::default()
    }
}

/// The host code for a shutdown that was not clean, or `None` for a clean one: a protocol
/// violation, the code of the failure that kept the plugin from acknowledging `shutdown` (an
/// error answer, an exit, a timeout), the host's cleanup after a clean exit that outlasted its
/// wait, or an exit that was not the clean status 0 after `shutdown` and `exit`
/// (plugin-protocol.md sections 3, 6.3 and 10).
fn shutdown_code(shutdown: &Shutdown) -> Option<&'static str> {
    if shutdown.clean() {
        None
    } else if shutdown.violation.is_some() {
        Some("plugin-protocol-violation")
    } else if let Some(refused) = &shutdown.refused {
        Some(refused.slopvac_code())
    } else if shutdown.clean_but_for_cleanup() {
        Some("plugin-cleanup-incomplete")
    } else {
        Some("plugin-exited")
    }
}

impl ModelProvider for PluginProvider<'_> {
    fn name(&self) -> &str {
        &self.id
    }

    fn model(&self) -> Option<&str> {
        None
    }

    fn review(&self, request: &ProviderRequest<'_>) -> Result<ProviderReply, AgentsError> {
        crate::run::with_plugin_runner(
            self.offline,
            self.env,
            &self.cwd,
            self.config,
            // The provider's config is the project config of `slopvac review`, its root.
            true,
            |runner, loader| Ok(self.ask(runner, loader, request)),
        )
        .map_err(|e: CliError| AgentsError::new_coded(e.code, e.message))?
    }
}

#[cfg(test)]
mod tests {
    use slopvac_plugin_loader::SyncedError;

    use super::*;

    /// A shutdown that only the host's cleanup kept from being clean reports the cleanup's own
    /// code, not `plugin-exited`: the provider acknowledged `shutdown` and left with status 0,
    /// so no request was pending when it ended.
    #[cfg(unix)]
    #[test]
    fn a_cleanup_that_outlasts_its_wait_reports_its_own_code() {
        use std::os::unix::process::ExitStatusExt as _;
        let mut shutdown = Shutdown {
            acknowledged: true,
            refused: None,
            left: true,
            cleanup_incomplete: true,
            status: Some(std::process::ExitStatus::from_raw(0)),
            teardown: slopvac_plugins::Teardown::default(),
            violation: None,
            accounting_incomplete: false,
        };
        assert_eq!(shutdown_code(&shutdown), Some("plugin-cleanup-incomplete"));
        // A plugin that also did not leave on its own keeps the code of its exit.
        shutdown.left = false;
        assert_eq!(shutdown_code(&shutdown), Some("plugin-exited"));
    }

    /// A loader refusal reaches the review error with its cause kept typed: the code, beside the
    /// same text.
    #[test]
    fn a_load_refusal_keeps_its_typed_cause() {
        let env = crate::env::MapEnv::new(&[], false);
        let provider = PluginProvider::new("p".to_owned(), true, &env, Path::new("/project"), None);
        let refusal = LoadRefusal::Synced(SyncedError::NotInstalled { id: "p".to_owned() });

        let error = provider.load_failure(&refusal);

        assert_eq!(error.code(), refusal.code());
        let cause =
            std::error::Error::source(&error).and_then(|s| s.downcast_ref::<ProviderCause>());
        assert!(cause.is_some(), "no typed load cause: {error:?}");
        let cause = cause.unwrap();
        assert_eq!(cause.code(), refusal.code());
        assert_eq!(cause.to_string(), error.to_string());
    }

    /// A plugin-layer failure keeps its redacted cause: the code beside the same text, and no
    /// link of the chain names a path outside the project.
    #[test]
    fn a_plugin_layer_failure_keeps_its_redacted_cause() {
        let env = crate::env::MapEnv::new(&[], false);
        let provider = PluginProvider::new("p".to_owned(), true, &env, Path::new("/project"), None);
        let code = "plugins-lock-unreadable";

        let error = provider.failure(code, "cannot read /elsewhere/x.lock");

        assert_eq!(error.code(), code);
        let cause =
            std::error::Error::source(&error).and_then(|s| s.downcast_ref::<ProviderCause>());
        assert!(cause.is_some(), "no typed cause: {error:?}");
        let cause = cause.unwrap();
        assert_eq!(cause.code(), code);
        assert_eq!(cause.to_string(), error.to_string());
        let mut link: Option<&(dyn std::error::Error + 'static)> =
            std::error::Error::source(&error);
        while let Some(e) = link {
            assert!(!e.to_string().contains("/elsewhere"), "path leaked: {e}");
            link = e.source();
        }
    }
}
