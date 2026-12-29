//! Bounded collection of the warnings, notes and blocking records a run reports.

use std::cell::OnceCell;
use std::path::Path;
use std::sync::Arc;

use crate::Dropped;
use crate::messages::MigrateText;

/// Most records kept per list.
const MAX_MESSAGES: usize = 100;
/// Most characters kept per message or field.
const MAX_MESSAGE_CHARS: usize = 512;

/// A fresh string with the first [`MAX_MESSAGE_CHARS`] characters of `text`, and `…` when it
/// was cut. It never keeps the allocation of `text`, so a long input is freed.
pub(crate) fn clip(text: &str) -> String {
    match text.char_indices().nth(MAX_MESSAGE_CHARS) {
        Some((cut, _)) => {
            let mut out = String::with_capacity(cut + '…'.len_utf8());
            out.push_str(&text[..cut]);
            out.push('…');
            out
        }
        None => text.to_owned(),
    }
}

/// [`clip`] for an owned message. A short one is kept, trimmed to its length.
fn clip_owned(mut text: String) -> String {
    if text.char_indices().nth(MAX_MESSAGE_CHARS).is_some() {
        return clip(&text);
    }
    text.shrink_to_fit();
    text
}

/// What a [`Capped`] list holds, which names the messages in its closing line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Listed {
    /// Notes about changes the run made.
    Notes,
    /// Warnings about files the run did not check.
    Warnings,
}

/// A list of messages that keeps the first [`MAX_MESSAGES`], cuts each to
/// [`MAX_MESSAGE_CHARS`] characters, and counts the rest.
#[derive(Debug)]
pub(crate) struct Capped {
    listed: Listed,
    items: Vec<String>,
    suppressed: usize,
}

impl Capped {
    /// An empty list; `listed` names the messages in the suppressed line.
    pub(crate) fn new(listed: Listed) -> Self {
        Self {
            listed,
            items: Vec::new(),
            suppressed: 0,
        }
    }

    pub(crate) fn push(&mut self, message: String) {
        if self.items.len() >= MAX_MESSAGES {
            self.suppressed = self.suppressed.saturating_add(1);
            return;
        }
        self.items.push(clip_owned(message));
    }

    /// The kept messages, then one line that counts the suppressed ones.
    pub(crate) fn finish(self) -> Vec<String> {
        let mut items = self.items;
        if self.suppressed > 0 {
            let count = self.suppressed;
            items.push(
                match self.listed {
                    Listed::Notes => MigrateText::SuppressedNotes { count },
                    Listed::Warnings => MigrateText::SuppressedWarnings { count },
                }
                .to_string(),
            );
        }
        items
    }
}

/// The settings that stop a run, bounded the same way as [`Capped`]. Records past the cap are
/// only counted, so a hostile config cannot grow the list or force a copy of its keys.
#[derive(Debug, Default)]
pub(crate) struct Blockers {
    items: Vec<Dropped>,
    suppressed: usize,
}

/// The source label of one config run, copied at its first record and shared by every record
/// after it, blocker or notice, so a run that records nothing copies nothing.
pub(crate) struct SourceLabel<'a> {
    path: &'a Path,
    copy: OnceCell<Arc<Path>>,
}

impl<'a> SourceLabel<'a> {
    pub(crate) fn new(path: &'a Path) -> Self {
        Self {
            path,
            copy: OnceCell::new(),
        }
    }

    pub(crate) fn path(&self) -> &'a Path {
        self.path
    }

    /// The run's one copy of the label, made on the first call.
    pub(crate) fn shared(&self) -> &Arc<Path> {
        self.copy.get_or_init(|| Arc::from(self.path))
    }
}

/// The file of the last kept record when it names `file`, else `file` itself, so the list holds
/// one copy of a long label however many records name it.
fn shared_file(items: &[Dropped], file: &Arc<Path>) -> Arc<Path> {
    match items.last() {
        Some(last) if last.file == *file => Arc::clone(&last.file),
        _ => Arc::clone(file),
    }
}

impl Blockers {
    /// How many settings block, kept or not.
    pub(crate) fn total(&self) -> usize {
        self.items.len().saturating_add(self.suppressed)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// Records the setting at `line` of `file`. Past the cap it only counts, without copying.
    /// `file` is kept whole, because the JSON output names the file by it and the file system
    /// bounds its length; the text report cuts it.
    pub(crate) fn record(&mut self, file: &Arc<Path>, key: &str, line: usize, reason: &str) {
        if self.items.len() >= MAX_MESSAGES {
            self.suppressed = self.suppressed.saturating_add(1);
            return;
        }
        let shared = shared_file(&self.items, file);
        let mut record = Dropped::new(shared, clip(key), line, clip(reason));
        record.cut_file_in_text = true;
        self.items.push(record);
    }

    /// Adds a record. A closing record of another capped list adds its count.
    pub(crate) fn push(&mut self, record: &Dropped) {
        if record.suppressed > 0 {
            self.suppressed = self.suppressed.saturating_add(record.suppressed);
            return;
        }
        self.record(&record.file, &record.key, record.line, &record.reason);
    }

    pub(crate) fn extend(&mut self, records: impl IntoIterator<Item = Dropped>) {
        for record in records {
            self.push(&record);
        }
    }

    /// The kept records, closed by one record that counts the suppressed ones. Empty when
    /// nothing blocks.
    pub(crate) fn finish(self) -> Vec<Dropped> {
        let mut items = self.items;
        if self.suppressed > 0 {
            items.push(Dropped::suppression(self.suppressed));
        }
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn long() -> String {
        "x".repeat(100_000)
    }

    #[test]
    fn a_cut_message_does_not_keep_the_big_allocation() {
        let mut list = Capped::new(Listed::Warnings);
        list.push(long());
        let kept = list.finish();
        assert_eq!(kept[0].chars().count(), MAX_MESSAGE_CHARS + 1);
        assert!(kept[0].capacity() < 2048, "{}", kept[0].capacity());
    }

    #[test]
    fn a_cut_blocking_field_does_not_keep_the_big_allocation() {
        let mut list = Blockers::default();
        list.record(&Arc::from(Path::new(&long())), &long(), 3, &long());
        let kept = list.finish();
        for field in [&kept[0].key, &kept[0].reason] {
            assert!(field.capacity() < 2048, "{}", field.capacity());
        }
    }

    #[test]
    fn records_past_the_cap_are_counted_and_the_status_stays_blocking() {
        let mut list = Blockers::default();
        let file = Arc::from(Path::new("a.toml"));
        for _ in 0..(MAX_MESSAGES + 5) {
            list.record(&file, "k", 1, "r");
        }
        list.push(&Dropped::suppression(7));
        assert_eq!(list.total(), MAX_MESSAGES + 12);
        let kept = list.finish();
        assert_eq!(kept.len(), MAX_MESSAGES + 1);
        assert_eq!(kept[MAX_MESSAGES].suppressed, 12);
    }

    /// A run's label is copied at its first record, and a blocker and a notice share that copy
    /// (slopvac-8l4.16.74).
    #[test]
    fn a_blocker_and_a_notice_share_the_one_copy_of_the_label() {
        let label = SourceLabel::new(Path::new("a.toml"));
        assert!(label.copy.get().is_none());
        let mut blockers = Blockers::default();
        blockers.record(label.shared(), "k", 1, "r");
        let notice = Dropped::new(Arc::clone(label.shared()), "c", 2, "r");
        let kept = blockers.finish();
        assert!(Arc::ptr_eq(&kept[0].file, &notice.file));
        assert!(Arc::ptr_eq(&kept[0].file, label.shared()));
    }
}
