<!-- rule: core:ai-tells-formatting.emoji-list-markers -->

<!-- fires: tp, an emoji after a bullet -->
- 🚀 Install the plugin

<!-- fires: tp, an emoji after each numbered list marker (sc49.8, rule 163) -->
<!-- matches: 1. 🚀  | 2. 🔧  -->
1. 🚀 Install the plugin
2. 🔧 Configure it

<!-- fires: tp, a parenthesis list marker -->
<!-- matches: 1) 🚀  -->
1) 🚀 Install the plugin

<!-- silent: fp, an Arabic-Indic digit is not a Markdown list marker -->
١. 🚀 Install the plugin

<!-- silent: fp, an emoji at the end of a numbered item -->
1. Install the plugin 🚀
