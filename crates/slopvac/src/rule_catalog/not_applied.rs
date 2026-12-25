//! The files of the synced plugins that a lint run does not apply. A run applies the rule
//! categories, the genres, the taggers and the terms files of a synced plugin, and the styles
//! that a config lists, as it applies a core style only when listed. So it reports each listed
//! plugin that provides a blocklist file. The `prime` snippets are not lint content, so they
//! count for nothing here.

use slopvac_messages::Catalog as _;
use slopvac_model::{
    Notice, NoticeData, NoticeLevel, NoticeMessage, PackId, PluginContentKind,
    PluginContentNotAppliedNoticeData,
};
use slopvac_plugin_loader::LoadedPack;

use super::messages::RuleCatalogNotice;
use crate::errors::CliError;

/// Whether a `plugin-content-not-applied` notice makes a lint run incomplete, so that it
/// exits 2. With `false` the notice stays in the report and the exit follows the findings.
pub(crate) const MAKES_RUN_INCOMPLETE: bool = true;

/// The plugins of `listed`, in that order, that provide files of a kind the run does not
/// apply, each with those kinds. `packs` holds the loaded packs, the listed ones among them.
pub(crate) fn of(
    listed: &[PackId],
    packs: &[LoadedPack],
) -> Vec<PluginContentNotAppliedNoticeData> {
    listed
        .iter()
        .filter_map(|id| {
            let pack = packs.iter().find(|p| &p.manifest().id == id)?;
            let provides = &pack.manifest().provides;
            // The run applies the plugin's taggers (`RunContext::of`) and terms files
            // (`lint_terms::plugin_terms`), so they are not listed.
            let kinds = [(PluginContentKind::Blocklist, &provides.blocklists)]
                .into_iter()
                .filter(|(_, files)| !files.is_empty())
                .map(|(kind, _)| kind);
            // A plugin that provides none of the kinds gets no notice.
            PluginContentNotAppliedNoticeData::new(id.as_str(), kinds)
        })
        .collect()
}

/// The message of the notice for `data`, with the plugin id escaped for one line.
pub(crate) fn message(data: &PluginContentNotAppliedNoticeData) -> String {
    slopvac_messages::render(&entry(data))
}

/// The warning notice for `data`, at the root of the report.
pub(crate) fn notice(data: &PluginContentNotAppliedNoticeData) -> Notice {
    #[expect(
        clippy::expect_used,
        reason = "the code is a registered kebab-case literal and a rendered template is never empty"
    )]
    let message = NoticeMessage::try_from_catalog(&entry(data))
        .expect("the registered notice is a valid notice message");
    Notice::from_catalog_data(
        NoticeLevel::Warning,
        message,
        NoticeData::plugin_content_not_applied(data.clone()),
    )
}

/// The error that makes the run incomplete for `data`, with the notice's code and text. The
/// text escapes the plugin id, so it goes to stderr as it is.
pub(crate) fn error(data: &PluginContentNotAppliedNoticeData) -> CliError {
    CliError::from_text(entry(data).code(), message(data))
}

/// The registry entry for `data`.
fn entry(data: &PluginContentNotAppliedNoticeData) -> RuleCatalogNotice {
    RuleCatalogNotice::PluginContentNotApplied {
        plugin: slopvac_sanitize::line(&data.plugin),
        kinds: data
            .kinds()
            .iter()
            .map(|kind| kind.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// The warning notice for a key that plugin `plugin`'s genre or style sets for another plugin,
/// which the run dropped (threat-model.md, X6).
pub(crate) fn ignored_notice(plugin: &PackId, key: &str) -> Notice {
    let entry = RuleCatalogNotice::PluginSettingIgnored {
        plugin: slopvac_sanitize::line(plugin.as_str()),
        key: slopvac_sanitize::line(key),
    };
    #[expect(
        clippy::expect_used,
        reason = "the code is a registered kebab-case literal and a rendered template is never empty"
    )]
    let message = NoticeMessage::try_from_catalog(&entry)
        .expect("the registered notice is a valid notice message");
    Notice::from_catalog_data(
        NoticeLevel::Warning,
        message,
        NoticeData::plugin_setting_ignored(plugin.as_str(), key),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin id cannot hold a control character, because the config and the lock refuse
    /// such an id before any plugin loads. The text still escapes the id it is given.
    #[test]
    fn a_plugin_id_with_a_control_character_renders_escaped() {
        let data =
            PluginContentNotAppliedNoticeData::new("ac\u{1b}[31mme", [PluginContentKind::Style])
                .expect("one kind");

        assert_eq!(
            message(&data),
            "plugin `ac\\u{1b}[31mme` provides style that this run does not apply, so their \
             checks did not run"
        );
        assert_eq!(notice(&data).message.as_str(), message(&data));
    }
}
