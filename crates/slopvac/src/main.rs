//! The `slopvac` binary.
#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "the binary owns stdout and stderr"
)]

fn main() -> std::process::ExitCode {
    // First thing, before arguments, environment or config: the plugin host starts this
    // executable as its launcher, and the launcher mode must run before anything else.
    slopvac_plugins::launch::intercept_for_users();
    // Under GitHub Actions a panic message is escaped for the job log like the rest of stderr.
    if slopvac_cli::workflow_stderr::enabled(&slopvac_cli::SystemEnv) {
        slopvac_cli::workflow_stderr::install_panic_hook();
    }
    install_contained_panic_hook();
    slopvac_cli::main_with(std::env::args_os(), &slopvac_cli::SystemEnv)
}

/// Print nothing for a panic that a parser entry point catches and reports as an error, and
/// pass every other panic to the hook that was installed before.
///
/// The libraries install no hook, so the fuzz harness still sees every parser panic.
fn install_contained_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if slopvac_parse::panic_is_contained()
            || frontmatter_spans::panic_is_contained()
            || slopvac_config::panic_is_contained()
            || slopvac_plugins::panic_is_contained()
            || slopvac_cli::explain_label_panic_is_contained()
        {
            return;
        }
        previous(info);
    }));
}
