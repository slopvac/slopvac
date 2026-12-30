//! Bounded memory: a hostile input is refused before the allocation its header claims.
//!
//! A counting global allocator measures the bytes allocated while each refusal runs. The
//! total allocated bounds the peak from above, so each assertion bounds the peak. The tests
//! run one at a time behind a lock, because the allocator counts every thread.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use crate::fixture;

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
fn nightly_eight_mib_of_angle_brackets_in_cdata_allocate_less_than_the_input() {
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

/// C6: a start tag one level past the depth cap with a 4 MiB name. The tokenizer keeps a
/// copy of each open element's name, so the depth guard runs before the tag is read.
#[test]
fn a_start_tag_past_the_depth_cap_is_refused_before_its_name_is_copied() {
    let _serial = serial();
    let limits = Limits {
        xml_depth: 2,
        ..Limits::default()
    };
    let deep = format!("<a><b><{}>", "c".repeat(4 << 20));
    let (bytes, result) = allocated_by(|| parse_xml(deep.as_bytes(), &limits).map(|_| ()));
    assert_eq!(
        result,
        Err(ReadError::Budget {
            budget: Budget::XmlDepth,
            limit: 2
        })
    );
    assert!(bytes < 64 * 1024, "the parse allocated {bytes} bytes");
}

/// C6: the same 4 MiB start tag when the node budget is spent. The element is charged
/// before the tag is read.
#[test]
fn a_start_tag_past_the_node_cap_is_refused_before_its_name_is_copied() {
    let _serial = serial();
    let limits = Limits {
        xml_nodes: 2,
        ..Limits::default()
    };
    let deep = format!("<a><b><{}>", "c".repeat(4 << 20));
    let (bytes, result) = allocated_by(|| parse_xml(deep.as_bytes(), &limits).map(|_| ()));
    assert_eq!(
        result,
        Err(ReadError::Budget {
            budget: Budget::XmlNodes,
            limit: 2
        })
    );
    assert!(bytes < 64 * 1024, "the parse allocated {bytes} bytes");
}

/// C6: an attribute whose 5 MiB value has a reference in every 5 bytes, when the node
/// budget is spent on its element. The attribute is charged before its value is
/// normalized into a new string.
#[test]
fn an_attribute_past_the_node_cap_is_refused_before_its_value_is_normalized() {
    let _serial = serial();
    let limits = Limits {
        xml_nodes: 1,
        ..Limits::default()
    };
    let wide = format!("<a v=\"{}\"/>", "&amp;".repeat(1 << 20));
    let (bytes, result) = allocated_by(|| parse_xml(wide.as_bytes(), &limits).map(|_| ()));
    assert_eq!(
        result,
        Err(ReadError::Budget {
            budget: Budget::XmlNodes,
            limit: 1
        })
    );
    assert!(bytes < 64 * 1024, "the parse allocated {bytes} bytes");
}

/// C6: a text run of 1 MiB of carriage return and line feed pairs, when the node budget is
/// spent on its element. The run is charged before its line ends are normalized into a new
/// string.
#[test]
fn a_text_run_past_the_node_cap_is_refused_before_its_line_ends_are_normalized() {
    let _serial = serial();
    let limits = Limits {
        xml_nodes: 1,
        ..Limits::default()
    };
    let part = format!("<a>x{}</a>", "\r\n".repeat(1 << 19));
    let (bytes, result) = allocated_by(|| parse_xml(part.as_bytes(), &limits).map(|_| ()));
    assert_eq!(
        result,
        Err(ReadError::Budget {
            budget: Budget::XmlNodes,
            limit: 1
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

/// C6: 2,000 unread entries share one `Default` content type of 32 KiB. Copying the type
/// into each entry's report would allocate 64 MiB, which no output budget counts. A media
/// type past its bound is left out of the report, and each entry is charged before it is
/// built, so the read allocates far less.
#[test]
fn unread_entries_sharing_a_long_default_type_do_not_copy_it_each() {
    let _serial = serial();
    let long = format!("application/{}", "x".repeat(32 * 1024));
    let mut pptx = fixture::pptx::Pptx::with_slide(&fixture::pptx::sp("5", "", &["Text."]))
        .raw_type(&format!(
            r#"<Default Extension="bin" ContentType="{long}"/>"#
        ))
        .stored();
    for i in 0..2_000 {
        pptx = pptx.entry(&format!("ppt/e/{i}.bin"), None, b"x");
    }
    let bytes = pptx.build();
    let (allocated, reply) =
        allocated_by(|| slopvac_office::extract(slopvac_extract::BinaryFormat::Pptx, &bytes));
    assert!(
        allocated < 8 << 20,
        "the read allocated {allocated} bytes for a package of {} bytes",
        bytes.len()
    );
    let unsupported = match &reply {
        slopvac_extract::Reply::Read(extraction) => extraction.unsupported.as_slice(),
        _ => &[],
    };
    assert_eq!(unsupported.len(), 2_000);
    assert!(unsupported.iter().all(|u| u.media_type.is_none()));
}

/// Relationships of a type the reader does not read cost no resolved part names. Each of
/// 20,000 such relationships of a main part deep in the package names a sibling: resolving
/// them all would copy the 900-character directory 20,000 times, 18 MB, for a relationships
/// part of about 1 MB.
#[test]
fn nightly_relationships_the_reader_ignores_are_not_resolved() {
    let _serial = serial();
    let mut docx = fixture::docx::Docx::new(&fixture::docx::p("Body."))
        .main_part(&format!("word/{}/document.xml", "d".repeat(900)))
        .stored();
    for _ in 0..20_000 {
        docx = docx.rel("urn:x", "a", false);
    }
    let bytes = docx.build();
    let (allocated, reply) =
        allocated_by(|| slopvac_office::extract(slopvac_extract::BinaryFormat::Docx, &bytes));
    assert!(
        matches!(reply, slopvac_extract::Reply::Read(_)),
        "{reply:?}"
    );
    assert!(
        allocated < 12 << 20,
        "the read allocated {allocated} bytes for a package of {} bytes",
        bytes.len()
    );
}

/// C5 and TM-70: two cells that refer to one shared string of 20 MiB would extract 40 MiB,
/// over the text cap of 32 MiB. Before it builds the second copy, the reader compares its
/// length with the room left under the cap, so the refused read allocates at most 4 MiB more
/// than the accepted read of one such cell: far less than the 20 MiB of the refused copy.
#[test]
fn nightly_a_shared_string_expansion_is_refused_before_its_copy_is_allocated() {
    use fixture::xlsx::{Xlsx, row, shared};
    use slopvac_extract::{BinaryFormat, BudgetName, Failure, Reply};
    let _serial = serial();
    let big = "a".repeat(20 << 20);
    let book = |cells: u32| {
        let rows: String = (1..=cells)
            .map(|n| row(n, &shared(&format!("A{n}"), 0)))
            .collect();
        Xlsx::with_rows(&rows).strings(&[&big]).stored().build()
    };
    let (one, two) = (book(1), book(2));
    let (fits, reply) = allocated_by(|| slopvac_office::extract(BinaryFormat::Xlsx, &one));
    assert!(matches!(reply, Reply::Read(_)), "{reply:?}");
    drop(reply);
    let (refused, reply) = allocated_by(|| slopvac_office::extract(BinaryFormat::Xlsx, &two));
    assert!(
        matches!(
            reply,
            Reply::Failed(Failure::Budget {
                budget: BudgetName::Text,
                limit: 33_554_432
            })
        ),
        "{reply:?}"
    );
    assert!(
        refused < fits + (4 << 20),
        "the refused read allocated {refused} bytes, the accepted one {fits}"
    );
}
