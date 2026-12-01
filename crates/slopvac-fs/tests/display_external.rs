//! `display_external` shows any path as outside every project.

use std::path::Path;

use rstest::rstest;
use slopvac_fs::display_external;

#[rstest]
#[case::absolute("/home/u/.local/state/slopvac/trust.json", "<external>/trust.json")]
#[case::relative_under_the_working_directory("docs/a.md", "<external>/a.md")]
#[case::dot_dot_folded("/state/slopvac/sub/../trust.json", "<external>/trust.json")]
#[case::no_file_name("/", "<external>")]
#[case::only_parents("../..", "<external>")]
fn a_path_shows_as_external_with_its_file_name_only(#[case] path: &str, #[case] shown: &str) {
    assert_eq!(display_external(Path::new(path)), shown);
}
