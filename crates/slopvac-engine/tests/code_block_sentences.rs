//! A tagger may read the sentences of a code block through a block view it built itself.
//! The engine caches the split of each code block of the document, so a view whose text is
//! not the document's own must not be answered from that cache: a buffer reused for two blocks
//! of equal length would get the first block's sentences back for the second, and skip the
//! sentence budget's charge for it.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]
#![allow(missing_docs, reason = "test crate: nothing public to document")]

mod common;

use std::ops::Range;
use std::sync::{Arc, Mutex};

use slopvac_context::{BlockKind, BlockView, DocumentView, Tag, TagRegistry, Tagger};
use slopvac_engine::Input;

/// The spans of the code block and of the sentences it was given, for each code block read.
type Seen = Arc<Mutex<Vec<(Range<usize>, Vec<Range<usize>>)>>>;

/// A tagger that copies each code block into one buffer and asks for the sentences of a view
/// over that buffer. It tags nothing.
struct ReusedBuffer(Seen);

impl Tagger for ReusedBuffer {
    fn id(&self) -> &'static str {
        "reused-buffer"
    }

    fn tag(&self, doc: &dyn DocumentView) -> Result<Vec<Tag>, slopvac_context::Error> {
        let mut buffer = String::with_capacity(256);
        for block in doc.blocks() {
            if block.kind != BlockKind::CodeBlock {
                continue;
            }
            buffer.clear();
            buffer.push_str(block.text);
            let view = BlockView {
                text: &buffer,
                ..block.clone()
            };
            let spans = doc.sentences(&view)?.into_iter().map(|s| s.span).collect();
            self.0.lock().unwrap().push((block.span.clone(), spans));
        }
        Ok(Vec::new())
    }
}

#[test]
fn a_reused_buffer_for_two_code_blocks_of_equal_length_gets_the_sentences_of_each() {
    let source = "Text.\n\n```\nOne. Two.\n```\n\nMore text.\n\n```\nAbc. Xyz.\n```\n";
    let seen = Seen::default();
    let mut registry = TagRegistry::new();
    registry
        .register(Box::new(ReusedBuffer(Arc::clone(&seen))))
        .unwrap();
    let engine = common::engine(&[]).with_taggers(registry);
    engine.lint(&Input::markdown("a.md", source)).unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "two code blocks read: {seen:?}");
    for (block, sentences) in seen.iter() {
        assert_eq!(
            sentences.len(),
            2,
            "two sentences in {block:?}: {sentences:?}"
        );
        for s in sentences {
            assert!(
                block.start <= s.start && s.end <= block.end,
                "sentence {s:?} outside its block {block:?}"
            );
        }
    }
}
