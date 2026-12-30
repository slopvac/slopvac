//! The files of the synced plugins that a lint run does not apply. A run applies the rule
//! categories, the genres, the taggers and the terms files of a synced plugin, and the styles
//! that a config lists, as it applies a core style only when listed. So it reports each listed
//! plugin that provides a blocklist file. The `prime` snippets are not lint content, so they
//! count for nothing here.

use slopvac_model::{
    Notice, NoticeData, NoticeLevel, NoticeMessage, PluginContentKind,
    PluginContentNotAppliedNoticeData, PluginEnvNestedIgnoredNoticeData, PluginId,
};
use slopvac_plugin_loader::LoadedPlugin;

use super::messages::RuleCatalogNotice;
use crate::errors::CliError;

/// Whether a `plugin-content-not-applied` notice makes a lint run incomplete, so that it
/// exits 2. With `false` the notice stays in the report and the exit follows the findings.
pub(crate) const MAKES_RUN_INCOMPLETE: bool = true;

/// The plugins of `listed`, in that order, that provide files of a kind the run does not
/// apply, each with those kinds. `plugins` holds the loaded plugins, the listed ones among them.
pub(crate) fn of(
    listed: &[PluginId],
    plugins: &[LoadedPlugin],
) -> Vec<PluginContentNotAppliedNoticeData> {
    listed
        .iter()
        .filter_map(|id| {
            let plugin = plugins.iter().find(|p| &p.manifest().id == id)?;
            let provides = &plugin.manifest().provides;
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
    CliError::from_catalog(&entry(data))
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
pub(crate) fn ignored_notice(plugin: &PluginId, key: &str) -> Notice {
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

/// The warning notice for a nested config whose `[[plugins]]` entries list variables that the
/// run did not grant, because only the run's root config grants (config.md, section 1.3.1).
pub(crate) fn env_nested_notice(data: &PluginEnvNestedIgnoredNoticeData) -> Notice {
    #[expect(
        clippy::expect_used,
        reason = "the code is a registered kebab-case literal and a rendered template is never empty"
    )]
    let message = NoticeMessage::try_from_catalog(&env_nested_entry(data))
        .expect("the registered notice is a valid notice message");
    Notice::from_catalog_data(
        NoticeLevel::Warning,
        message,
        NoticeData::plugin_env_nested_ignored(data.config.as_str(), data.plugins.iter().cloned()),
    )
}

/// The message of `notice` for one line of a terminal. [`env_nested_notice`] already escapes
/// the path and ids in its message, so a second pass would double its escapes.
pub(crate) fn notice_line_text(notice: &Notice) -> String {
    if notice.code.as_str() == "plugin-env-nested-ignored" {
        notice.message.as_str().to_owned()
    } else {
        slopvac_sanitize::line(notice.message.as_str())
    }
}

/// The message of [`env_nested_notice`], with the path and each id escaped for one line.
pub(crate) fn env_nested_message(data: &PluginEnvNestedIgnoredNoticeData) -> String {
    slopvac_messages::render(&env_nested_entry(data))
}

/// The registry entry for `data`.
fn env_nested_entry(data: &PluginEnvNestedIgnoredNoticeData) -> RuleCatalogNotice {
    RuleCatalogNotice::PluginEnvNestedIgnored {
        config: slopvac_sanitize::line(&data.config),
        plugins: data
            .plugins
            .iter()
            .map(|id| format!("`{}`", slopvac_sanitize::line(id)))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The notice text escapes the config path and each plugin id it is given, and names no
    /// variable.
    #[test]
    fn the_nested_env_notice_renders_escaped() {
        let data = PluginEnvNestedIgnoredNoticeData::new("sub/\u{1b}x.toml", ["acme", "b\nc"]);
        let notice = env_nested_notice(&data);
        assert_eq!(notice.code.as_str(), "plugin-env-nested-ignored");
        assert_eq!(notice.level, NoticeLevel::Warning);
        assert_eq!(notice.message.as_str(), env_nested_message(&data));
        assert_eq!(
            env_nested_message(&data),
            "`sub/\\u{1b}x.toml` lists environment variables for plugin `acme`, `b\\u{a}c`, but \
             only the run's root config grants them, so these entries were ignored and any launch \
             of the plugin uses the baseline environment; run slopvac from that directory or \
             pass `--config` to grant them"
        );
    }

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
