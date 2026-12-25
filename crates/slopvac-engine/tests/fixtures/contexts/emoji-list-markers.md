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

<!-- silent: fp, a numbered line in fenced output is not a list (PR #1720 review) -->
```text
1. 🚀 Install the plugin
```

<!-- silent: fp, a bullet line in fenced output is not a list -->
```text
- 🚀 Install the plugin
```

<!-- silent: fp, a numbered line in a tilde fence -->
~~~
1) 🚀 Install the plugin
~~~

<!-- silent: fp, a numbered line in an indented code block -->
Output:

    2. 🔧 Configure it
