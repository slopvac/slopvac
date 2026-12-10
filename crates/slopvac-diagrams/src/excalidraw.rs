//! Excalidraw extraction from the `.excalidraw` JSON scene and from a `.excalidraw.png`.
//!
//! Text elements become fragments. A text bound to an arrow is an edge label, a
//! text bound to another shape is a node label, and a free text is a text box.
//! Frame names are groups. Deleted elements are skipped. An entry that is not an object, or a
//! live text element without a string `text`, makes the scene malformed. The fragments of the
//! elements before it are kept.
//!
//! A `.excalidraw.png` goes through the PNG chunk walker first (`png.rs`), which finds the
//! `tEXt` chunk `application/vnd.excalidraw+json`. Its Latin-1 text is a JSON wrapper:
//! `encoding` must be `bstring`, each character of the string `encoded` is one byte, those
//! bytes are a zlib stream when `compressed` is true, and the bytes they give are the UTF-8
//! scene. A missing `compressed` reads as false. A text with no `encoded` member is the
//! legacy export, a bare scene, read only when its `type` is `excalidraw`. The scene is
//! read as a `.excalidraw` file is, but every fragment reports the span of the whole chunk
//! data and carries its text, so it is not fixable.
//!
//! A valid PNG with no Excalidraw chunk, or with the source of another format, is
//! [`ExtractionStatus::NoSource`]. A PNG that breaks its format, or a wrapper that does not
//! decode, is [`ExtractionStatus::Malformed`]. The zlib stream inflates against the 32 MiB
//! `png-inflated` cap, and a breach is [`ExtractionStatus::BudgetExhausted`].

use std::collections::HashMap;

use crate::json::{Json, parse};
use crate::messages::DiagramPhrase;
use crate::png::{self, DecodeError};
use crate::sink::{MAX_INFLATED, Origin, Sink, clip};
use crate::{Extraction, ExtractionStatus, Format, Fragment, Role};

pub(crate) fn extract(src: &str, base: usize) -> Extraction {
    extract_at(src, &Origin::Direct(base))
}

fn extract_at(src: &str, origin: &Origin) -> Extraction {
    match parse(src) {
        Some(root) => scene(src, &root, origin),
        None => Extraction::failed(ExtractionStatus::Malformed("invalid JSON")),
    }
}

pub(crate) fn extract_png(bytes: &[u8], base: usize) -> Extraction {
    let source = match png::walk(bytes) {
        Ok(Some(source)) if source.format == Format::ExcalidrawPng => source,
        Ok(_) => return Extraction::failed(ExtractionStatus::NoSource),
        Err(status) => return Extraction::failed(status),
    };
    let whole = Origin::Whole(base + source.span.start..base + source.span.end);
    let mut inflated_left = MAX_INFLATED;
    let decoded = source
        .text(&mut inflated_left)
        .map_err(PngError::from)
        .and_then(|text| unwrap_scene(text, &mut inflated_left));
    match decoded {
        Ok((src, Some(root))) => scene(&src, &root, &whole),
        Ok((src, None)) => extract_at(&src, &whole),
        Err(error) => Extraction::failed(error.into()),
    }
}

/// Why the scene chunk of an Excalidraw PNG did not decode.
///
/// A decode variant keeps the zlib or UTF-8 error as its source. The caller turns it into
/// the fixed [`ExtractionStatus`] with [`From`], so no source text reaches the public status.
#[derive(Debug, thiserror::Error)]
enum PngError {
    /// The chunk text is not JSON.
    #[error("{}", DiagramPhrase::ExcalidrawPngNotJson.as_static())]
    NotJson,
    /// The chunk text has no `encoded` member and is not a scene.
    #[error("{}", DiagramPhrase::ExcalidrawPngNotScene.as_static())]
    NotScene,
    /// `encoded` is not a string.
    #[error("{}", DiagramPhrase::ExcalidrawPngEncodedNotString.as_static())]
    EncodedNotString,
    /// `encoding` is missing or is not `bstring`.
    #[error("{}", DiagramPhrase::ExcalidrawPngEncoding.as_static())]
    Encoding,
    /// `compressed` is present and not a boolean.
    #[error("{}", DiagramPhrase::ExcalidrawPngCompressedNotBool.as_static())]
    CompressedNotBool,
    /// A character of `encoded` is above U+00FF, so it is not one byte.
    #[error("{}", DiagramPhrase::ExcalidrawPngByteString.as_static())]
    ByteString(#[source] std::char::TryFromCharError),
    /// The zlib stream or the UTF-8 scene did not decode, or the inflation cap was reached.
    #[error(transparent)]
    Decode(#[from] DecodeError),
}

impl From<PngError> for ExtractionStatus {
    fn from(error: PngError) -> Self {
        let phrase = match error {
            PngError::Decode(error) => return error.into(),
            PngError::NotJson => DiagramPhrase::ExcalidrawPngNotJson,
            PngError::NotScene => DiagramPhrase::ExcalidrawPngNotScene,
            PngError::EncodedNotString => DiagramPhrase::ExcalidrawPngEncodedNotString,
            PngError::Encoding => DiagramPhrase::ExcalidrawPngEncoding,
            PngError::CompressedNotBool => DiagramPhrase::ExcalidrawPngCompressedNotBool,
            PngError::ByteString(_) => DiagramPhrase::ExcalidrawPngByteString,
        };
        ExtractionStatus::Malformed(phrase.as_static())
    }
}

/// The scene text of an Excalidraw PNG chunk, with its parsed root when the chunk holds a
/// bare legacy scene. The zlib stream inflates against `inflated_left`.
fn unwrap_scene(text: String, inflated_left: &mut u64) -> Result<(String, Option<Json>), PngError> {
    let wrapper = parse(&text).ok_or(PngError::NotJson)?;
    let Some(encoded) = wrapper.get("encoded") else {
        return if wrapper.get("type").and_then(Json::as_str) == Some("excalidraw") {
            Ok((text, Some(wrapper)))
        } else {
            Err(PngError::NotScene)
        };
    };
    let encoded = encoded.as_str().ok_or(PngError::EncodedNotString)?;
    if wrapper.get("encoding").and_then(Json::as_str) != Some("bstring") {
        return Err(PngError::Encoding);
    }
    let compressed = match wrapper.get("compressed") {
        None => false,
        Some(Json::Bool(flag)) => *flag,
        Some(_) => return Err(PngError::CompressedNotBool),
    };
    let bytes = encoded
        .chars()
        .map(u8::try_from)
        .collect::<Result<Vec<u8>, _>>()
        .map_err(PngError::ByteString)?;
    let bytes = if compressed {
        png::inflate(&bytes, inflated_left)?
    } else {
        bytes
    };
    Ok((png::utf8(bytes)?, None))
}

/// Walk the elements of a parsed scene. `src` is the text `root` was parsed from.
fn scene(src: &str, root: &Json, origin: &Origin) -> Extraction {
    let Some(Json::Arr(elements)) = root.get("elements") else {
        return Extraction::failed(ExtractionStatus::Malformed(
            DiagramPhrase::NoElements.as_static(),
        ));
    };
    let types: HashMap<&str, &str> = elements
        .iter()
        .filter_map(|e| Some((e.get("id")?.as_str()?, e.get("type")?.as_str()?)))
        .collect();
    let mut fragments = Sink::default();
    let mut malformed = None;
    for e in elements {
        if fragments.is_full() {
            break;
        }
        if !matches!(e, Json::Obj(_)) {
            malformed = Some(DiagramPhrase::ElementNotObject.as_static());
            break;
        }
        if matches!(e.get("isDeleted"), Some(Json::Bool(true))) {
            continue;
        }
        let kind = e.get("type").and_then(Json::as_str);
        let (key, role) = match kind {
            Some("text") => {
                let container = e.get("containerId").and_then(Json::as_str);
                let role = match container.and_then(|id| types.get(id)) {
                    Some(&"arrow") => Role::Edge,
                    Some(_) => Role::Node,
                    None => Role::Text,
                };
                ("text", role)
            }
            Some("frame" | "magicframe") => ("name", Role::Group),
            _ => continue,
        };
        let Some(Json::Str { span, value }) = e.get(key) else {
            if key == "text" {
                malformed = Some(DiagramPhrase::TextElementEmpty.as_static());
                break;
            }
            continue;
        };
        let id = e.get("id").and_then(Json::as_str).unwrap_or("?");
        let (span, text) = match origin {
            Origin::Direct(base) => {
                let raw = &src[span.clone()];
                (
                    base + span.start..base + span.end,
                    (raw != value).then(|| value.clone()),
                )
            }
            Origin::Whole(whole) => (whole.clone(), Some(value.clone())),
        };
        fragments.push(Fragment {
            span,
            text,
            role,
            logical: format!("excalidraw/{}[{}]", role.as_str(), clip(id)),
            joined: false,
        });
    }
    let (fragments, hit) = fragments.finish();
    Extraction {
        diagram: Some("excalidraw".to_string()),
        fragments,
        status: malformed.map_or_else(|| crate::sink::status(hit), ExtractionStatus::Malformed),
    }
}

#[cfg(test)]
mod tests {
    use crate::{Extraction, ExtractionStatus, Format, Role, extract};

    const SCENE: &str = r#"{"type":"excalidraw","elements":[
{"id":"r1","type":"rectangle","isDeleted":false},
{"id":"a1","type":"arrow","isDeleted":false},
{"id":"t1","type":"text","text":"Load balancer","containerId":"r1","isDeleted":false},
{"id":"t2","type":"text","text":"calls\nover HTTP","containerId":"a1"},
{"id":"t3","type":"text","text":"Legend: blue is new","containerId":null},
{"id":"t4","type":"text","text":"Gone","isDeleted":true},
{"id":"f1","type":"frame","name":"Edge tier"}]}"#;

    fn run() -> Extraction {
        extract(Format::Excalidraw, SCENE, 10)
    }

    #[test]
    fn roles_follow_the_container() {
        let got: Vec<_> = run()
            .fragments
            .iter()
            .map(|f| (f.role, f.logical.clone()))
            .collect();
        assert_eq!(
            got,
            [
                (Role::Node, "excalidraw/node[t1]".to_string()),
                (Role::Edge, "excalidraw/edge[t2]".to_string()),
                (Role::Text, "excalidraw/text[t3]".to_string()),
                (Role::Group, "excalidraw/group[f1]".to_string()),
            ]
        );
    }

    #[test]
    fn spans_point_at_the_raw_json_bytes() {
        let ex = run();
        let first = &ex.fragments[0];
        let start = SCENE.find("Load balancer").unwrap() + 10;
        assert_eq!(first.span, start..start + "Load balancer".len());
        assert!(first.fixable());
    }

    #[test]
    fn escaped_text_is_converted_and_not_fixable() {
        let ex = run();
        let edge = &ex.fragments[1];
        assert_eq!(edge.text.as_deref(), Some("calls\nover HTTP"));
        assert!(!edge.fixable());
    }

    #[test]
    fn invalid_json_is_malformed() {
        assert_eq!(
            extract(Format::Excalidraw, "{", 0),
            Extraction::failed(ExtractionStatus::Malformed("invalid JSON"))
        );
    }

    #[test]
    fn a_bare_token_in_an_ignored_field_is_malformed() {
        let src = r#"{"type":"excalidraw","appState":oops,"elements":[{"type":"text","id":"t","text":"x"}]}"#;
        assert_eq!(
            extract(Format::Excalidraw, src, 0),
            Extraction::failed(ExtractionStatus::Malformed("invalid JSON"))
        );
    }

    #[test]
    fn a_scene_without_elements_is_malformed() {
        assert_eq!(
            extract(Format::Excalidraw, "{}", 0).status,
            ExtractionStatus::Malformed("no elements array")
        );
    }

    #[test]
    fn a_scene_with_no_elements_is_ok_and_empty() {
        let ex = extract(Format::Excalidraw, r#"{"elements":[]}"#, 0);
        assert_eq!(ex.status, ExtractionStatus::Ok);
        assert_eq!(ex.fragments, Vec::new());
    }

    fn unwrap_error(wrapper: &str) -> super::PngError {
        super::unwrap_scene(wrapper.to_string(), &mut { crate::sink::MAX_INFLATED }).unwrap_err()
    }

    #[test]
    fn a_decode_failure_keeps_the_decoder_error_as_its_source() {
        use std::error::Error as _;
        let error = unwrap_error(r#"{"encoding":"bstring","compressed":true,"encoded":"x"}"#);
        let source = error
            .source()
            .and_then(|s| s.downcast_ref::<std::io::Error>());
        assert!(source.is_some(), "{error:?}");
        assert_eq!(
            ExtractionStatus::from(error),
            ExtractionStatus::Malformed("invalid compressed PNG text")
        );
        let error = unwrap_error(r#"{"encoding":"bstring","encoded":"okÿ"}"#);
        let source = error
            .source()
            .and_then(|s| s.downcast_ref::<std::str::Utf8Error>());
        assert_eq!(source.map(std::str::Utf8Error::valid_up_to), Some(2));
        let error = unwrap_error(r#"{"encoding":"bstring","encoded":"\u0100"}"#);
        let source = error
            .source()
            .and_then(|s| s.downcast_ref::<std::char::TryFromCharError>());
        assert!(source.is_some(), "{error:?}");
    }
}
