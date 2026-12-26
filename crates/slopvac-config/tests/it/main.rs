//! The integration tests of this crate, linked once: a module per former test file.
//! A hoisted helper module is declared first.

mod common;

mod conformance;
mod default_exclude;
mod directives;
mod explain_grouped;
mod formats_table;
mod frontmatter;
mod help_migrate;
mod index;
mod index_load;
mod level;
mod plugins;
mod plugins_root;
mod positions;
mod regressions;
mod render;
mod reserved_names;
mod root_key;
mod schema_agreement;
mod source_wire;
mod stack;
mod toml_parser_panic;
mod validate;
mod without_files;
