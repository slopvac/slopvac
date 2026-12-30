//! The X3 budgets (`docs/contract/threat-model.md`, section 6.7) for the plugins of one run.
//!
//! One [`Budget`] follows a run from the first plugin file read to the last plugin registered. The
//! loader charges it while it reads, before it compiles and after it compiles each pattern, so a
//! run stops as soon as a budget is crossed and no later plugin is read and no later pattern
//! compiles. [`crate::Plugins::new`] charges a fresh budget with the plugins it is given, through the
//! same methods, so a caller that loads plugins some other way meets the same limits. A refusal is
//! [`PluginLoadError::Budget`], which reports `rules-budget-exceeded` with the name of the budget.

use slopvac_rules::{BudgetHit, CompileBudget, PluginBudget};

use crate::{LoadedPlugin, PluginLoadError};

/// Most files one plugin may list in `provides`, once globs are expanded (`plugin-files`).
pub const MAX_PLUGIN_FILES: usize = slopvac_rules::MAX_PLUGIN_FILES;
/// Most bytes of files one plugin may supply, manifest included: 32 MiB (`plugin-bytes`).
pub const MAX_PLUGIN_BYTES: u64 = slopvac_rules::MAX_PLUGIN_BYTES;
/// Most bytes of plugin files that all plugins of a run may supply together, manifests included:
/// 128 MiB (`plugin-run-bytes`).
pub const MAX_RUN_BYTES: u64 = 4 * MAX_PLUGIN_BYTES;
/// Most rules that all plugins of a run may declare together (`plugin-run-rules`).
pub const MAX_RUN_RULES: usize = 20_000;
/// Most bytes of compiled rule patterns that all plugins of a run may hold together
/// (`plugin-run-pattern-bytes`): the size PCRE2 reports for each pattern (`PCRE2_INFO_SIZE`).
///
/// Each pattern is at most 8,192 bytes and each rule at most 4,096 tokens. The built-in core
/// uses a small part of the budget (the `the_core_plugin_stays_far_below_the_pattern_budget`
/// test holds it under a tenth).
pub const MAX_RUN_PATTERN_BYTES: u64 = 64 * 1024 * 1024;
/// Most bytes of JIT code that the rule patterns of one load may hold together: 128 MiB
/// (`PCRE2_INFO_JITSIZE`, threat-model.md X3). A pattern whose JIT code would cross it compiles
/// again for the interpreter, so this budget never refuses a plugin. Zero compiles every plugin
/// pattern for the interpreter.
pub const MAX_RUN_JIT_BYTES: u64 = 128 * 1024 * 1024;

/// The limits of a run. [`Limits::default`] holds the values above; a test passes smaller ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// Files per plugin.
    pub plugin_files: usize,
    /// Bytes per plugin.
    pub plugin_bytes: u64,
    /// Bytes for the whole run.
    pub run_bytes: u64,
    /// Rules for the whole run.
    pub run_rules: usize,
    /// Compiled pattern bytes for the whole run.
    pub run_pattern_bytes: u64,
    /// JIT code bytes for the whole run. Zero keeps plugin patterns off the JIT.
    pub run_jit_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            plugin_files: MAX_PLUGIN_FILES,
            plugin_bytes: MAX_PLUGIN_BYTES,
            run_bytes: MAX_RUN_BYTES,
            run_rules: MAX_RUN_RULES,
            run_pattern_bytes: MAX_RUN_PATTERN_BYTES,
            run_jit_bytes: MAX_RUN_JIT_BYTES,
        }
    }
}

/// What a run has used so far.
#[derive(Debug, Clone)]
pub struct Budget {
    limits: Limits,
    bytes: u64,
    rules: usize,
    pattern_bytes: u64,
    jit_bytes: u64,
    /// Whether a checked load charged the embedded core already. A run that loads the plugins
    /// of several configs charges the core once.
    core_charged: bool,
}

impl Default for Budget {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

impl Budget {
    /// An unused budget under `limits`.
    #[must_use]
    pub const fn new(limits: Limits) -> Self {
        Self {
            limits,
            bytes: 0,
            rules: 0,
            pattern_bytes: 0,
            jit_bytes: 0,
            core_charged: false,
        }
    }

    /// The limits.
    #[must_use]
    pub const fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Mark the embedded core as charged, and say whether it was charged before.
    pub(crate) const fn charge_core_once(&mut self) -> bool {
        let before = self.core_charged;
        self.core_charged = true;
        before
    }

    /// Count `n` bytes read from a plugin file.
    pub(crate) fn charge_bytes(&mut self, n: u64) -> Result<(), PluginLoadError> {
        self.bytes = self.bytes.saturating_add(n);
        if self.bytes > self.limits.run_bytes {
            return Err(refusal(PluginBudget::RunBytes, self.limits.run_bytes));
        }
        Ok(())
    }

    /// Count `n` rules a plugin declares, before any is compiled.
    pub(crate) fn charge_rules(&mut self, n: usize) -> Result<(), PluginLoadError> {
        self.rules = self.rules.saturating_add(n);
        if self.rules > self.limits.run_rules {
            return Err(refusal(
                PluginBudget::RunRules,
                self.limits.run_rules as u64,
            ));
        }
        Ok(())
    }

    /// The compiled pattern bytes counted so far.
    pub(crate) const fn pattern_used(&self) -> u64 {
        self.pattern_bytes
    }

    /// Count `n` bytes of compiled patterns that a plugin already holds.
    fn charge_patterns(&mut self, n: u64) -> Result<(), PluginLoadError> {
        self.pattern_bytes = self.pattern_bytes.saturating_add(n);
        self.check_patterns().map_err(PluginLoadError::from)
    }

    fn check_patterns(&self) -> Result<(), BudgetHit> {
        if self.pattern_bytes > self.limits.run_pattern_bytes {
            return Err(BudgetHit {
                budget: PluginBudget::RunPatternBytes,
                limit: self.limits.run_pattern_bytes,
            });
        }
        Ok(())
    }

    /// Count everything a loaded plugin used.
    pub(crate) fn charge_plugin(&mut self, plugin: &LoadedPlugin) -> Result<(), PluginLoadError> {
        self.charge_bytes(plugin.bytes)?;
        self.charge_rules(plugin.rule_count())?;
        self.charge_patterns(plugin.pattern_bytes)
    }
}

/// A pattern reserves its source bytes before it compiles, so a budget with nothing left
/// compiles nothing. When it has compiled, the reservation gives way to the compiled size.
impl CompileBudget for Budget {
    fn reserve(&mut self, source_bytes: usize) -> Result<(), BudgetHit> {
        self.pattern_bytes = self.pattern_bytes.saturating_add(source_bytes as u64);
        self.check_patterns()
    }

    fn settle(&mut self, source_bytes: usize, compiled_bytes: usize) -> Result<(), BudgetHit> {
        self.pattern_bytes = self
            .pattern_bytes
            .saturating_sub(source_bytes as u64)
            .saturating_add(compiled_bytes as u64);
        self.check_patterns()
    }

    /// JIT code is counted apart from the compiled size, so a plugin that fits the compiled
    /// budget still loads when its JIT code does not fit: the pattern runs on the interpreter.
    fn admit_jit(&mut self, jit_bytes: usize) -> bool {
        let total = self.jit_bytes.saturating_add(jit_bytes as u64);
        if total > self.limits.run_jit_bytes {
            return false;
        }
        self.jit_bytes = total;
        true
    }
}

pub(crate) fn refusal(budget: PluginBudget, limit: u64) -> PluginLoadError {
    PluginLoadError::Budget {
        budget,
        limit,
        plugin: None,
        tree: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Source, core_source};

    #[test]
    fn the_shared_core_charges_a_run_budget_as_a_fresh_core_load_does() {
        let interpreted = slopvac_rules::CompileOptions::default();
        let mut fresh = Budget::default();
        LoadedPlugin::load_embedded_core(&mut fresh, &interpreted).unwrap();
        // The first call compiles the shared core, so the later calls take the shared copy.
        let first = LoadedPlugin::embedded_core_within(&mut Budget::default()).unwrap();
        let mut shared = Budget::default();

        let core = LoadedPlugin::embedded_core_within(&mut shared).unwrap();

        assert_eq!(
            (
                shared.bytes,
                shared.rules,
                shared.pattern_bytes,
                shared.jit_bytes
            ),
            (
                fresh.bytes,
                fresh.rules,
                fresh.pattern_bytes,
                fresh.jit_bytes
            )
        );
        assert!(std::ptr::eq(core.rules(), first.rules()));
        let exact = Limits {
            run_rules: core.rule_count(),
            ..Limits::default()
        };
        let at_the_limit = LoadedPlugin::embedded_core_within(&mut Budget::new(exact)).unwrap();
        assert!(std::ptr::eq(at_the_limit.rules(), first.rules()));
        let tight = Limits {
            run_rules: core.rule_count() - 1,
            ..Limits::default()
        };
        let fresh =
            LoadedPlugin::load_embedded_core(&mut Budget::new(tight), &interpreted).unwrap_err();
        let shared = LoadedPlugin::embedded_core_within(&mut Budget::new(tight)).unwrap_err();
        assert_eq!(
            shared.budget(),
            Some((PluginBudget::RunRules, tight.run_rules as u64))
        );
        assert_eq!(shared.budget(), fresh.budget());
        assert_eq!(shared.budget_plugin(), Some("core"));
        assert_eq!(shared.budget_plugin(), fresh.budget_plugin());
        assert_eq!(shared.tree(), fresh.tree());
    }

    #[test]
    fn the_core_plugin_stays_far_below_the_pattern_budget() {
        let mut budget = Budget::default();

        LoadedPlugin::load_within(&core_source(), Source::Core, &mut budget).unwrap();

        assert!(budget.pattern_used() > 0);
        assert!(
            budget.pattern_used() < MAX_RUN_PATTERN_BYTES / 10,
            "{}",
            budget.pattern_used()
        );
    }
}
