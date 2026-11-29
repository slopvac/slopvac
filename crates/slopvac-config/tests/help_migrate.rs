//! The help line of a refused 2.x config has one source: the accessor gives the bytes that the
//! CLI printed on main.

#[test]
fn the_accessor_gives_the_text_that_main_printed() {
    assert_eq!(
        slopvac_config::help_migrate(),
        "run `slopvac migrate` to convert it"
    );
}
