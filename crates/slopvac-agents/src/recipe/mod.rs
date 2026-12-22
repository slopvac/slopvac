//! Plugin recipes for `slopvac setup <plugin>:<harness>`: the path policy, the per-user
//! ownership journal, and plan, check, apply and remove on the root-bound write primitives
//! (hook wiring design, sections 6.2 to 6.5).

mod apply;
mod hook;
mod journal;
mod policy;

pub use apply::{Owner, Policy, Recipe, Report, Row};
