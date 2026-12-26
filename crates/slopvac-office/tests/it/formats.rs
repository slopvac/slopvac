//! The format list: every format in `FORMATS` extracts from a minimal fixture, and every
//! other format declines with `unknown-format`.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use crate::fixture;

use fixture::docx::{Docx, p};
use fixture::odf::{self, Odf};
use fixture::pptx::{Pptx, sp};
use fixture::xlsx::{Xlsx, inline, row};
use slopvac_extract::{
    BinaryFormat, DeclineReason, Extractor, Failure, OriginKind, Outcome, ReadOutcome, Reply,
    validate,
};
use slopvac_office::{FORMATS, extract};

/// A minimal fixture of `format` with one segment of text, for a format this crate reads.
fn minimal(format: BinaryFormat) -> Vec<u8> {
    let main = format.main_content_type();
    match format {
        BinaryFormat::Docx | BinaryFormat::Docm | BinaryFormat::Dotx | BinaryFormat::Dotm => {
            Docx::new(&p("Text."))
                .main_type(main.expect("a main type"))
                .build()
        }
        BinaryFormat::Pptx
        | BinaryFormat::Pptm
        | BinaryFormat::Ppsx
        | BinaryFormat::Ppsm
        | BinaryFormat::Potx
        | BinaryFormat::Potm => Pptx::with_slide(&sp("5", "", &["Text."]))
            .main_type(main.expect("a main type"))
            .build(),
        BinaryFormat::Xlsx | BinaryFormat::Xlsm | BinaryFormat::Xltx | BinaryFormat::Xltm => {
            Xlsx::with_rows(&row(1, &inline("A1", "Text.")))
                .main_type(main.expect("a main type"))
                .build()
        }
        BinaryFormat::Odt => Odf::text(&odf::p("Text.")).build(),
        BinaryFormat::Odp => Odf::presentation(&format!(
            "<draw:page><draw:frame><draw:text-box>{}</draw:text-box></draw:frame></draw:page>",
            odf::p("Text.")
        ))
        .build(),
        BinaryFormat::Ods => Odf::spreadsheet(&odf::sheet(&odf::row(&odf::cell("Text.")))).build(),
        other => panic!("no minimal fixture for {other:?}"),
    }
}

#[test]
fn every_listed_format_extracts_and_every_other_format_declines() {
    for &format in BinaryFormat::ALL {
        if FORMATS.contains(&format) {
            let bytes = minimal(format);
            let reply = extract(format, &bytes);
            let Reply::Read(extraction) = reply.clone() else {
                panic!("{format:?}: expected a read result, got {reply:?}");
            };
            assert_eq!(extraction.outcome, ReadOutcome::Extracted, "{format:?}");
            let texts: Vec<&str> = extraction
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect();
            assert_eq!(texts, ["Text."], "{format:?}");
            for segment in &extraction.segments {
                assert_eq!(
                    segment.kind.as_deref(),
                    Some(OriginKind::Element.as_str()),
                    "{format:?}: {}",
                    segment.locator
                );
            }
            let outcome =
                validate(bytes.len() as u64, reply, Extractor::BuiltIn).expect("valid output");
            assert!(
                matches!(outcome, Outcome::Read(_)),
                "{format:?}: {outcome:?}"
            );
        } else {
            let bytes = Odf::text(&odf::p("Text.")).build();
            assert_eq!(
                extract(format, &bytes),
                Reply::Failed(Failure::Declined(DeclineReason::UnknownFormat)),
                "{format:?}"
            );
        }
    }
}

#[test]
fn the_list_names_the_office_and_opendocument_formats() {
    let ids: Vec<&str> = FORMATS.iter().map(|f| f.as_str()).collect();
    assert_eq!(
        ids,
        [
            "docx", "docm", "dotx", "dotm", "pptx", "pptm", "ppsx", "ppsm", "potx", "potm", "xlsx",
            "xlsm", "xltx", "xltm", "odt", "odp", "ods",
        ]
    );
}
