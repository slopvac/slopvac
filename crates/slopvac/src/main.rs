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
    // A panic message is redacted like the rest of stderr, in every mode, and escaped for the
    // job log under GitHub Actions. A panic that a parser entry point contains prints nothing.
    slopvac_cli::workflow_stderr::install_binary_panic_hooks(&slopvac_cli::SystemEnv);
    slopvac_cli::main_with(std::env::args_os(), &slopvac_cli::SystemEnv)
}
