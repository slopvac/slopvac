//! Binary container documents, which the editor does not lint.

use slopvac_messages::{Catalog, render};
use slopvac_model::{KebabName, NonEmptyString, Notice, NoticeLevel, NoticeMessage};

use crate::messages::LspMessage;

/// Whether `path` names a binary container: a name that selects a listed binary format.
/// A plain `.png` is not one, because only its bytes say whether it holds a diagram source.
pub(crate) fn is_binary_host(path: &str) -> bool {
    slopvac_extract::is_binary_name(path)
}

/// The one notice for a binary container. The `-unchecked` suffix follows the other
/// notices that mark a document as not fully checked.
pub(crate) fn unchecked_notice() -> Option<Notice> {
    let code = KebabName::new(LspMessage::BinaryHostUnchecked.code()).ok()?;
    let message = NonEmptyString::new(render(&LspMessage::BinaryHostUnchecked)).ok()?;
    Some(Notice::from_catalog(
        NoticeLevel::Warning,
        NoticeMessage::new(code, message),
    ))
}
