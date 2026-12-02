//! Bounded memory: a hostile input is refused before the allocation its header claims.
//!
//! A counting global allocator measures the bytes allocated while each refusal runs. The
//! total allocated bounds the peak from above, so each assertion bounds the peak. The cases
//! run one after another in a single test, because the allocator counts every thread.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

mod fixture;

use std::alloc::System;
use std::fmt::Write as _;

use cap::Cap;
use slopvac_office::{Budget, Limits, Package, ReadError, prescan};

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

/// The bytes allocated while `run` runs, and its result.
fn allocated_by<T>(run: impl FnOnce() -> T) -> (usize, T) {
    let before = ALLOCATOR.total_allocated();
    let out = run();
    (ALLOCATOR.total_allocated() - before, out)
}

#[test]
fn hostile_inputs_are_refused_within_a_small_allocation() {
    let limits = Limits::default();

    // TM-71: an end record that claims 1,000,000 entries. Opening it with the `zip` crate
    // alone would reserve a header record for each.
    let forged = fixture::zip64_claim(1_000_000, 1 << 30);
    let (bytes, result) = allocated_by(|| Package::open(&forged, &limits).map(|_| ()));
    assert_eq!(
        result,
        Err(ReadError::Budget {
            budget: Budget::ZipEntries,
            limit: 10_000
        })
    );
    assert!(bytes < 4 * 1024, "open allocated {bytes} bytes");

    // TM-71: one element with 1,000,000 attributes, about 8 MiB of markup. Refused at the
    // cap, and also scanned to its end with no cap: the pre-scan counts and never collects,
    // so its allocation does not grow with the number of attributes.
    let mut wide = String::from("<a");
    for i in 0..1_000_000 {
        write!(wide, " a{i}=\"\"").expect("write to a String");
    }
    wide.push_str("/>");
    let (bytes, result) = allocated_by(|| prescan(wide.as_bytes(), &limits));
    assert_eq!(
        result,
        Err(ReadError::Budget {
            budget: Budget::XmlAttributes,
            limit: 1024
        })
    );
    assert!(bytes < 64 * 1024, "the pre-scan allocated {bytes} bytes");
    let uncapped = Limits {
        xml_attributes: u32::MAX,
        ..limits
    };
    let (bytes, result) = allocated_by(|| prescan(wide.as_bytes(), &uncapped));
    assert_eq!(result, Ok(()));
    assert!(
        bytes < 64 * 1024,
        "the full pre-scan allocated {bytes} bytes"
    );

    // TM-71: 10,000 nested elements. The reader keeps the names of the open elements, so
    // the allocation grows with depth only up to the depth cap of 256.
    let deep = format!("{}{}", "<a>".repeat(10_000), "</a>".repeat(10_000));
    let (bytes, result) = allocated_by(|| prescan(deep.as_bytes(), &limits));
    assert_eq!(
        result,
        Err(ReadError::Budget {
            budget: Budget::XmlDepth,
            limit: 256
        })
    );
    assert!(bytes < 64 * 1024, "the pre-scan allocated {bytes} bytes");

    // A deflate bomb of 48 MiB of zeros, under the entry cap. The read stops at 100 times
    // the compressed size, far below what the entry declares.
    let bomb = fixture::zero_bomb("bomb.bin", 48 << 20);
    let mut package = Package::open(&bomb, &limits).expect("open");
    let (bytes, result) = allocated_by(|| package.read(b"bomb.bin").map(|_| ()));
    assert_eq!(
        result,
        Err(ReadError::Budget {
            budget: Budget::ZipRatio,
            limit: 100
        })
    );
    assert!(bytes < 16 << 20, "the read allocated {bytes} bytes");
}
