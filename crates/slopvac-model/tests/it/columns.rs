//! `SourceIndex` counts a code-point or UTF-16 column from a checkpoint near the offset, not
//! from the line start. The column is the count of the text between the line start and the
//! offset all the same, on lines longer than the checkpoint stride and with multibyte text.

use proptest::prelude::*;
use slopvac_model::{BomMode, ColumnUnit, SourceIndex};

/// Text of up to 600 pieces, about 1,800 bytes: ASCII, two-, three- and four-byte characters
/// and rare line terminators of every kind, so lines cross the 1,024-byte stride and a
/// checkpoint can fall on a multibyte character.
fn text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        40 => Just("ab"),
        20 => Just("é"),
        20 => Just("中"),
        20 => Just("😀"),
        1 => Just("\n"),
        1 => Just("\r\n"),
        1 => Just("\r"),
    ];
    (any::<bool>(), prop::collection::vec(piece, 0..600)).prop_map(|(bom, pieces)| {
        format!("{}{}", if bom { "\u{feff}" } else { "" }, pieces.concat())
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(8))]

    #[test]
    fn a_column_is_the_count_of_the_text_before_it_on_its_line(text in text()) {
        for mode in [BomMode::Disk, BomMode::Buffer] {
            let index = SourceIndex::new(&text, mode);
            let first = if mode == BomMode::Disk && text.starts_with('\u{feff}') { 3 } else { 0 };
            // Every 13th character boundary, and the end, keeps a case fast.
            let offsets = text
                .char_indices()
                .map(|(i, _)| i)
                .filter(|&i| i >= first)
                .step_by(13)
                .chain([text.len()]);
            for offset in offsets {
                // An offset between CR and LF is not a position; every unit refuses it.
                let Ok(bytes) = index.line_col_in(offset, ColumnUnit::Utf8) else {
                    prop_assert!(index.line_col_in(offset, ColumnUnit::CodePoint).is_err());
                    prop_assert!(index.line_col_in(offset, ColumnUnit::Utf16).is_err());
                    continue;
                };
                let prefix = &text[offset - (bytes.column() - 1)..offset];
                let code_points = index.line_col_in(offset, ColumnUnit::CodePoint).unwrap();
                let utf16 = index.line_col_in(offset, ColumnUnit::Utf16).unwrap();
                prop_assert_eq!(code_points.line(), bytes.line());
                prop_assert_eq!(code_points.column(), prefix.chars().count() + 1);
                prop_assert_eq!(utf16.column(), prefix.encode_utf16().count() + 1);
            }
        }
    }
}

/// The code-point and UTF-16 columns of every character boundary of `text`, in both BOM
/// modes, equal the count of the line before the offset.
fn assert_columns(text: &str) {
    for mode in [BomMode::Disk, BomMode::Buffer] {
        let index = SourceIndex::new(text, mode);
        let offsets = text.char_indices().map(|(i, _)| i).chain([text.len()]);
        for offset in offsets {
            let Ok(bytes) = index.line_col_in(offset, ColumnUnit::Utf8) else {
                continue;
            };
            let prefix = &text[offset - (bytes.column() - 1)..offset];
            let code_points = index.line_col_in(offset, ColumnUnit::CodePoint);
            let utf16 = index.line_col_in(offset, ColumnUnit::Utf16);
            assert_eq!(
                code_points.map(|c| (c.line(), c.column())),
                Ok((bytes.line(), prefix.chars().count() + 1)),
                "code points at {offset}"
            );
            assert_eq!(
                utf16.map(|c| c.column()),
                Ok(prefix.encode_utf16().count() + 1),
                "UTF-16 at {offset}"
            );
        }
    }
}

/// Texts that put a checkpoint where each way of counting a column starts: inside a long
/// line, on the byte after a multibyte character, and before the start of a short line.
#[rstest::rstest]
#[case::ascii_line_across_checkpoints("a".repeat(3_000))]
#[case::three_byte_line_off_the_stride("\u{4e2d}".repeat(1_000))]
#[case::four_byte_line_after_a_bom(format!("\u{feff}{}", "\u{1f600}".repeat(700)))]
#[case::short_lines_past_checkpoints("x\n".repeat(1_500))]
#[case::short_crlf_lines_with_emoji("ab\u{1f600}\r\n".repeat(600))]
#[case::long_line_after_short_lines(format!("{}{}", "x\n".repeat(600), "\u{e9}".repeat(1_500)))]
fn a_column_crosses_checkpoints_the_same_as_it_counts_from_the_line_start(#[case] text: String) {
    assert_columns(&text);
}
