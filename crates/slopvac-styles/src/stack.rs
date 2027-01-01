use slopvac_config::{Code, PluginFile, PresetFailure, Presets, Setting};

use crate::resolve::apply_order;
use crate::{StyleError, StyleSource};

/// A [`StyleSource`] offered to the config stack as its style layers.
///
/// `LoadedConfig::resolve` in `slopvac-config` hands over the whole `styles` list. The
/// answer is one layer per style in application order, parents first, each ancestor once,
/// so the result matches [`fn@crate::resolve`] and a value in the explain output names the
/// preset that set it. [`fn@crate::resolve`] also checks the list for cycles, malformed
/// files and conflicts; `style_layers` has no error channel, so a list that fails to load
/// contributes nothing. A style file over its size cap and one that cannot be read are the exceptions:
/// [`Presets::check_styles`] reports them, and the config load fails with the code
/// `style-too-large` or `config-io`.
#[derive(Debug, Clone, Copy)]
pub struct StylePresets<S>(pub S);

impl<S: StyleSource> StylePresets<S> {
    /// Whether `listed` names the style `name`, under any spelling of its identity: the
    /// chain holds the first spelling that reached it, which may be a parent's bare one.
    fn lists(&self, listed: &[String], name: &str) -> bool {
        let identity = self.0.canonical(name);
        listed
            .iter()
            .any(|entry| self.0.canonical(entry) == identity)
    }
}

impl<S: StyleSource> Presets for StylePresets<S> {
    fn style(&self, name: &str) -> Option<Vec<Setting>> {
        let chain = apply_order(&[name.to_owned()], &self.0).ok()?;
        chain.last().map(|(_, s)| s.layer().to_vec())
    }

    fn style_layers(&self, listed: &[String]) -> Vec<Vec<Setting>> {
        apply_order(listed, &self.0)
            .map_or_default(|chain| chain.iter().map(|(_, s)| s.layer().to_vec()).collect())
    }

    fn check_styles(&self, listed: &[String]) -> Result<(), PresetFailure> {
        match apply_order(listed, &self.0) {
            Err(e @ StyleError::TooLarge { .. }) => Err(PresetFailure {
                code: Code::StyleTooLarge,
                message: e.to_string(),
            }),
            // A style that cannot be read (a FIFO, a device, an I/O failure) must not vanish
            // from the stack, so it fails the load like an oversized one.
            Err(e @ StyleError::Io { .. }) => Err(PresetFailure {
                code: Code::Io,
                message: e.to_string(),
            }),
            _ => Ok(()),
        }
    }

    /// `false` when a listed style sets `genre_settings = false` and the list resolves, as in
    /// [`Presets::style_layers`]. A list that does not resolve adds no layers and sets nothing,
    /// and a parent's value counts only when the parent is listed too.
    fn genre_settings(&self, listed: &[String]) -> bool {
        !apply_order(listed, &self.0).is_ok_and(|chain| {
            chain
                .iter()
                .any(|(name, style)| !style.genre_settings && self.lists(listed, name))
        })
    }

    fn genre_chain(&self, _name: &str) -> Vec<Vec<Setting>> {
        Vec::new()
    }

    fn plugin_config(&self, _name: &str) -> Option<PluginFile> {
        None
    }
}
