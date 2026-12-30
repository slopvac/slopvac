//! A CR-only document keeps its fenced example and every terminator, and a later 2.x
//! directive is rewritten, in the plan and in the file that `--write` leaves.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use snapbox::cmd::{Command, cargo_bin};

use crate::isolated_home;
use isolated_home::TestHome;

const CONFIG: &str = "schema_version = 2\n";
const OLD: &str = "<!-- slopvac-allow: rule=prose-format.no-unicode-dash reason=x -->";
const NEW: &str = "<!-- slopvac-allow: rule=core:prose-format.no-unicode-dash reason=x -->";

fn migrate(dir: &std::path::Path, args: &[&str]) -> String {
    let home = TestHome::new().expect("create the private home");
    let assert = home
        .snapbox(Command::new(cargo_bin!("slopvac")))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .arg("migrate")
        .arg(dir)
        .args(args)
        .assert()
        .success();
    let out = assert.get_output();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn heavy_a_cr_only_document_is_rewritten_byte_for_byte_after_its_example() {
    let dir = tempfile::tempdir().expect("temp dir");
    let doc = dir.path().join("a.md");
    let before = format!("```\r{OLD}\r```\r\rText\r{OLD}\rMore\r");
    let after = format!("```\r{OLD}\r```\r\rText\r{NEW}\rMore\r");
    std::fs::write(dir.path().join("slopvac.toml"), CONFIG).expect("config");
    std::fs::write(&doc, &before).expect("doc");
    let plan = migrate(dir.path(), &[]);
    assert!(plan.contains("a.md"), "{plan}");
    assert_eq!(std::fs::read(&doc).expect("doc"), before.as_bytes());
    migrate(dir.path(), &["--write"]);
    assert_eq!(std::fs::read(&doc).expect("doc"), after.as_bytes());
}

#[test]
fn heavy_a_fence_in_a_list_item_keeps_its_example_and_the_later_directive_is_rewritten() {
    let dir = tempfile::tempdir().expect("temp dir");
    let doc = dir.path().join("a.md");
    let before = format!("- step\n  ```\n  {OLD}\n  ```\n\nText\n{OLD}\n");
    let after = format!("- step\n  ```\n  {OLD}\n  ```\n\nText\n{NEW}\n");
    std::fs::write(dir.path().join("slopvac.toml"), CONFIG).expect("config");
    std::fs::write(&doc, &before).expect("doc");
    let plan = migrate(dir.path(), &[]);
    let change = format!("@@ -4,4 +4,4 @@\n   ```\n \n Text\n-{OLD}\n+{NEW}\n");
    assert!(plan.contains(&format!("+++ b/a.md\n{change}")), "{plan}");
    assert_eq!(std::fs::read(&doc).expect("doc"), before.as_bytes());
    migrate(dir.path(), &["--write"]);
    assert_eq!(std::fs::read(&doc).expect("doc"), after.as_bytes());
}
