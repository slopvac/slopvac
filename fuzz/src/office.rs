//! The limits of `slopvac-office` as the contract states them, and the checks that the
//! `office_extract` target and its unit tests share.
//!
//! Every number below is a literal from `docs/contract/threat-model.md` section 5.6 (the table
//! at lines 249 to 259) and `docs/design/0003-release-validation.md` part 3, not a constant
//! of `slopvac-office`. [`LIMITS`] is what the target passes to the extractor, and
//! [`default_limits_match`] fails when the crate's default differs from it, so lowering or
//! raising a default stops the target.

use slopvac_extract::{BinaryFormat, DeclineReason, Failure, Reply};
use slopvac_office::{Limits, ReadError};

/// The input file: 256 MiB (`input`), `threat-model.md:249`.
pub const INPUT_BYTES: u64 = 268_435_456;
/// ZIP entries: 10,000 (`zip-entries`), `threat-model.md:250`.
pub const ZIP_ENTRIES: u64 = 10_000;
/// The central directory: 16 MiB (`zip-directory`), `threat-model.md:251`.
pub const ZIP_DIRECTORY_BYTES: u64 = 16_777_216;
/// One entry: 64 MiB (`entry`), `threat-model.md:252`.
pub const ENTRY_BYTES: u64 = 67_108_864;
/// All entries of one container: 256 MiB (`container`), `threat-model.md:253`.
pub const CONTAINER_BYTES: u64 = 268_435_456;
/// The compression ratio: 100 to 1 (`zip-ratio`), `threat-model.md:254`.
pub const ZIP_RATIO: u64 = 100;
/// The grace size before the ratio applies: 100 KiB, `threat-model.md:254`.
pub const ZIP_RATIO_GRACE_BYTES: u64 = 102_400;
/// An XML part: 64 MiB (`xml-bytes`), `threat-model.md:258`.
pub const XML_BYTES: u64 = 67_108_864;
/// XML depth: 256 levels (`xml-depth`), `threat-model.md:259`.
pub const XML_DEPTH: u32 = 256;
/// Attributes on one element: 1,024 (`xml-attributes`), `threat-model.md:259`.
pub const XML_ATTRIBUTES: u32 = 1024;
/// Namespace declarations in one part: 1,024 (`xml-namespaces`), `threat-model.md:259`.
pub const XML_NAMESPACES: u32 = 1024;
/// XML nodes in one container: 1,000,000 (`xml-nodes`), `threat-model.md:257`.
pub const XML_NODES: u32 = 1_000_000;

/// The limits the target runs the extractors under: the contract values, with no deadline.
///
/// `deadline` stays `None` on purpose. The product stops a read at 30 seconds
/// (`crates/slopvac-office/src/extract.rs:76-91`), which is as long as the libFuzzer timeout
/// of 40 seconds less the grace that a hang needs to be seen. A hang is the libFuzzer timeout's
/// to find, and the deadline's refusal is exercised by the unit test
/// `a_read_past_the_deadline_is_a_deadline_budget_of_30000_ms`, which moves a clock.
pub const LIMITS: Limits = Limits {
    input_bytes: INPUT_BYTES,
    zip_entries: ZIP_ENTRIES,
    zip_directory_bytes: ZIP_DIRECTORY_BYTES,
    entry_bytes: ENTRY_BYTES,
    container_bytes: CONTAINER_BYTES,
    zip_ratio: ZIP_RATIO,
    zip_ratio_grace_bytes: ZIP_RATIO_GRACE_BYTES,
    xml_bytes: XML_BYTES,
    xml_depth: XML_DEPTH,
    xml_attributes: XML_ATTRIBUTES,
    xml_namespaces: XML_NAMESPACES,
    xml_nodes: XML_NODES,
    deadline: None,
};

/// Every budget name that a read can refuse with, and the limit it names. The reader budgets
/// are the rows above; the output budgets are `docs/contract/plugin-protocol.md:316-319`.
pub const BUDGETS: &[(&str, u64)] = &[
    ("input", INPUT_BYTES),
    ("zip-entries", ZIP_ENTRIES),
    ("zip-directory", ZIP_DIRECTORY_BYTES),
    ("entry", ENTRY_BYTES),
    ("container", CONTAINER_BYTES),
    ("zip-ratio", ZIP_RATIO),
    ("xml-bytes", XML_BYTES),
    ("xml-attributes", XML_ATTRIBUTES as u64),
    ("xml-namespaces", XML_NAMESPACES as u64),
    ("xml-depth", XML_DEPTH as u64),
    ("xml-nodes", XML_NODES as u64),
    ("segments", 1_000_000),
    ("part", 1024),
    ("locator", 1024),
    ("locator", 3072),
    ("text", 33_554_432),
];

/// The formats `slopvac-office` reads: `docs/contract/plugin-protocol.md` section 5.5.1 lists
/// the Office Open XML and `OpenDocument` ids. Any other format must be declined.
pub const READ_FORMATS: &[BinaryFormat] = &[
    BinaryFormat::Docx,
    BinaryFormat::Docm,
    BinaryFormat::Dotx,
    BinaryFormat::Dotm,
    BinaryFormat::Pptx,
    BinaryFormat::Pptm,
    BinaryFormat::Ppsx,
    BinaryFormat::Ppsm,
    BinaryFormat::Potx,
    BinaryFormat::Potm,
    BinaryFormat::Xlsx,
    BinaryFormat::Xlsm,
    BinaryFormat::Xltx,
    BinaryFormat::Xltm,
    BinaryFormat::Odt,
    BinaryFormat::Odp,
    BinaryFormat::Ods,
];

/// Whether the crate's default limits are the contract values.
#[must_use]
pub fn default_limits_match() -> bool {
    Limits::default() == LIMITS
}

/// Whether a budget refusal names a budget and a limit that the contract lists.
#[must_use]
pub fn is_listed_budget(name: &str, limit: u64) -> bool {
    BUDGETS.contains(&(name, limit))
}

/// The refusal of a failed reply, as a budget name and limit.
#[must_use]
pub fn budget_of(failure: &Failure) -> Option<(String, u64)> {
    match failure {
        Failure::Budget { budget, limit } => Some((budget.as_str().to_owned(), *limit)),
        _ => None,
    }
}

/// Whether `failure` is the decline of an unknown format.
#[must_use]
pub fn is_unknown_format(reply: &Reply) -> bool {
    matches!(
        reply,
        Reply::Failed(Failure::Declined(DeclineReason::UnknownFormat))
    )
}

/// Whether a reader error names a contract budget or a structural check that an XML part can
/// fail: the XML budgets, `xml-syntax` and `xml-dtd`.
#[must_use]
pub fn is_xml_refusal(error: &ReadError) -> bool {
    match error {
        ReadError::Budget { budget, limit } => {
            [
                "xml-bytes",
                "xml-attributes",
                "xml-namespaces",
                "xml-depth",
                "xml-nodes",
            ]
            .contains(&budget.name())
                && is_listed_budget(budget.name(), *limit)
        }
        ReadError::Malformed { check } => ["xml-syntax", "xml-dtd"].contains(&check.name()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use slopvac_extract::{
        BinaryFormat, BudgetName, Clock, DEADLINE_BUDGET, Deadline, EXTRACT_DEADLINE, Extractor,
        Outcome, validate,
    };
    use slopvac_office::{extract_until, extract_with, parse_xml};
    use zip::CompressionMethod::{Deflated, Stored};

    use super::*;
    use crate::zipwrite::{end_record, library_zip};

    fn refusal(reply: &Reply) -> Option<(String, u64)> {
        match reply {
            Reply::Failed(failure) => budget_of(failure),
            _ => None,
        }
    }

    #[test]
    fn the_crate_defaults_are_the_contract_values() {
        assert!(default_limits_match(), "{:?}", Limits::default());
    }

    #[test]
    fn the_listed_formats_are_all_and_only_the_ones_the_crate_reads() {
        for format in BinaryFormat::ALL {
            let reply = extract_with(*format, b"not a zip", &LIMITS);
            let declined = is_unknown_format(&reply);
            assert_eq!(declined, !READ_FORMATS.contains(format), "{format:?}");
        }
    }

    #[test]
    fn a_container_that_declares_10001_entries_is_a_zip_entries_budget() {
        let reply = extract_with(BinaryFormat::Docx, &end_record(10_001, 22), &LIMITS);
        assert_eq!(refusal(&reply), Some(("zip-entries".to_owned(), 10_000)));
        // At the cap the record passes the count check and fails on what it declares instead.
        let reply = extract_with(BinaryFormat::Docx, &end_record(10_000, 22), &LIMITS);
        assert_ne!(refusal(&reply), Some(("zip-entries".to_owned(), 10_000)));
    }

    #[test]
    fn a_central_directory_over_16_mib_is_a_zip_directory_budget() {
        let reply = extract_with(BinaryFormat::Docx, &end_record(1, 16_777_217), &LIMITS);
        assert_eq!(
            refusal(&reply),
            Some(("zip-directory".to_owned(), 16_777_216))
        );
    }

    // 256 MiB of zero bytes is calloc'd and never touched: the size check runs first.
    #[test]
    fn an_input_one_byte_over_256_mib_is_an_input_budget() {
        let bytes = vec![0_u8; 268_435_457];
        let reply = extract_with(BinaryFormat::Docx, &bytes, &LIMITS);
        assert_eq!(refusal(&reply), Some(("input".to_owned(), 268_435_456)));
        let at_cap = &bytes[..268_435_456];
        let reply = extract_with(BinaryFormat::Docx, at_cap, &LIMITS);
        assert_ne!(refusal(&reply), Some(("input".to_owned(), 268_435_456)));
    }

    fn nested(depth: usize) -> Vec<u8> {
        let mut xml = "<a>".repeat(depth).into_bytes();
        xml.extend("</a>".repeat(depth).bytes());
        xml
    }

    #[test]
    fn xml_nested_257_deep_is_an_xml_depth_budget_and_256_is_read() {
        let over = nested(257);
        let Err(error) = parse_xml(&over, &LIMITS) else {
            panic!("257 levels were read");
        };
        assert_eq!(
            (error.budget_name(), error.limit()),
            (Some("xml-depth"), Some(256))
        );
        assert!(parse_xml(&nested(256), &LIMITS).is_ok());
    }

    #[test]
    fn a_million_and_one_nodes_are_an_xml_nodes_budget() {
        // One root with N empty children: N + 1 elements.
        let tree = |children: usize| {
            let mut xml = b"<r>".to_vec();
            for _ in 0..children {
                xml.extend_from_slice(b"<c/>");
            }
            xml.extend_from_slice(b"</r>");
            xml
        };
        let over = tree(1_000_000);
        let Err(error) = parse_xml(&over, &LIMITS) else {
            panic!("1,000,001 nodes were read");
        };
        assert_eq!(
            (error.budget_name(), error.limit()),
            (Some("xml-nodes"), Some(1_000_000))
        );
        assert!(parse_xml(&tree(999_998), &LIMITS).is_ok());
    }

    fn ratio_refusal() -> Reply {
        Reply::Failed(Failure::Budget {
            budget: BudgetName::parse("zip-ratio"),
            limit: 100,
        })
    }

    // `docs/contract/threat-model.md:254`: 100 to 1 at most, after a grace of 100 KiB. The
    // archives are written by the `zip` crate, so they are valid: the refusal is the ratio and
    // nothing else, and the reply is the whole refusal, never a success.
    #[test]
    fn an_entry_over_100_to_1_past_the_grace_is_exactly_a_ratio_budget() {
        let zeros = vec![0_u8; 1_048_576];
        let bomb = library_zip(&[("[Content_Types].xml", &zeros)], Deflated);
        assert!(bomb.len() < 10_000, "{} bytes", bomb.len());
        let reply = extract_with(BinaryFormat::Docx, &bomb, &LIMITS);
        assert_eq!(reply, ratio_refusal());
        // The same entry stored has a ratio of 1 and is not refused by the ratio.
        let stored = library_zip(&[("[Content_Types].xml", &zeros)], Stored);
        assert_ne!(
            extract_with(BinaryFormat::Docx, &stored, &LIMITS),
            ratio_refusal()
        );
        // Under the grace the same stream is not a ratio breach, whatever its ratio: 100 KiB
        // of zeros.
        let small = library_zip(&[("[Content_Types].xml", &zeros[..102_400])], Deflated);
        let reply = extract_with(BinaryFormat::Docx, &small, &LIMITS);
        assert_ne!(reply, ratio_refusal());
        // One byte past the grace, the ratio applies.
        let past = library_zip(&[("[Content_Types].xml", &zeros[..102_401])], Deflated);
        assert_eq!(
            extract_with(BinaryFormat::Docx, &past, &LIMITS),
            ratio_refusal()
        );
    }

    fn docx_parts() -> Vec<(&'static str, &'static [u8])> {
        let types: &[u8] = br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
        let rels: &[u8] = br#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
        let document: &[u8] = br#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Hello there.</w:t></w:r></w:p></w:body></w:document>"#;
        vec![
            ("[Content_Types].xml", types),
            ("_rels/.rels", rels),
            ("word/document.xml", document),
        ]
    }

    #[test]
    fn a_valid_container_reaches_the_extractor_past_every_container_check() {
        for method in [Stored, Deflated] {
            let zip = library_zip(&docx_parts(), method);
            let reply = extract_with(BinaryFormat::Docx, &zip, &LIMITS);
            let Ok(Outcome::Read(valid)) =
                validate(zip.len() as u64, reply.clone(), Extractor::BuiltIn)
            else {
                panic!("not read: {reply:?}");
            };
            assert_eq!(valid.segments().len(), 1);
            assert_eq!(valid.segments()[0].text(), "Hello there.");
        }
    }

    /// A clock that the test moves: the time since `base`, in nanoseconds.
    #[derive(Debug)]
    struct MovedClock {
        base: Instant,
        moved: AtomicU64,
    }

    impl Clock for MovedClock {
        fn now(&self) -> Instant {
            self.base + Duration::from_nanos(self.moved.load(Ordering::SeqCst))
        }
    }

    // `crates/slopvac-office/src/extract.rs:76-91` and `slopvac-extract/src/deadline.rs`: a
    // read stops with the `deadline` budget, in milliseconds, once the deadline has passed.
    // The target sets no deadline (a 30-second clock does not fit a fuzz run), so this test
    // is the gate for it: `extract_until` takes a deadline on a clock that the test moves.
    #[test]
    fn a_read_past_the_deadline_is_a_deadline_budget_of_30000_ms() {
        assert_eq!(EXTRACT_DEADLINE, Duration::from_secs(30));
        assert_eq!(DEADLINE_BUDGET, "deadline");
        let clock: &'static MovedClock = Box::leak(Box::new(MovedClock {
            base: Instant::now(),
            moved: AtomicU64::new(0),
        }));
        let zip = library_zip(&docx_parts(), Stored);
        let deadline = Deadline::start(clock, Duration::from_secs(30));
        let refused = Reply::Failed(Failure::Budget {
            budget: BudgetName::parse("deadline"),
            limit: 30_000,
        });
        // Before the deadline the document is read.
        let reply = extract_until(BinaryFormat::Docx, &zip, deadline);
        assert!(matches!(reply, Reply::Read(_)), "{reply:?}");
        // One nanosecond short of 30 seconds: still read.
        clock.moved.store(29_999_999_999, Ordering::SeqCst);
        let reply = extract_until(BinaryFormat::Docx, &zip, deadline);
        assert!(matches!(reply, Reply::Read(_)), "{reply:?}");
        // At 30 seconds the read is refused, with the deadline's own budget and limit.
        clock.moved.store(30_000_000_000, Ordering::SeqCst);
        assert_eq!(extract_until(BinaryFormat::Docx, &zip, deadline), refused);
        clock.moved.store(3_600_000_000_000, Ordering::SeqCst);
        assert_eq!(extract_until(BinaryFormat::Docx, &zip, deadline), refused);
        // The refusal is a reply that `validate` accepts as a failure.
        assert!(validate(0, refused, Extractor::BuiltIn).is_ok());
    }
}
