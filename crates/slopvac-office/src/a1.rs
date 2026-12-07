//! A1 cell references, which the xlsx and ods readers both put in their locators.

/// The last column of a sheet, `XFD`.
pub(crate) const MAX_COLUMN: u32 = 16_384;
/// The last row of a sheet.
pub(crate) const MAX_ROW: u32 = 1_048_576;

/// The A1 reference of `column` and `row`, when both are on the sheet.
pub(crate) fn a1(column: u32, row: u32) -> Option<String> {
    if !(1..=MAX_COLUMN).contains(&column) || !(1..=MAX_ROW).contains(&row) {
        return None;
    }
    let mut letters = Vec::new();
    let mut n = column;
    while n > 0 {
        let rest = (n - 1) % 26;
        letters.push(char::from(b'A' + u8::try_from(rest).ok()?));
        n = (n - 1) / 26;
    }
    letters.reverse();
    let mut out: String = letters.into_iter().collect();
    out.push_str(&row.to_string());
    Some(out)
}
