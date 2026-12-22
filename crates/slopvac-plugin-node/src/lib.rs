//! The Node-API addon of the TypeScript plugin SDK, `@slopvac/plugin`.
//!
//! It runs the `slopvac-plugin` driver, the same one the Rust SDK uses, and calls a
//! JavaScript dispatcher for each handler call. The driver's reader, writer and workers are
//! native threads, so a cancel or end of input is read and answered while a handler runs,
//! whether the handler is synchronous or returns a Promise. The package in
//! `packages/slopvac-plugin-ts` wraps the addon in the hook API; plugin code never calls the
//! addon directly.
//!
//! - `bridge` implements the driver's hook traits over one call into JavaScript and holds the
//!   JSON shapes that cross it. It has no `unsafe`.
//! - `ffi` holds every Node-API item, the only code that allows `unsafe` (docs/engineering.md,
//!   approved departures).
//! - `offsets` converts text spans between UTF-8 bytes and UTF-16 string indices.
//! - `stdio` takes the standard streams and ends the process.

mod bridge;
pub mod ffi;
mod offsets;
mod stdio;
