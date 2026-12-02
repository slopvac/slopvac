//! Bounded memory: a hostile input is refused before the allocation its header claims.
//!
//! A counting global allocator measures the bytes allocated while each refusal runs. The
//! total allocated bounds the peak from above, so each assertion bounds the peak. The tests
//! run one at a time behind a lock, because the allocator counts every thread.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

mod fixture;

use std::alloc::System;
use std::fmt::Write as _;
use std::sync::{Mutex, MutexGuard, PoisonError};

use cap::Cap;
use slopvac_office::{Budget, Check, Limits, Package, ReadError, parse_xml};

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

/// Holds the tests of this binary to one at a time, because the allocator counts every
/// thread.
static SERIAL: Mutex<()> = Mutex::new(());

/// Wait for the other tests of this binary to finish.
fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The bytes allocated while `run` runs, and its result.
fn allocated_by<T>(run: impl FnOnce() -> T) -> (usize, T) {
    let before = ALLOCATOR.total_allocated();
    let out = run();
    (ALLOCATOR.total_allocated() - before, out)
}

/// One element whose content is a CDATA section of `len` `<` characters.
fn angle_bracket_cdata(len: usize) -> String {
    format!("<a><![CDATA[{}]]></a>", "<".repeat(len))
}

/// A part just under a small byte cap, all CDATA full of `<`, parses through the public
/// path without a reservation sized by its `<` count. A tree builder that reserves one node
/// per `<` would reserve tens of MiB here.
#[test]
fn cdata_full_of_angle_brackets_under_the_byte_cap_reserves_nothing_for_it() {
    let _serial = serial();
    let limits = Limits {
        xml_bytes: 1 << 20,
        ..Limits::default()
    };
    let part = angle_bracket_cdata((1 << 20) - 32);
    assert!(part.len() as u64 <= limits.xml_bytes);
    let (bytes, result) = allocated_by(|| parse_xml(part.as_bytes(), &limits).map(|_| ()));
    assert_eq!(result, Ok(()));
    assert!(bytes < 64 * 1024, "the parse allocated {bytes} bytes");
}

/// The same at a realistic size under the default limits: 8 MiB of `<` in CDATA. The
/// allocation stays below the size of the input, not the `<` count times a node size.
#[test]
fn eight_mib_of_angle_brackets_in_cdata_allocate_less_than_the_input() {
    let _serial = serial();
    let part = angle_bracket_cdata(8 << 20);
    let (bytes, result) =
        allocated_by(|| parse_xml(part.as_bytes(), &Limits::default()).map(|_| ()));
    assert_eq!(result, Ok(()));
    assert!(
        bytes < part.len() / 8,
        "the parse allocated {bytes} bytes for a part of {} bytes",
        part.len()
    );
}

/// TM-71 over a real central directory: 5,000 small entries under a cap of 100 entries, or
/// under a directory cap of 4 KiB. The refusal comes from the end record, before any
/// central header is read. Opening the same container without the preflight bound reads
/// every header: this crate's own checks and the `zip` crate each keep a record per entry,
/// several hundred KiB in all.
#[rstest::rstest]
#[case::entries(Limits { zip_entries: 100, ..Limits::default() }, Budget::ZipEntries, 100)]
#[case::directory(
    Limits { zip_directory_bytes: 4096, ..Limits::default() },
    Budget::ZipDirectory,
    4096
)]
fn a_real_directory_over_its_cap_is_refused_before_its_headers_are_read(
    #[case] limits: Limits,
    #[case] expected: Budget,
    #[case] limit: u64,
) {
    let _serial = serial();
    let items: Vec<fixture::Item> = (0..5_000)
        .map(|i| fixture::Item::stored(format!("part{i}.xml").as_bytes(), b"<a/>"))
        .collect();
    let bytes = fixture::build(&items);
    let (allocated, result) = allocated_by(|| Package::open(&bytes, &limits).map(|_| ()));
    assert!(allocated < 16 * 1024, "open allocated {allocated} bytes");
    assert_eq!(
        result,
        Err(ReadError::Budget {
            budget: expected,
            limit
        })
    );
}

/// C6: a ZIP64 end record over an empty directory, with an 8 MiB extensible data sector.
/// The `zip` crate copies the sector when it opens the archive, so the preflight refuses
/// any non-empty sector first. Office packages never use one.
#[test]
fn a_zip64_extensible_data_sector_is_refused_before_it_is_copied() {
    let _serial = serial();
    let bytes = fixture::zip64_claim_with_sector(0, 0, 8 << 20);
    let (allocated, result) =
        allocated_by(|| Package::open(&bytes, &Limits::default()).map(|_| ()));
    assert!(allocated < 64 * 1024, "open allocated {allocated} bytes");
    assert_eq!(
        result,
        Err(ReadError::Malformed {
            check: Check::ZipStructure
        })
    );
}

/// TM-71 and C6: the preflighted ZIP64 record is within budget, but its locator names
/// another disk. The `zip` crate rejects that record and falls back to an earlier end
/// record over a forged directory of 65,534 entries, reserving storage for all of them.
/// The preflight refuses the disagreement before the crate runs.
#[test]
fn a_locator_disk_mismatch_is_refused_before_a_fallback_directory_is_reserved() {
    let _serial = serial();
    let bytes = fixture::zip64_locator_fallback();
    let (allocated, result) =
        allocated_by(|| Package::open(&bytes, &Limits::default()).map(|_| ()));
    assert_eq!(
        result,
        Err(ReadError::Malformed {
            check: Check::ZipStructure
        })
    );
    assert!(allocated < 64 * 1024, "open allocated {allocated} bytes");
}

/// TM-71: one element with 1,000,000 attributes, about 8 MiB of markup. The first pass
/// counts the attributes and stores none, so the refusal at the cap allocates little.
#[test]
fn an_attribute_flood_is_refused_within_a_small_allocation() {
    let _serial = serial();
    let mut wide = String::from("<a");
    for i in 0..1_000_000 {
        write!(wide, " a{i}=\"\"").expect("write to a String");
    }
    wide.push_str("/>");
    let (bytes, result) =
        allocated_by(|| parse_xml(wide.as_bytes(), &Limits::default()).map(|_| ()));
    assert_eq!(
        result,
        Err(ReadError::Budget {
            budget: Budget::XmlAttributes,
            limit: 1024
        })
    );
    assert!(bytes < 64 * 1024, "the parse allocated {bytes} bytes");
}

/// TM-71: 10,000 nested elements. The open elements are kept, so the allocation grows with
/// depth only up to the depth cap of 256.
#[test]
fn deep_nesting_is_refused_within_a_small_allocation() {
    let _serial = serial();
    let deep = format!("{}{}", "<a>".repeat(10_000), "</a>".repeat(10_000));
    let (bytes, result) =
        allocated_by(|| parse_xml(deep.as_bytes(), &Limits::default()).map(|_| ()));
    assert_eq!(
        result,
        Err(ReadError::Budget {
            budget: Budget::XmlDepth,
            limit: 256
        })
    );
    assert!(bytes < 64 * 1024, "the parse allocated {bytes} bytes");
}

/// A deflate bomb of 48 MiB of zeros, under the entry cap. The read stops at 100 times the
/// compressed size, far below what the entry declares.
#[test]
fn a_deflate_bomb_is_refused_within_a_small_allocation() {
    let _serial = serial();
    let limits = Limits::default();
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
