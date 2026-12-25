use super::*;

/// The comparison's lookup for one document ends after the home directory, as lint's does:
/// a config above the home directory never covers a document below it, the settings of such
/// a document come from the home directory and not from the migration root, and the home
/// directory's own config still covers it.
#[test]
fn the_per_document_lookup_ends_after_the_home_directory() {
    let base = Path::new("/t");
    let home = Path::new("/t/home");
    let doc = Path::new("/t/home/project/doc.md");
    let configs = |dirs: &[&str]| -> HashMap<PathBuf, String> {
        dirs.iter()
            .map(|d| (Path::new(d).join(CONFIG_NAME), String::new()))
            .collect()
    };
    // A config above the home directory does not cover the document, and the lookup ended
    // there, so no config above the root applies either.
    let above = configs(&["/t"]);
    assert_eq!(nearest_config(base, doc, Some(home), &above), None);
    assert!(capped_by_home(doc, base, Some(home)));
    assert_eq!(uncovered_dir(base, doc, Some(home)), home);
    // The home directory's own config covers it.
    let own = configs(&["/t", "/t/home"]);
    assert_eq!(
        nearest_config(base, doc, Some(home), &own),
        Some(home.to_owned())
    );
    // With no ceiling the config above applies, and the settings come from the root.
    assert_eq!(
        nearest_config(base, doc, None, &above),
        Some(base.to_owned())
    );
    assert!(!capped_by_home(doc, base, None));
    assert_eq!(uncovered_dir(base, doc, None), base);
    // A home directory above the root caps no lookup below it.
    assert!(!capped_by_home(doc, base, Some(Path::new("/"))));
}
