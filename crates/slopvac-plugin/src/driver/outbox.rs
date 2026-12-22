//! The writer: the one owner of the frame stream.
//!
//! Frames reach it through two lanes. The control lane carries what the reader answers itself
//! (`initialize`, `shutdown`, errors and early `request-cancelled` answers) and is written
//! first, so a large hook reply never holds a cancel answer back for long. The data lane
//! carries hook replies; a worker waits while it is full, which is the backpressure towards
//! the handlers. The reader never waits: a reader answer that finds the control lane full is
//! dropped and marks the outbox overflowed, and the reader then ends the session as a host
//! fault (plugin-protocol.md section 6.1). A host that reads its input never causes this.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Hook replies that may wait for the writer before a worker waits too.
const DATA_LANE: usize = 4;
/// Reader answers that may wait for the writer. One more is a host fault.
const CONTROL_LANE: usize = 256;

#[derive(Default)]
struct Lanes {
    control: VecDeque<Vec<u8>>,
    data: VecDeque<Vec<u8>>,
    /// The writer holds a frame it has not finished writing.
    writing: bool,
    /// No more frames are taken; the writer stops when the lanes are empty.
    closed: bool,
    /// A write failed: the host is gone, so frames are dropped.
    broken: bool,
    /// Places in the data lane that workers reserved and have not filled.
    reserved: usize,
}

/// The two lanes and the writer thread that drains them.
pub(crate) struct Outbox {
    lanes: Mutex<Lanes>,
    changed: Condvar,
    /// A reader answer found the control lane full: the host does not read its output.
    overflowed: AtomicBool,
}

impl Outbox {
    /// Start the writer thread on `out`. It runs until the outbox closes and its lanes are empty.
    pub(crate) fn start<W: Write + Send + 'static>(out: W) -> std::io::Result<Arc<Self>> {
        let outbox = Arc::new(Self {
            lanes: Mutex::new(Lanes::default()),
            changed: Condvar::new(),
            overflowed: AtomicBool::new(false),
        });
        let writer = Arc::clone(&outbox);
        std::thread::Builder::new()
            .name("slopvac-writer".to_owned())
            .spawn(move || writer.drain(out))?;
        Ok(outbox)
    }

    fn lock(&self) -> MutexGuard<'_, Lanes> {
        // A panic never happens while the lock is held, and the lanes stay consistent anyway.
        self.lanes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, guard: MutexGuard<'a, Lanes>) -> MutexGuard<'a, Lanes> {
        self.changed
            .wait(guard)
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Queue a reader answer without waiting. A full control lane drops it and marks the
    /// outbox [`overflowed`](Self::overflowed).
    pub(crate) fn control(&self, frame: Vec<u8>) {
        let mut lanes = self.lock();
        if lanes.closed || lanes.broken {
            return;
        }
        if lanes.control.len() >= CONTROL_LANE {
            self.overflowed.store(true, Ordering::Release);
            return;
        }
        lanes.control.push_back(frame);
        drop(lanes);
        self.changed.notify_all();
    }

    /// Whether a reader answer was dropped because the control lane was full.
    pub(crate) fn overflowed(&self) -> bool {
        self.overflowed.load(Ordering::Acquire)
    }

    /// Reserve a place in the data lane for one hook reply; waits while the lane is full.
    ///
    /// A worker reserves before it gives its ticket back, so its request stays pending, and
    /// counts toward `maxInFlight`, for as long as the writer is behind. That keeps the live
    /// handler threads within the in-flight table's bound when the host reads slowly.
    pub(crate) fn reserve(&self) -> Reservation<'_> {
        let mut lanes = self.lock();
        while !lanes.closed && !lanes.broken && lanes.data.len() + lanes.reserved >= DATA_LANE {
            lanes = self.wait(lanes);
        }
        lanes.reserved += 1;
        Reservation { outbox: self }
    }

    fn push(&self, frame: Vec<u8>) {
        let mut lanes = self.lock();
        lanes.reserved = lanes.reserved.saturating_sub(1);
        if !lanes.closed && !lanes.broken {
            lanes.data.push_back(frame);
        }
        drop(lanes);
        self.changed.notify_all();
    }

    /// Wait at most `limit` for every queued frame to be written, then take no more.
    pub(crate) fn flush_and_close(&self, limit: Duration) {
        let end = Instant::now() + limit;
        let mut lanes = self.lock();
        while !lanes.broken
            && (lanes.writing || !lanes.control.is_empty() || !lanes.data.is_empty())
        {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            lanes = self
                .changed
                .wait_timeout(lanes, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        lanes.closed = true;
        drop(lanes);
        self.changed.notify_all();
    }

    /// Take no more frames and stop the writer without waiting: the host is gone.
    pub(crate) fn abandon(&self) {
        let mut lanes = self.lock();
        lanes.closed = true;
        lanes.control.clear();
        lanes.data.clear();
        drop(lanes);
        self.changed.notify_all();
    }

    fn release(&self) {
        let mut lanes = self.lock();
        lanes.reserved = lanes.reserved.saturating_sub(1);
        drop(lanes);
        self.changed.notify_all();
    }

    fn drain<W: Write>(&self, mut out: W) {
        loop {
            let mut lanes = self.lock();
            let frame = loop {
                if let Some(frame) = lanes.control.pop_front().or_else(|| lanes.data.pop_front()) {
                    break frame;
                }
                if lanes.closed {
                    return;
                }
                lanes = self.wait(lanes);
            };
            lanes.writing = true;
            drop(lanes);
            self.changed.notify_all();
            let ok = out.write_all(&frame).and_then(|()| out.flush()).is_ok();
            let mut lanes = self.lock();
            lanes.writing = false;
            if !ok {
                lanes.broken = true;
                lanes.control.clear();
                lanes.data.clear();
            }
            drop(lanes);
            self.changed.notify_all();
            if !ok {
                return;
            }
        }
    }
}

/// A reserved place in the data lane. [`Reservation::send`] fills it; dropping it frees it.
pub(crate) struct Reservation<'a> {
    outbox: &'a Outbox,
}

impl Reservation<'_> {
    /// Queue the hook reply in the reserved place, without waiting.
    pub(crate) fn send(self, frame: Vec<u8>) {
        let outbox = self.outbox;
        std::mem::forget(self);
        outbox.push(frame);
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.outbox.release();
    }
}
