//! The `terms` subcommands through `command()` and `run()`.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::path::{Path, PathBuf};

use slopvac_terms::cli::{command, markdown_code_ranges, run};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("slopvac-terms-cli-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn terms(dir: &Path, cli_args: &[&str]) -> (i32, String) {
    let mut argv = vec!["terms"];
    argv.extend_from_slice(cli_args);
    let m = command().try_get_matches_from(argv).unwrap();
    let mut buf = Vec::new();
    let code = run(&m, dir, &mut buf).unwrap();
    (code, String::from_utf8(buf).unwrap())
}

fn file(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(".slopvac/terms.toml")).unwrap()
}

#[test]
fn add_infers_case_sensitivity_from_the_term() {
    let dir = scratch("add-infer");
    let (code, out) = terms(&dir, &["add", "dbt"]);
    assert_eq!((code, out.as_str()), (0, "added dbt (ignoring case)\n"));
    let (_, out) = terms(
        &dir,
        &[
            "add",
            "AcmeCloud",
            "--kind",
            "product",
            "--variant",
            "Acme Cloud",
        ],
    );
    assert_eq!(out, "added AcmeCloud (flags wrong case)\n");
    let text = file(&dir);
    assert!(
        text.contains("term = \"dbt\"\nignore_case = true"),
        "{text}"
    );
    assert!(text.contains("term = \"AcmeCloud\""), "{text}");
    assert!(text.contains("kind = \"product\""), "{text}");
    assert!(text.contains("variants = [\"Acme Cloud\"]"), "{text}");
    assert!(!text.contains("ignore_case = true\nkind"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn add_flag_overrides_the_inference() {
    let dir = scratch("add-flag");
    terms(&dir, &["add", "Foo", "--ignore-case"]);
    terms(&dir, &["add", "bar", "--case-sensitive"]);
    let text = file(&dir);
    assert!(
        text.contains("term = \"Foo\"\nignore_case = true"),
        "{text}"
    );
    assert!(!text.contains("term = \"bar\"\nignore_case"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn add_and_remove_keep_comments_and_layout() {
    let dir = scratch("comments");
    std::fs::create_dir_all(dir.join(".slopvac")).unwrap();
    std::fs::write(
        dir.join(".slopvac/terms.toml"),
        "# our product names\nschema_version = 3\n\n# main product\n[[terms]]\nterm = \"Acme\"\n",
    )
    .unwrap();
    terms(&dir, &["add", "Widget"]);
    let text = file(&dir);
    assert!(
        text.starts_with("# our product names\nschema_version = 3\n"),
        "{text}"
    );
    assert!(
        text.contains("# main product\n[[terms]]\nterm = \"Acme\""),
        "{text}"
    );
    let (code, _) = terms(&dir, &["remove", "Widget"]);
    assert_eq!(code, 0);
    let text = file(&dir);
    assert!(text.contains("# main product"), "{text}");
    assert!(!text.contains("Widget"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn remove_reports_a_missing_term_with_exit_1() {
    let dir = scratch("remove-missing");
    terms(&dir, &["add", "Acme"]);
    let (code, out) = terms(&dir, &["remove", "Nope"]);
    assert_eq!(code, 1);
    assert!(out.starts_with("no term Nope in "), "{out}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn adding_a_duplicate_is_an_error() {
    let dir = scratch("dup");
    terms(&dir, &["add", "Acme"]);
    let m = command()
        .try_get_matches_from(["terms", "add", "Acme"])
        .unwrap();
    let e = run(&m, &dir, &mut Vec::new()).unwrap_err();
    assert!(
        matches!(
            e,
            slopvac_terms::TermsError::Entry {
                problem: slopvac_terms::EntryProblem::Duplicate,
                ..
            }
        ),
        "{e:?}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn list_filters_by_kind_and_can_include_builtins() {
    let dir = scratch("list");
    terms(&dir, &["add", "Acme", "--kind", "product"]);
    terms(&dir, &["add", "Zed", "--kind", "tool"]);
    let (_, out) = terms(&dir, &["list", "--kind", "product"]);
    assert_eq!(out, "Acme\tproduct\tproject\n");
    let (_, out) = terms(&dir, &["list", "--builtin", "--kind", "protocol"]);
    assert!(out.contains("TCP\tprotocol\tbuiltin\n"), "{out}");
    assert!(!out.contains("Acme"), "{out}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn search_matches_terms_and_variants_ignoring_case() {
    let dir = scratch("search");
    terms(&dir, &["add", "Acme", "--variant", "ACME Corp"]);
    let (code, out) = terms(&dir, &["search", "acme c"]);
    assert_eq!((code, out.as_str()), (0, "Acme\t-\tproject\n"));
    let (code, out) = terms(&dir, &["search", "zzzz"]);
    assert_eq!((code, out.as_str()), (1, ""));
    let (_, out) = terms(&dir, &["search", "kubern"]);
    assert_eq!(out, "Kubernetes\ttool\tbuiltin\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn check_reports_wrong_case_with_position_and_skips_code() {
    let dir = scratch("check");
    std::fs::write(
        dir.join("doc.md"),
        "We use Github.\nRun `github` here.\n```\ngithub\n```\nAnd acme works.\n",
    )
    .unwrap();
    terms(&dir, &["add", "Acme"]);
    let (code, out) = terms(&dir, &["check", "doc.md"]);
    assert_eq!(code, 1);
    assert_eq!(
        out,
        "doc.md:1:8: Github -> GitHub\ndoc.md:6:5: acme -> Acme\n"
    );
    std::fs::write(dir.join("clean.md"), "GitHub is fine.\n").unwrap();
    let (code, out) = terms(&dir, &["check", "clean.md"]);
    assert_eq!((code, out.as_str()), (0, ""));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn check_counts_columns_in_code_points_across_cr_lines_after_a_bom() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("doc.md"),
        "\u{feff}Github.\r\u{e9}\u{e9} Github.\r\n",
    )
    .unwrap();
    let (code, out) = terms(dir.path(), &["check", "doc.md"]);
    assert_eq!(
        (code, out.as_str()),
        (
            1,
            "doc.md:1:1: Github -> GitHub\ndoc.md:2:4: Github -> GitHub\n"
        )
    );
}

#[test]
fn project_terms_override_builtin_spellings() {
    let dir = scratch("override");
    terms(&dir, &["add", "GitHub", "--ignore-case"]);
    std::fs::write(dir.join("doc.md"), "We use Github.\n").unwrap();
    let (code, _) = terms(&dir, &["check", "doc.md"]);
    assert_eq!(code, 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn import_reads_vale_accept_and_skips_patterns() {
    let dir = scratch("import-vale");
    std::fs::write(
        dir.join("accept.txt"),
        "# comment\nKubernetes\n[Kk]ubectl\nwebhook\n\nKubernetes\n",
    )
    .unwrap();
    terms(&dir, &["add", "webhook"]);
    let (code, out) = terms(&dir, &["import", "--from", "vale", "accept.txt"]);
    assert_eq!(code, 0);
    assert_eq!(
        out,
        "imported 1 terms (1 already present, 1 patterns skipped)\nskipped pattern: [Kk]ubectl\n"
    );
    assert!(file(&dir).contains("term = \"Kubernetes\""));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn import_reads_cspell_with_comments() {
    let dir = scratch("import-cspell");
    std::fs::write(
        dir.join("cspell.json"),
        "{\n // project words\n \"version\": \"0.2\",\n \"words\": [\"frobnicate\", \"Zeta\"],\n \"ignoreWords\": [\"a//b\"] /* x */\n}\n",
    )
    .unwrap();
    let (_, out) = terms(&dir, &["import", "--from", "cspell", "cspell.json"]);
    assert_eq!(
        out,
        "imported 3 terms (0 already present, 0 patterns skipped)\n"
    );
    let text = file(&dir);
    assert!(
        text.contains("term = \"frobnicate\"\nignore_case = true"),
        "{text}"
    );
    assert!(text.contains("term = \"Zeta\""), "{text}");
    assert!(text.contains("term = \"a//b\""), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn import_reads_codespell_lists_in_both_forms() {
    let dir = scratch("import-codespell");
    std::fs::write(dir.join("ignore.txt"), "# c\nfrobz\nmispel\n").unwrap();
    std::fs::write(
        dir.join(".codespellrc"),
        "[codespell]\nignore-words-list = alpha,beta\nskip = x\n",
    )
    .unwrap();
    let (_, out) = terms(&dir, &["import", "--from", "codespell", "ignore.txt"]);
    assert!(out.starts_with("imported 2 terms"), "{out}");
    let (_, out) = terms(&dir, &["import", "--from", "codespell", ".codespellrc"]);
    assert!(out.starts_with("imported 2 terms"), "{out}");
    let text = file(&dir);
    for w in ["frobz", "mispel", "alpha", "beta"] {
        assert!(text.contains(&format!("term = \"{w}\"")), "{w}: {text}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn files_flag_selects_the_terms_file() {
    let dir = scratch("files");
    terms(&dir, &["add", "Acme", "--files", "docs/my-terms.toml"]);
    assert!(dir.join("docs/my-terms.toml").exists());
    assert!(!dir.join(".slopvac/terms.toml").exists());
    let (_, out) = terms(&dir, &["list", "--files", "docs/my-terms.toml"]);
    assert_eq!(out, "Acme\t-\tproject\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

fn write_terms(dir: &Path, text: &str) {
    std::fs::create_dir_all(dir.join(".slopvac")).unwrap();
    std::fs::write(dir.join(".slopvac/terms.toml"), text).unwrap();
}

#[test]
fn case_sensitive_flag_is_serialised_and_changes_checking() {
    let dir = scratch("case-flag");
    let (_, out) = terms(&dir, &["add", "Go", "--case-sensitive"]);
    assert_eq!(out, "added Go (exact spelling only)\n");
    let text = file(&dir);
    assert!(
        text.contains("term = \"Go\"\ncase_sensitive = true"),
        "{text}"
    );
    assert!(!text.contains("ignore_case"), "{text}");
    std::fs::write(dir.join("doc.md"), "We go to Go and then go again.\n").unwrap();
    let (code, out) = terms(&dir, &["check", "doc.md"]);
    assert_eq!((code, out.as_str()), (0, ""));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn inline_array_files_support_add_remove_and_import() {
    let dir = scratch("inline");
    write_terms(
        &dir,
        "# project terms\nschema_version = 3\nterms = [\n  # the product\n  { term = \"Acme\", kind = \"product\" },\n  { term = \"Zed\" },\n]\n",
    );
    let (code, _) = terms(&dir, &["add", "Widget", "--kind", "tool"]);
    assert_eq!(code, 0);
    let text = file(&dir);
    assert!(text.starts_with("# project terms\n"), "{text}");
    assert!(text.contains("# the product"), "{text}");
    assert!(text.contains("term = \"Widget\""), "{text}");
    let (_, out) = terms(&dir, &["list"]);
    assert_eq!(
        out,
        "Acme\tproduct\tproject\nZed\t-\tproject\nWidget\ttool\tproject\n"
    );
    let (code, _) = terms(&dir, &["remove", "Zed"]);
    assert_eq!(code, 0);
    assert!(!file(&dir).contains("Zed"));
    assert!(file(&dir).contains("# the product"));
    std::fs::write(dir.join("accept.txt"), "Kubernetes\nAcme\n").unwrap();
    let (_, out) = terms(&dir, &["import", "--from", "vale", "accept.txt"]);
    assert!(
        out.starts_with("imported 1 terms (1 already present"),
        "{out}"
    );
    let (_, out) = terms(&dir, &["list"]);
    assert_eq!(
        out,
        "Acme\tproduct\tproject\nWidget\ttool\tproject\nKubernetes\t-\tproject\n"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn remove_from_a_mixed_file_leaves_the_other_terms() {
    let dir = scratch("remove-inline");
    write_terms(
        &dir,
        "schema_version = 3\nterms = [{ term = \"A\" }, { term = \"B\" }]\n",
    );
    terms(&dir, &["remove", "A"]);
    let text = file(&dir);
    assert!(text.starts_with("schema_version = 3\nterms = ["), "{text}");
    assert!(!text.contains("\"A\""), "{text}");
    let (_, out) = terms(&dir, &["list"]);
    assert_eq!(out, "B\t-\tproject\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn vale_comments_need_a_space_and_hash_tags_are_entries() {
    let dir = scratch("vale-comments");
    std::fs::write(dir.join("accept.txt"), "# a comment\n#\n#tag\nGitHub\n").unwrap();
    let (_, out) = terms(&dir, &["import", "--from", "vale", "accept.txt"]);
    assert_eq!(
        out,
        "imported 3 terms (0 already present, 0 patterns skipped)\n"
    );
    let text = file(&dir);
    assert!(text.contains("term = \"#tag\""), "{text}");
    assert!(text.contains("term = \"#\""), "{text}");
    assert!(!text.contains("a comment"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Vale trims a line before it tests for a comment, so an indented `# a` is a comment.
#[test]
fn an_indented_vale_comment_is_a_comment() {
    let dir = scratch("vale-indented-comment");
    std::fs::write(dir.join("accept.txt"), "  # a\n\t# b c\nGitHub\n").unwrap();
    let (_, out) = terms(&dir, &["import", "--from", "vale", "accept.txt"]);
    assert_eq!(
        out,
        "imported 1 terms (0 already present, 0 patterns skipped)\n"
    );
    let text = file(&dir);
    assert!(!text.contains("# a") && !text.contains("# b"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn codespell_quoted_lists_parse_and_malformed_ones_change_nothing() {
    let dir = scratch("codespell-quotes");
    std::fs::write(
        dir.join("pyproject.toml"),
        "[tool.codespell]\nignore-words-list = \"alpha,beta\"\n",
    )
    .unwrap();
    let (_, out) = terms(&dir, &["import", "--from", "codespell", "pyproject.toml"]);
    assert!(out.starts_with("imported 2 terms"), "{out}");
    let before = file(&dir);
    for bad in [
        "ignore-words-list = \"alpha,beta\n",
        "ignore-words-list = ['a', 'b']\n",
    ] {
        std::fs::write(dir.join("bad.cfg"), bad).unwrap();
        let m = command()
            .try_get_matches_from(["terms", "import", "--from", "codespell", "bad.cfg"])
            .unwrap();
        assert!(run(&m, &dir, &mut Vec::new()).is_err(), "{bad}");
        assert_eq!(file(&dir), before, "{bad}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn cspell_yaml_configs_are_rejected_clearly() {
    let dir = scratch("cspell-yaml");
    std::fs::write(dir.join("cspell.yaml"), "words:\n  - alpha\n").unwrap();
    let m = command()
        .try_get_matches_from(["terms", "import", "--from", "cspell", "cspell.yaml"])
        .unwrap();
    let e = run(&m, &dir, &mut Vec::new()).unwrap_err().to_string();
    assert!(e.contains("cspell YAML configs are not supported"), "{e}");
    assert!(!dir.join(".slopvac/terms.toml").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn double_backtick_spans_hide_terms_that_contain_a_backtick() {
    let text = "a `` x`github `` b github\n";
    let ranges = markdown_code_ranges(text);
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0], 2..16);
    assert_eq!(&text[2..16], "`` x`github ``");
    let dir = scratch("double-tick");
    std::fs::write(dir.join("doc.md"), text).unwrap();
    let (_, out) = terms(&dir, &["check", "doc.md"]);
    assert_eq!(out, "doc.md:1:20: github -> GitHub\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn code_ranges_cover_fences_and_inline_spans() {
    let text = "a `b` c\n```\nd\n```\ne\n";
    let ranges = markdown_code_ranges(text);
    assert_eq!(ranges, [2..5, 8..17]);
    assert_eq!(&text[2..5], "`b`");
}

#[test]
fn importing_zero_words_into_a_new_file_leaves_a_loadable_file() {
    let dir = scratch("import-zero");
    std::fs::write(dir.join("accept.txt"), "# only a comment\n").unwrap();
    let (_, out) = terms(&dir, &["import", "--from", "vale", "accept.txt"]);
    assert!(out.starts_with("imported 0 terms"), "{out}");
    let loaded = slopvac_terms::TermsFile::load(&dir.join(".slopvac/terms.toml")).unwrap();
    assert_eq!(loaded.terms, []);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn add_with_an_invalid_kind_fails_and_leaves_the_document_unchanged() {
    let dir = scratch("add-bad-kind");
    terms(&dir, &["add", "Acme"]);
    let path = dir.join(".slopvac/terms.toml");
    let mut doc = slopvac_terms::TermsDoc::open(&path).unwrap();
    let before = doc.render();
    let entry = slopvac_terms::TermEntry {
        term: "Widget".to_owned(),
        variants: vec![],
        kind: Some("Proper Noun".to_owned()),
        ignore_case: false,
        case_sensitive: false,
    };
    let e = doc.add(&entry).unwrap_err().to_string();
    assert!(e.contains("kebab-case"), "{e}");
    assert_eq!(doc.render(), before);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn run_err(dir: &Path, cli_args: &[&str]) -> String {
    let mut argv = vec!["terms"];
    argv.extend_from_slice(cli_args);
    let m = command().try_get_matches_from(argv).unwrap();
    run(&m, dir, &mut Vec::new()).unwrap_err().to_string()
}

fn sparse(path: &Path, len: u64) {
    std::fs::File::create(path).unwrap().set_len(len).unwrap();
}

#[test]
fn suggest_refuses_a_document_one_byte_over_the_cap() {
    let dir = scratch("suggest-cap");
    sparse(&dir.join("big.md"), slopvac_fs::MAX_DOCUMENT_BYTES + 1);
    let e = run_err(&dir, &["suggest", "big.md"]);
    assert!(e.starts_with("[document-too-large] big.md "), "{e}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn import_refuses_a_word_list_one_byte_over_the_cap() {
    let dir = scratch("import-cap");
    sparse(
        &dir.join("accept.txt"),
        slopvac_terms::MAX_TERMS_FILE_BYTES + 1,
    );
    let e = run_err(&dir, &["import", "--from", "vale", "accept.txt"]);
    assert!(e.starts_with("accept.txt is larger "), "{e}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn errors_about_the_project_terms_file_carry_no_absolute_path() {
    let dir = scratch("labels");
    let root = dir.display().to_string();
    std::fs::create_dir_all(dir.join(".slopvac")).unwrap();
    sparse(
        &dir.join(".slopvac/terms.toml"),
        slopvac_terms::MAX_TERMS_FILE_BYTES + 1,
    );
    for args in [&["list"][..], &["add", "Acme"], &["remove", "Acme"]] {
        let e = run_err(&dir, args);
        assert!(e.contains(".slopvac/terms.toml"), "{e}");
        assert!(!e.contains(&root), "{e}");
    }
    std::fs::write(dir.join(".slopvac/terms.toml"), "not toml = = =").unwrap();
    let e = run_err(&dir, &["list"]);
    assert!(!e.contains(&root), "{e}");
    std::fs::remove_dir_all(&dir).unwrap();
}

fn assert_no_path(e: &str, root: &Path, what: &str) {
    assert!(
        !e.contains(&root.display().to_string()),
        "{what} leaked an absolute path: {e}"
    );
}

#[test]
fn input_read_errors_carry_no_absolute_path() {
    let dir = scratch("input-labels");
    // A directory where a file is expected makes the read fail with an OS error.
    std::fs::create_dir(dir.join("doc.md")).unwrap();
    let abs = dir.join("doc.md").display().to_string();
    for args in [
        vec!["check", "doc.md"],
        vec!["check", abs.as_str()],
        vec!["suggest", "doc.md"],
        vec!["import", "--from", "vale", "doc.md"],
        vec!["import", "--from", "vale", abs.as_str()],
    ] {
        let e = run_err(&dir, &args);
        assert_no_path(&e, &dir, &args.join(" "));
        assert!(e.contains("doc.md"), "{e}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn import_parse_errors_carry_no_absolute_path() {
    let dir = scratch("import-parse");
    std::fs::write(dir.join("words.yaml"), "words: []").unwrap();
    let abs = dir.join("words.yaml").display().to_string();
    let e = run_err(&dir, &["import", "--from", "cspell", abs.as_str()]);
    assert_no_path(&e, &dir, "import");
    assert!(e.contains("words.yaml"), "{e}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn save_errors_carry_no_absolute_path() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("save-labels");
    std::fs::write(dir.join("doc.md"), "Acme Acme and Zorp, Zorp\n").unwrap();
    std::fs::write(dir.join("accept.txt"), "Zorp\n").unwrap();
    let state = dir.join(".slopvac");
    std::fs::create_dir(&state).unwrap();
    terms(&dir, &["add", "Acme"]);
    // A read-only directory makes creating the temporary file fail.
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o555)).unwrap();
    let writable = std::fs::File::create(state.join("probe")).is_ok();
    if !writable {
        for args in [
            vec!["add", "Beta"],
            vec!["remove", "Acme"],
            vec!["suggest", "doc.md", "--accept", "Zorp"],
            vec!["import", "--from", "vale", "accept.txt"],
        ] {
            let e = run_err(&dir, &args);
            assert_no_path(&e, &dir, &args.join(" "));
            assert!(e.contains(".slopvac/terms.toml"), "{e}");
        }
    }
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn code_ranges_cover_fences_behind_block_quote_markers() {
    let text = "> ```\n> Zorblax\n> ```\nafter\n";
    let ranges = markdown_code_ranges(text);
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0], 2..text.len() - 7);
}

#[test]
fn a_quoted_fence_line_inside_a_fence_does_not_close_it_early() {
    let dir = scratch("quoted-fence-inside");
    std::fs::write(
        dir.join("doc.md"),
        "```text\n> ```\ngithub\n```\n\nWe use github.\n",
    )
    .unwrap();
    let (_, out) = terms(&dir, &["check", "doc.md"]);
    assert_eq!(out, "doc.md:6:8: github -> GitHub\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_unclosed_fence_in_a_block_quote_ends_with_the_quote() {
    let dir = scratch("quote-unclosed-fence");
    std::fs::write(dir.join("doc.md"), "> ```\n> github\n\nWe use github.\n").unwrap();
    let (_, out) = terms(&dir, &["check", "doc.md"]);
    assert_eq!(out, "doc.md:4:8: github -> GitHub\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn check_treats_indented_code_blocks_as_code() {
    let dir = scratch("indented-code");
    std::fs::write(
        dir.join("doc.md"),
        "Intro:\n\n    `github`\n    github\n\nWe use Github.\n",
    )
    .unwrap();
    let (code, out) = terms(&dir, &["check", "doc.md"]);
    assert_eq!((code, out.as_str()), (1, "doc.md:6:8: Github -> GitHub\n"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A multiline comment keeps its line breaks, so a parse error after it reports the original
/// line and column.
#[test]
fn cspell_error_after_a_multiline_comment_reports_the_original_position() {
    use slopvac_terms::import::{Source, parse};
    let text = "{\n  /* one\n     two\n     three */ \"words\": [\"a\"],\n  \"x\": ?\n}\n";
    let slopvac_terms::TermsError::Parse { at, .. } =
        parse("cspell.json", Source::Cspell, text).unwrap_err()
    else {
        panic!("expected a parse error");
    };
    // `?` is on line 5 at byte column 8 of the original text.
    assert_eq!(at, Some((5, 8)));
}

/// A comment of multibyte characters is blanked one byte at a time, so an error later on the
/// same line keeps its byte column.
#[test]
fn cspell_error_after_a_multibyte_comment_reports_the_original_column() {
    use slopvac_terms::import::{Source, parse};
    let text = "{\n  /* ééé */ \"x\": ?\n}\n";
    let slopvac_terms::TermsError::Parse { at, .. } =
        parse("cspell.json", Source::Cspell, text).unwrap_err()
    else {
        panic!("expected a parse error");
    };
    // `?` is on line 2 at byte column 21 of the original text.
    assert_eq!(at, Some((2, 21)));
}

#[test]
fn add_refuses_an_unknown_kind_and_lists_the_valid_ones() {
    let err = command()
        .try_get_matches_from(["terms", "add", "Acme", "--kind", "bogus"])
        .unwrap_err();
    assert_eq!(err.kind(), clap::error::ErrorKind::InvalidValue);
    assert_eq!(err.exit_code(), 2);
    let valid = err
        .context()
        .find_map(|(k, v)| match (k, v) {
            (clap::error::ContextKind::ValidValue, clap::error::ContextValue::Strings(s)) => {
                Some(s.clone())
            }
            _ => None,
        })
        .expect("the error lists the valid kinds");
    assert!(valid.contains(&"product".to_owned()), "{valid:?}");
    assert!(!valid.contains(&"bogus".to_owned()), "{valid:?}");
}

/// The kinds that `text` lists after `marker`, up to the full stop: `a, b and c`, or
/// `a, b or c`.
fn listed(text: &str, marker: &str) -> std::collections::BTreeSet<String> {
    let (_, rest) = text.split_once(marker).unwrap();
    let (list, _) = rest.split_once('.').unwrap();
    list.split(", ")
        .flat_map(|part| part.split(" and ").flat_map(|p| p.split(" or ")))
        .map(str::to_owned)
        .collect()
}

/// The values that `terms add --kind` accepts, from clap.
fn accepted_kinds() -> std::collections::BTreeSet<String> {
    let command = command();
    let add = command.find_subcommand("add").unwrap();
    let kind = add.get_arguments().find(|a| a.get_id() == "kind").unwrap();
    kind.get_possible_values()
        .iter()
        .map(|v| v.get_name().to_owned())
        .collect()
}

/// `--kind` accepts exactly the kinds that the terms schema names and the kinds the built-in
/// terms use: no built-in kind is refused, and no kind outside the two is offered.
#[test]
fn add_accepts_the_schema_kinds_and_every_built_in_kind() {
    let schema = include_str!("../../../schemas/v3/terms.schema.json");
    let mut expected = listed(schema, "Known values: ");
    assert!(expected.contains("proper-noun"), "{expected:?}");
    expected.extend(
        slopvac_terms::TermsFile::builtin()
            .terms
            .into_iter()
            .filter_map(|t| t.kind),
    );
    assert_eq!(accepted_kinds(), expected);
}

/// The `--kind` help lists the accepted kinds, so the reference names every one.
#[test]
fn the_kind_help_names_every_accepted_kind() {
    let command = command();
    let add = command.find_subcommand("add").unwrap();
    let kind = add.get_arguments().find(|a| a.get_id() == "kind").unwrap();
    let help = kind.get_help().unwrap().to_string();
    assert_eq!(listed(&help, "Kind of term: "), accepted_kinds());
}

/// A project in a fresh temporary directory whose terms file holds `text`, and the path of
/// that file. Hold the guard until the test ends: dropping it deletes the project.
fn terms_file(text: &str) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".slopvac")).unwrap();
    let path = tmp.path().join(".slopvac/terms.toml");
    std::fs::write(&path, text).unwrap();
    (tmp, path)
}

const V: &str = "schema_version = 3\n";

/// A terms file of `schema_version = 3` and then `text`.
fn versioned(text: &str) -> (tempfile::TempDir, PathBuf) {
    terms_file(&format!("{V}{text}"))
}

/// The terms file after its `schema_version = 3` line.
fn body(dir: &Path) -> String {
    file(dir).strip_prefix(V).unwrap().to_owned()
}

const HEAD: &str = "# Project terms.\nschema_version = 3\n\n# Add new terms below.\n";

/// Each add to an inline `terms` array writes the new entry on a line of its own, checked
/// straight after the add.
#[test]
fn each_add_to_an_empty_inline_array_puts_the_entry_on_its_own_line() {
    let (tmp, _) = terms_file(&format!("{HEAD}terms = []\n"));
    let dir = tmp.path();
    terms(dir, &["add", "Acme", "--kind", "product"]);
    assert_eq!(
        file(dir),
        format!("{HEAD}terms = [\n  {{ term = \"Acme\", kind = \"product\" }},\n]\n")
    );
    terms(dir, &["add", "dbt"]);
    assert_eq!(
        file(dir),
        format!(
            "{HEAD}terms = [\n  {{ term = \"Acme\", kind = \"product\" }},\n  \
             {{ term = \"dbt\", ignore_case = true }},\n]\n"
        )
    );
}

/// A one-line array is laid out one entry per line by an add.
#[test]
fn an_add_to_a_one_line_array_puts_each_entry_on_its_own_line() {
    let (tmp, _) = versioned("terms = [{ term = \"Acme\" }]\n");
    let dir = tmp.path();
    terms(dir, &["add", "Widget"]);
    assert_eq!(
        body(dir),
        "terms = [\n  { term = \"Acme\" },\n  { term = \"Widget\" },\n]\n"
    );
}

/// An array that is already one entry per line keeps its own indent, comments and trailing
/// white space: an add copies the indent of the last entry and a remove takes out one line.
#[test]
fn edits_to_a_multiline_array_leave_the_other_lines_alone() {
    let text = "terms = [\n    # Products.\n    { term = \"Acme\" },   \n    \
                { term = \"Beta\" },\n    { term = \"Gamma\" }\n]\n";
    let (tmp, _) = versioned(text);
    let dir = tmp.path();
    terms(dir, &["remove", "Beta"]);
    assert_eq!(
        body(dir),
        "terms = [\n    # Products.\n    { term = \"Acme\" },   \n    { term = \"Gamma\" }\n]\n"
    );
    terms(dir, &["add", "Widget"]);
    assert_eq!(
        body(dir),
        "terms = [\n    # Products.\n    { term = \"Acme\" },   \n    { term = \"Gamma\" },\n    \
         { term = \"Widget\" }\n]\n"
    );
}

/// One edit of an inline `terms` array and the array it must leave.
struct Layout {
    name: &'static str,
    seed: &'static str,
    edit: [&'static str; 2],
    after: &'static str,
    listed: &'static [&'static str],
}

/// The array layouts next to a comment that ends an entry's line. Each edit keeps that
/// comment on its own entry's line, keeps `]` on a line of its own, and leaves a file that
/// `terms list` loads again. `toml_edit` writes every line break as LF, so a CRLF file comes
/// back with LF line breaks, as it did before these layouts were kept.
const LAYOUTS: &[Layout] = &[
    Layout {
        name: "remove the last entry, no trailing comma",
        seed: "terms = [\n  { term = \"Acme\" }, # keep Acme\n  { term = \"Beta\" }\n]\n",
        edit: ["remove", "Beta"],
        after: "terms = [\n  { term = \"Acme\" }, # keep Acme\n]\n",
        listed: &["Acme"],
    },
    Layout {
        name: "remove the last entry, trailing comma",
        seed: "terms = [\n  { term = \"Acme\" }, # keep Acme\n  { term = \"Beta\" }, # Beta\n]\n",
        edit: ["remove", "Beta"],
        after: "terms = [\n  { term = \"Acme\" }, # keep Acme\n]\n",
        listed: &["Acme"],
    },
    Layout {
        name: "remove the last entry, no comment before it",
        seed: "terms = [\n  { term = \"Acme\" },\n  { term = \"Beta\" }\n]\n",
        edit: ["remove", "Beta"],
        after: "terms = [\n  { term = \"Acme\" }\n]\n",
        listed: &["Acme"],
    },
    Layout {
        name: "remove the last entry, blank lines around it",
        seed: "terms = [\n  { term = \"Acme\" }, # keep Acme\n\n  { term = \"Beta\" }\n\n]\n",
        edit: ["remove", "Beta"],
        after: "terms = [\n  { term = \"Acme\" }, # keep Acme\n\n]\n",
        listed: &["Acme"],
    },
    Layout {
        name: "remove a middle entry that has its own comment",
        seed: "terms = [\n  { term = \"Acme\" },\n  { term = \"Beta\" }, # Beta\n  \
               { term = \"Gamma\" }\n]\n",
        edit: ["remove", "Beta"],
        after: "terms = [\n  { term = \"Acme\" },\n  { term = \"Gamma\" }\n]\n",
        listed: &["Acme", "Gamma"],
    },
    Layout {
        name: "remove an entry that shares a line with the next",
        seed: "terms = [\n  { term = \"Acme\" }, # keep Acme\n  { term = \"Beta\" }, \
               { term = \"Gamma\" },\n]\n",
        edit: ["remove", "Beta"],
        after: "terms = [\n  { term = \"Acme\" }, # keep Acme\n { term = \"Gamma\" },\n]\n",
        listed: &["Acme", "Gamma"],
    },
    Layout {
        name: "remove the last entry, CRLF in, LF out",
        seed: "terms = [\r\n  { term = \"Acme\" }, # keep Acme\r\n  { term = \"Beta\" }\r\n]\r\n",
        edit: ["remove", "Beta"],
        after: "terms = [\n  { term = \"Acme\" }, # keep Acme\n]\n",
        listed: &["Acme"],
    },
    Layout {
        name: "remove a middle entry, CRLF in, LF out",
        seed: "terms = [\r\n  { term = \"Acme\" }, # keep Acme\r\n  { term = \"Beta\" },\r\n  \
               { term = \"Gamma\" }\r\n]\r\n",
        edit: ["remove", "Beta"],
        after: "terms = [\n  { term = \"Acme\" }, # keep Acme\n  { term = \"Gamma\" }\n]\n",
        listed: &["Acme", "Gamma"],
    },
    Layout {
        name: "add after a commented last entry, trailing comma",
        seed: "terms = [\n  { term = \"Acme\" }, # keep Acme\n]\n",
        edit: ["add", "Widget"],
        after: "terms = [\n  { term = \"Acme\" }, # keep Acme\n  { term = \"Widget\" },\n]\n",
        listed: &["Acme", "Widget"],
    },
    Layout {
        name: "add after a commented last entry, no trailing comma",
        seed: "terms = [\n  { term = \"Acme\" }, # a\n  { term = \"Beta\" } # b\n]\n",
        edit: ["add", "Widget"],
        after: "terms = [\n  { term = \"Acme\" }, # a\n  { term = \"Beta\" }, # b\n  \
                { term = \"Widget\" }\n]\n",
        listed: &["Acme", "Beta", "Widget"],
    },
    Layout {
        name: "add after a commented last entry, blank line before `]`",
        seed: "terms = [\n  { term = \"Acme\" }, # keep Acme\n\n]\n",
        edit: ["add", "Widget"],
        after: "terms = [\n  { term = \"Acme\" }, # keep Acme\n  { term = \"Widget\" },\n\n]\n",
        listed: &["Acme", "Widget"],
    },
    Layout {
        name: "add to a one-line array with a comment before `]`",
        seed: "terms = [{ term = \"Acme\" }, # keep Acme\n]\n",
        edit: ["add", "Widget"],
        after: "terms = [\n  { term = \"Acme\" }, # keep Acme\n  { term = \"Widget\" },\n]\n",
        listed: &["Acme", "Widget"],
    },
    Layout {
        name: "add after a commented last entry, CRLF in, LF out",
        seed: "terms = [\r\n  { term = \"Acme\" }, # keep Acme\r\n]\r\n",
        edit: ["add", "Widget"],
        after: "terms = [\n  { term = \"Acme\" }, # keep Acme\n  { term = \"Widget\" },\n]\n",
        listed: &["Acme", "Widget"],
    },
];

/// Each layout in [`LAYOUTS`] comes out of its edit as written there, and `terms list` reads
/// the saved file again.
#[test]
fn edits_next_to_a_comment_keep_the_comment_and_the_file_valid() {
    let mut wrong = Vec::new();
    for layout in LAYOUTS {
        let (tmp, _) = versioned(layout.seed);
        let dir = tmp.path();
        let m = command()
            .try_get_matches_from(["terms", layout.edit[0], layout.edit[1]])
            .unwrap();
        if let Err(e) = run(&m, dir, &mut Vec::new()) {
            wrong.push(format!("{}: the edit failed: {e}", layout.name));
            continue;
        }
        let saved = body(dir);
        if saved != layout.after {
            wrong.push(format!("{}: saved {saved:?}", layout.name));
            continue;
        }
        let (_, out) = terms(dir, &["list"]);
        let listed: Vec<&str> = out.lines().filter_map(|l| l.split('\t').next()).collect();
        if listed != layout.listed {
            wrong.push(format!("{}: listed {listed:?}", layout.name));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Removing every entry leaves `terms = []`.
#[test]
fn removing_every_entry_leaves_an_empty_array() {
    let text = format!("{HEAD}terms = [\n  {{ term = \"Acme\" }},\n  {{ term = \"Beta\" }},\n]\n");
    let (tmp, _) = terms_file(&text);
    let dir = tmp.path();
    terms(dir, &["remove", "Acme"]);
    assert_eq!(
        file(dir),
        format!("{HEAD}terms = [\n  {{ term = \"Beta\" }},\n]\n")
    );
    terms(dir, &["remove", "Beta"]);
    assert_eq!(file(dir), format!("{HEAD}terms = []\n"));
}

/// A comment after the last entry outlives that entry: it moves after the empty array.
#[test]
fn removing_the_last_entry_keeps_the_array_comment() {
    let (tmp, _) = versioned("terms = [{ term = \"Acme\" }, # keep this note\n]\n");
    let dir = tmp.path();
    terms(dir, &["remove", "Acme"]);
    assert_eq!(body(dir), "terms = [] # keep this note\n");
    let parsed: toml::Value = toml::from_str(&body(dir)).unwrap();
    assert_eq!(parsed["terms"].as_array().map(Vec::len), Some(0));
}

/// A file with no final newline ends with one after an add: the array is no longer the last
/// thing on its line.
#[test]
fn an_add_to_a_file_with_no_final_newline_ends_it_with_one() {
    let (tmp, _) = versioned("terms = []");
    let dir = tmp.path();
    terms(dir, &["add", "Acme"]);
    assert_eq!(body(dir), "terms = [\n  { term = \"Acme\" },\n]\n");
}

/// A duplicate add to an inline array is refused and changes nothing, in memory or on disk.
#[test]
fn a_duplicate_add_to_an_inline_array_changes_nothing() {
    let text = "terms = [\n  { term = \"Acme\" },\n]\n";
    let (tmp, path) = versioned(text);
    let dir = tmp.path();
    let mut doc = slopvac_terms::TermsDoc::open(&path).unwrap();
    let entry = slopvac_terms::TermEntry {
        term: "Acme".to_owned(),
        variants: vec![],
        kind: None,
        ignore_case: false,
        case_sensitive: false,
    };
    assert!(doc.add(&entry).is_err());
    assert_eq!(doc.render(), format!("{V}{text}"));
    let m = command()
        .try_get_matches_from(["terms", "add", "Acme"])
        .unwrap();
    assert!(run(&m, dir, &mut Vec::new()).is_err());
    assert_eq!(body(dir), text);
}

/// `terms suggest` with `budget` bytes for its inputs, the files named as given.
fn suggest_within(
    dir: &Path,
    budget: u64,
    cli_args: &[&str],
) -> Result<String, slopvac_terms::TermsError> {
    let mut argv = vec!["terms", "suggest"];
    argv.extend_from_slice(cli_args);
    let m = command().try_get_matches_from(argv).unwrap();
    let given = |path: &str| Ok(vec![slopvac_terms::cli::SuggestFile::given(dir, path)?]);
    let source = slopvac_terms::cli::SuggestSource::new(&given, budget);
    let mut buf = Vec::new();
    slopvac_terms::cli::run_expanding(&m, dir, &mut buf, &source)?;
    Ok(String::from_utf8(buf).unwrap())
}

/// The input budget bounds the bytes of all files together: files that fill it exactly are
/// read, and one byte more stops the run with a typed error before any term is written.
#[test]
fn suggest_reads_up_to_its_input_budget_and_refuses_one_byte_more() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let a = "Ask Zephyrix about Zephyrix.\n";
    let b = "Zephyrix and Quuxlabs. Quuxlabs.\n";
    std::fs::write(dir.join("a.md"), a).unwrap();
    std::fs::write(dir.join("b.md"), b).unwrap();
    let total = (a.len() + b.len()) as u64;
    let out = suggest_within(dir, total, &["a.md", "b.md"]).unwrap();
    let terms: Vec<&str> = out.lines().filter_map(|l| l.split('\t').next()).collect();
    assert_eq!(terms, ["Zephyrix", "Quuxlabs"]);
    let args = ["a.md", "b.md", "--accept", "Zephyrix"];
    let err = suggest_within(dir, total - 1, &args).unwrap_err();
    let slopvac_terms::TermsError::TooLarge { code, cap, .. } = err else {
        panic!("expected the budget error: {err:?}");
    };
    assert_eq!(code, slopvac_terms::inputs_too_large_code());
    assert_eq!(cap, total - 1);
    assert!(!dir.join(".slopvac/terms.toml").exists());
}

/// One file alone over the budget is the budget error too, not the document cap.
#[test]
fn suggest_refuses_one_file_over_its_input_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("a.md"), "Zephyrix and Zephyrix.\n").unwrap();
    let err = suggest_within(dir, 4, &["a.md"]).unwrap_err();
    let slopvac_terms::TermsError::TooLarge { code, .. } = err else {
        panic!("expected the budget error: {err:?}");
    };
    assert_eq!(code, slopvac_terms::inputs_too_large_code());
}

/// Review r1, P1: `terms check` reads a document from the path whose dictionary it took, with
/// the operand as its name. The dictionary lookup moves the link, as a sync could between the
/// lookup and the read, and the check still reads the file the lookup was given.
#[cfg(unix)]
#[test]
fn check_reads_the_file_whose_dictionary_it_took() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::write(dir.join("a.md"), "We ship zorblax.\n").unwrap();
    std::fs::write(dir.join("b.md"), "Plain words.\n").unwrap();
    let vocab = dir.join("vocab.toml");
    std::fs::write(
        &vocab,
        "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n",
    )
    .unwrap();
    let link = dir.join("alias.md");
    std::os::unix::fs::symlink("a.md", &link).unwrap();
    let asked = std::cell::RefCell::new(Vec::new());
    let moving = |path: &Path| {
        asked.borrow_mut().push(path.to_path_buf());
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("b.md", &link).unwrap();
        Ok((vec![vocab.clone()], true))
    };
    let given = |path: &str| Ok(vec![slopvac_terms::cli::SuggestFile::given(&dir, path)?]);
    let source =
        slopvac_terms::cli::SuggestSource::new(&given, slopvac_terms::cli::SUGGEST_INPUT_BYTES)
            .with_dictionary(&moving);
    let m = command()
        .try_get_matches_from(["terms", "check", "alias.md"])
        .unwrap();
    let mut buf = Vec::new();

    let code = slopvac_terms::cli::run_expanding(&m, &dir, &mut buf, &source).unwrap();

    let out = String::from_utf8(buf).unwrap();
    assert_eq!(asked.borrow().as_slice(), [dir.join("a.md")]);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("alias.md:1:"), "{out}");
}

/// `terms check` of `operand` in `dir`, with `dictionary` as the dictionary of each document.
fn check_with(
    dir: &Path,
    operand: &str,
    dictionary: slopvac_terms::cli::DictionaryOf<'_>,
) -> (Result<i32, slopvac_terms::TermsError>, String) {
    let given = |path: &str| Ok(vec![slopvac_terms::cli::SuggestFile::given(dir, path)?]);
    let source =
        slopvac_terms::cli::SuggestSource::new(&given, slopvac_terms::cli::SUGGEST_INPUT_BYTES)
            .with_dictionary(dictionary);
    let m = command()
        .try_get_matches_from(["terms", "check", operand])
        .unwrap();
    let mut buf = Vec::new();
    let result = slopvac_terms::cli::run_expanding(&m, dir, &mut buf, &source);
    (result, String::from_utf8(buf).unwrap())
}

/// Review r2, P1: `terms check` refuses a link whose target is missing, naming the link, before
/// it takes a dictionary. The dictionary lookup would create the target, as a sync could, and
/// that file would then be read under the dictionary of the link's own path.
#[cfg(unix)]
#[test]
fn check_refuses_a_link_to_a_missing_file_before_it_takes_a_dictionary() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::create_dir(dir.join("b")).unwrap();
    let vocab = dir.join("vocab.toml");
    std::fs::write(
        &vocab,
        "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n",
    )
    .unwrap();
    std::os::unix::fs::symlink("b/notes.md", dir.join("alias.md")).unwrap();
    let asked = std::cell::Cell::new(0);
    let creating = |_: &Path| {
        asked.set(asked.get() + 1);
        std::fs::write(dir.join("b/notes.md"), "We ship zorblax.\n").unwrap();
        Ok((vec![vocab.clone()], true))
    };

    let (result, out) = check_with(&dir, "alias.md", &creating);

    assert_eq!(asked.get(), 0, "{out}");
    let Err(slopvac_terms::TermsError::Io { path, .. }) = result else {
        panic!("expected a read error: {result:?} {out}");
    };
    assert_eq!(path, "alias.md");
    assert!(out.is_empty(), "{out}");
}

/// Review r2, P1: `terms check` reads the document at exactly the path whose dictionary it
/// took. The dictionary lookup turns a directory on that path into a link to another
/// directory, as a sync could, and the read is refused: the file the link leads to is not read.
#[cfg(unix)]
#[test]
fn check_refuses_a_document_whose_directory_becomes_a_link_after_its_dictionary() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::create_dir(dir.join("docs")).unwrap();
    std::fs::write(dir.join("docs/a.md"), "Plain words.\n").unwrap();
    std::fs::create_dir(dir.join("other")).unwrap();
    std::fs::write(dir.join("other/a.md"), "We ship zorblax.\n").unwrap();
    let vocab = dir.join("vocab.toml");
    std::fs::write(
        &vocab,
        "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n",
    )
    .unwrap();
    let asked = std::cell::RefCell::new(Vec::new());
    let swapping = |path: &Path| {
        asked.borrow_mut().push(path.to_path_buf());
        std::fs::rename(dir.join("docs"), dir.join("docs-old")).unwrap();
        std::os::unix::fs::symlink("other", dir.join("docs")).unwrap();
        Ok((vec![vocab.clone()], true))
    };

    let (result, out) = check_with(&dir, "docs/a.md", &swapping);

    assert_eq!(asked.borrow().as_slice(), [dir.join("docs/a.md")]);
    let Err(slopvac_terms::TermsError::Io { path, .. }) = result else {
        panic!("expected a read error: {result:?} {out}");
    };
    assert_eq!(path, "docs/a.md");
    assert!(out.is_empty(), "{out}");
}

/// Review r3, P2: `terms check` and `terms suggest` read and check each terms file once per run.
/// Two documents take the dictionaries `[shared.toml]` and `[shared.toml, extra.toml]`, and the
/// pattern check, which runs once for each read of a file, sees `shared.toml` once.
#[rstest::rstest]
#[case::check("check")]
#[case::suggest("suggest")]
fn a_terms_file_that_two_dictionaries_share_is_read_and_checked_once(#[case] sub: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::write(dir.join("a.md"), "Zephyrix and Zephyrix.\n").unwrap();
    std::fs::write(dir.join("b.md"), "Zephyrix and Zephyrix.\n").unwrap();
    let (shared, extra) = (dir.join("shared.toml"), dir.join("extra.toml"));
    std::fs::write(
        &shared,
        "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n",
    )
    .unwrap();
    std::fs::write(
        &extra,
        "schema_version = 3\n\n[[terms]]\nterm = \"Quarnix\"\n",
    )
    .unwrap();
    let dictionary = |path: &Path| {
        let mut files = vec![shared.clone()];
        if path.ends_with("b.md") {
            files.push(extra.clone());
        }
        Ok((files, true))
    };
    let checked = std::cell::RefCell::new(Vec::new());
    let patterns = |path: &Path, _: &str, _: &slopvac_terms::TermsFile| {
        checked.borrow_mut().push(path.to_path_buf());
        Ok(())
    };
    let given = |path: &str| Ok(vec![slopvac_terms::cli::SuggestFile::given(&dir, path)?]);
    let source =
        slopvac_terms::cli::SuggestSource::new(&given, slopvac_terms::cli::SUGGEST_INPUT_BYTES)
            .with_dictionary(&dictionary)
            .with_pattern_check(&patterns);
    let m = command()
        .try_get_matches_from(["terms", sub, "a.md", "b.md"])
        .unwrap();
    let mut buf = Vec::new();

    slopvac_terms::cli::run_expanding(&m, &dir, &mut buf, &source).unwrap();

    assert_eq!(checked.borrow().as_slice(), [shared, extra]);
}

/// A [`slopvac_terms::Save`] that writes only while the file holds the text the edit started
/// from, as the writer of the binary does.
struct Compared;

impl slopvac_terms::Save for Compared {
    fn save(
        &self,
        path: &Path,
        shown: &str,
        before: Option<&str>,
        text: &str,
    ) -> Result<(), slopvac_terms::TermsError> {
        if std::fs::read_to_string(path).ok().as_deref() != before {
            return Err(slopvac_terms::TermsError::Write {
                path: shown.to_owned(),
                problem: slopvac_terms::WriteProblem::Conflict,
            });
        }
        std::fs::write(path, text).unwrap();
        Ok(())
    }
}

/// Review r3, P2: `terms suggest --accept` edits the snapshot of its target that it checked. An
/// editor changes the target after the check, as one could before the edit opened it again, and
/// the save is refused as a conflict: the file keeps the editor's bytes.
#[test]
fn suggest_accept_refuses_a_target_that_changed_after_its_check() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::write(dir.join("a.md"), "Zephyrix and Zephyrix.\n").unwrap();
    let vocab = dir.join("vocab.toml");
    let checked = "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n";
    let edited = format!("{checked}\n[[patterns]]\npattern = 'unchecked'\n");
    std::fs::write(&vocab, checked).unwrap();
    let edits = std::cell::Cell::new(0);
    let patterns = |path: &Path, _: &str, _: &slopvac_terms::TermsFile| {
        if path == vocab && edits.replace(edits.get() + 1) == 0 {
            std::fs::write(&vocab, &edited).unwrap();
        }
        Ok(())
    };
    let given = |path: &str| Ok(vec![slopvac_terms::cli::SuggestFile::given(&dir, path)?]);
    let source =
        slopvac_terms::cli::SuggestSource::new(&given, slopvac_terms::cli::SUGGEST_INPUT_BYTES)
            .with_pattern_check(&patterns);
    let m = command()
        .try_get_matches_from([
            "terms",
            "suggest",
            "a.md",
            "--accept",
            "Zephyrix",
            "--files",
            "vocab.toml",
        ])
        .unwrap();
    let mut buf = Vec::new();

    let result = slopvac_terms::cli::run_in_project(
        &m,
        &dir,
        &slopvac_terms::cli::Project::in_dir(&dir),
        &Compared,
        &mut buf,
        &source,
    );

    assert!(
        matches!(
            result,
            Err(slopvac_terms::TermsError::Write {
                problem: slopvac_terms::WriteProblem::Conflict,
                ..
            })
        ),
        "{result:?}"
    );
    assert_eq!(edits.get(), 1);
    assert_eq!(std::fs::read_to_string(&vocab).unwrap(), edited);
    assert!(buf.is_empty(), "{}", String::from_utf8_lossy(&buf));
}

/// Review r4, P1: `terms add`, `remove` and `import` edit the snapshot of their target that
/// the pattern check passed. An editor replaces a valid target with one whose pattern does not
/// compile once the check has passed, and the change is refused: the file keeps the editor's
/// bytes and the change writes nothing.
#[rstest::rstest]
#[case::add(&["add", "Zephyr"])]
#[case::remove(&["remove", "Zorblax"])]
#[case::import(&["import", "--from", "vale", "accept.txt"])]
fn a_change_refuses_a_target_that_changed_after_its_check(#[case] args: &[&str]) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::write(dir.join("accept.txt"), "Zephyr\n").unwrap();
    let vocab = dir.join("vocab.toml");
    let checked = "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n";
    let edited = format!("{checked}\n[[patterns]]\npattern = 'ACME-('\n");
    std::fs::write(&vocab, checked).unwrap();
    let checks = std::cell::Cell::new(0);
    let patterns = |path: &Path, shown: &str, file: &slopvac_terms::TermsFile| {
        checks.set(checks.get() + 1);
        if file.patterns.iter().any(|p| p.pattern == "ACME-(") {
            return Err(slopvac_terms::TermsError::Entry {
                path: shown.to_owned(),
                message: "ACME-(".to_owned(),
                number: Some(1),
                problem: slopvac_terms::EntryProblem::PatternInvalid,
            });
        }
        if path == vocab {
            std::fs::write(&vocab, &edited).unwrap();
        }
        Ok(())
    };
    let given = |path: &str| Ok(vec![slopvac_terms::cli::SuggestFile::given(&dir, path)?]);
    let source =
        slopvac_terms::cli::SuggestSource::new(&given, slopvac_terms::cli::SUGGEST_INPUT_BYTES)
            .with_pattern_check(&patterns);
    let mut argv = vec!["terms"];
    argv.extend_from_slice(args);
    argv.extend_from_slice(&["--files", "vocab.toml"]);
    let m = command().try_get_matches_from(argv).unwrap();
    let mut buf = Vec::new();

    let result = slopvac_terms::cli::run_in_project(
        &m,
        &dir,
        &slopvac_terms::cli::Project::in_dir(&dir),
        &Compared,
        &mut buf,
        &source,
    );

    assert!(
        matches!(
            result,
            Err(slopvac_terms::TermsError::Write {
                problem: slopvac_terms::WriteProblem::Conflict,
                ..
            })
        ),
        "{result:?}"
    );
    assert_eq!(checks.get(), 1);
    assert_eq!(std::fs::read_to_string(&vocab).unwrap(), edited);
    assert!(buf.is_empty(), "{}", String::from_utf8_lossy(&buf));
}

/// A `--files` file that a read names must exist: `check` and `list` refuse a missing one as
/// `lint` refuses a listed terms file it cannot read, rather than reading no terms from it
/// (bead slopvac-8l4.23.177.132). A change creates the file, as `add` above shows.
#[test]
fn a_read_refuses_a_missing_files_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("e.md"), "Use Github.\n").unwrap();
    for args in [
        &["check", "--files", "nope.toml", "e.md"][..],
        &["list", "--files", "nope.toml"][..],
    ] {
        let mut argv = vec!["terms"];
        argv.extend_from_slice(args);
        let m = command().try_get_matches_from(argv).unwrap();
        let mut buf = Vec::new();
        let result = run(&m, dir.path(), &mut buf);
        assert!(
            matches!(result, Err(slopvac_terms::TermsError::Io { .. })),
            "{args:?}: {result:?}"
        );
        assert_eq!(String::from_utf8(buf).unwrap(), "", "{args:?}");
    }
}
