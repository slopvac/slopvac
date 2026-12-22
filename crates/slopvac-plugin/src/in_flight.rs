//! The plugin side of requests in flight and cancellation (plugin-protocol.md sections 6.1
//! and 6.2).
//!
//! [`InFlight`] holds the ids of the hook requests that the host still waits for. It admits a
//! request only while fewer than `maxInFlight` are pending, and a request past that bound is a
//! [`HostFault`]: the plugin exits with status 1, as for a framing error from the host. A request
//! that reuses the id of a pending one is refused on its own ([`Refusal::IdPending`]): the plugin
//! answers it with `invalid-request` and keeps running.
//!
//! A cancel for a pending request answers it at once with `request-cancelled` and removes it,
//! because the host discards any answer to a cancelled request. The handler may still run. Each
//! admission hands out a [`Ticket`], and the handler gives it back to [`InFlight::finish`]: the
//! ticket of a cancelled request no longer matches the table, so its late result is dropped and
//! the id gets exactly one answer, even if the host sends the id again. The table counts the
//! handlers that a cancel answered but that still run. Once [`MAX_CANCELLED_RUNNING`] of them
//! run, a cancel is [`Cancel::Deferred`]: the request stays pending, counts toward `maxInFlight`,
//! and its handler's own result answers it, which section 6.2 allows. The bound is the plugin's
//! own resource limit, not a protocol value; a host that keeps to the protocol never makes the
//! plugin fail through it. The table owns no thread and no descriptor: a driver calls it from
//! its reader and its workers.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use thiserror::Error;

use crate::codes::REQUEST_CANCELLED;
use crate::limits::REQUEST_CANCELLED_MESSAGE;

/// Most handlers a plugin keeps running after a cancel answered their request. Each one holds
/// a worker that the host no longer counts toward `maxInFlight`, so the bound keeps a host that
/// cancels faster than the handlers stop from piling up work in the plugin. It is internal to
/// the core: the protocol names no such number, and a cancel past it is
/// [`Cancel::Deferred`], not a failure.
pub const MAX_CANCELLED_RUNNING: usize = 64;

/// A host that broke the rules of section 6.1. The plugin exits with status 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum HostFault {
    /// A hook request arrived while `max` requests were already pending.
    #[error("request over maxInFlight {max}")]
    OverMaxInFlight {
        /// The negotiated `maxInFlight`.
        max: usize,
    },
}

/// Why [`InFlight::admit`] did not take a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum Refusal {
    /// The host broke section 6.1. The plugin exits with status 1.
    #[error(transparent)]
    Fault(#[from] HostFault),
    /// The request reused the id of a request still pending, which the host never does
    /// (section 6.1). The plugin answers this request with `invalid-request`; the pending
    /// request keeps its place and its answer.
    #[error("request id {id} is still pending")]
    IdPending {
        /// The reused id.
        id: u64,
    },
}

/// What [`InFlight::cancel`] made of the host's `$/cancelRequest`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "send the answer of `Cancel::Answered` now"]
#[non_exhaustive]
pub enum Cancel {
    /// The request is answered now with this `request-cancelled` response and is no longer
    /// pending. Its handler may still run; [`InFlight::finish`] drops its result.
    Answered(CancelledResponse),
    /// [`MAX_CANCELLED_RUNNING`] cancelled handlers still run, so the plugin keeps this request:
    /// it stays pending, counts toward `maxInFlight`, and the handler's own result answers it.
    /// A driver may log this as a plugin-side failure; the host is not at fault and the plugin
    /// keeps running.
    Deferred,
    /// The id is not pending (unknown, answered or finished): the cancel is ignored.
    Unknown,
}

/// The claim of one admitted request on its answer. The handler gives it back to
/// [`InFlight::finish`] when it returns.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "give the ticket back to `InFlight::finish` when the handler returns"]
pub struct Ticket {
    table: u64,
    id: u64,
    seq: u64,
}

impl Ticket {
    /// The request id.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }
}

/// The identity of the next [`InFlight`], so a ticket only ever finishes on its own table.
static NEXT_TABLE: AtomicU64 = AtomicU64::new(0);

/// The requests a plugin admitted and has not answered.
#[derive(Debug)]
pub struct InFlight {
    /// This table's identity, which its tickets carry.
    table: u64,
    max: usize,
    /// Pending requests: id to the sequence number of its ticket.
    pending: HashMap<u64, u64>,
    /// The sequence number of the next ticket.
    next_seq: u64,
    /// Handlers whose request a cancel answered and that have not returned.
    cancelled_running: usize,
}

impl InFlight {
    /// A table for the negotiated `maxInFlight`.
    #[must_use]
    pub fn new(max_in_flight: usize) -> Self {
        Self {
            table: NEXT_TABLE.fetch_add(1, Ordering::Relaxed),
            max: max_in_flight,
            pending: HashMap::new(),
            next_seq: 0,
            cancelled_running: 0,
        }
    }

    /// How many requests the host still waits for.
    #[must_use]
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// How many handlers still run after a cancel answered their request.
    #[must_use]
    pub fn cancelled_running(&self) -> usize {
        self.cancelled_running
    }

    /// Admit the hook request `id`, and return the ticket its handler gives back.
    ///
    /// # Errors
    /// [`Refusal::IdPending`] when `id` is still pending, and [`HostFault::OverMaxInFlight`]
    /// when `maxInFlight` requests are already pending.
    pub fn admit(&mut self, id: u64) -> Result<Ticket, Refusal> {
        if self.pending.contains_key(&id) {
            return Err(Refusal::IdPending { id });
        }
        if self.pending.len() >= self.max {
            return Err(HostFault::OverMaxInFlight { max: self.max }.into());
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        self.pending.insert(id, seq);
        Ok(Ticket {
            table: self.table,
            id,
            seq,
        })
    }

    /// Take the host's `$/cancelRequest` for `id`. For a pending request this returns
    /// [`Cancel::Answered`] with the `request-cancelled` answer to send now, and removes the
    /// request: it no longer counts toward `maxInFlight`, and its handler's result is dropped.
    /// When [`MAX_CANCELLED_RUNNING`] cancelled handlers still run it returns
    /// [`Cancel::Deferred`] and leaves the table unchanged. A cancel for an unknown, answered or
    /// finished id returns [`Cancel::Unknown`] and is ignored.
    pub fn cancel(&mut self, id: u64) -> Cancel {
        if !self.pending.contains_key(&id) {
            return Cancel::Unknown;
        }
        if self.cancelled_running >= MAX_CANCELLED_RUNNING {
            return Cancel::Deferred;
        }
        self.pending.remove(&id);
        self.cancelled_running += 1;
        Cancel::Answered(CancelledResponse::new(id))
    }

    /// The handler of `ticket` returned. Returns whether its result goes to the host: `false`
    /// when a cancel already answered the request, or when another table issued the ticket,
    /// which leaves this table unchanged.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "taking the ticket keeps a handler from finishing twice"
    )]
    pub fn finish(&mut self, ticket: Ticket) -> bool {
        if ticket.table != self.table {
            return false;
        }
        if self.pending.get(&ticket.id) == Some(&ticket.seq) {
            self.pending.remove(&ticket.id);
            true
        } else {
            self.cancelled_running = self.cancelled_running.saturating_sub(1);
            false
        }
    }
}

/// The `request-cancelled` response to one request, as it goes on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CancelledResponse {
    /// Always `"2.0"`.
    pub jsonrpc: &'static str,
    /// The cancelled request.
    pub id: u64,
    /// The error object.
    pub error: CancelledError,
}

impl CancelledResponse {
    /// The answer to the cancelled request `id`.
    #[must_use]
    pub fn new(id: u64) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            error: CancelledError {
                code: REQUEST_CANCELLED.number,
                message: REQUEST_CANCELLED_MESSAGE,
                data: CancelledData {
                    slopvac_code: REQUEST_CANCELLED.name,
                },
            },
        }
    }
}

/// The error object of a [`CancelledResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CancelledError {
    /// The number of [`REQUEST_CANCELLED`].
    pub code: i64,
    /// [`REQUEST_CANCELLED_MESSAGE`].
    pub message: &'static str,
    /// The `slopvac_code`.
    pub data: CancelledData,
}

/// The `data` of a [`CancelledError`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct CancelledData {
    /// The name of [`REQUEST_CANCELLED`].
    pub slopvac_code: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_past_max_in_flight_is_a_host_fault() {
        let mut t = InFlight::new(2);
        let one = t.admit(1).unwrap();
        let _two = t.admit(2).unwrap();
        assert_eq!(
            t.admit(3),
            Err(Refusal::Fault(HostFault::OverMaxInFlight { max: 2 }))
        );
        assert!(t.finish(one));
        assert_eq!(t.admit(3).map(|k| k.id()), Ok(3));
    }

    #[test]
    fn a_cancel_answers_at_once_frees_the_place_and_drops_the_late_result() {
        let mut t = InFlight::new(1);
        let one = t.admit(1).unwrap();
        assert_eq!(t.cancel(1), Cancel::Answered(CancelledResponse::new(1)));
        assert_eq!(
            t.cancel(1),
            Cancel::Unknown,
            "a second cancel changes nothing"
        );
        assert_eq!(t.pending(), 0);
        let two = t.admit(2).unwrap();
        assert!(!t.finish(one), "the late result is dropped");
        assert!(t.finish(two));
        assert_eq!(t.cancelled_running(), 0);
    }

    /// A cancel removes its request at once, so handlers that never return leave no entry
    /// behind; only their count stays, and it is bounded.
    #[test]
    fn handlers_that_never_return_leave_no_entry_and_their_count_is_bounded() {
        let mut t = InFlight::new(1);
        let mut never_returned = Vec::new();
        for id in 1..=MAX_CANCELLED_RUNNING as u64 {
            never_returned.push(t.admit(id).unwrap());
            assert!(matches!(t.cancel(id), Cancel::Answered(_)), "{id}");
            assert_eq!(t.pending.len(), 0, "the cancelled entry {id} is gone");
        }
        let over = MAX_CANCELLED_RUNNING as u64 + 1;
        let _last = t.admit(over).unwrap();
        assert_eq!(t.cancel(over), Cancel::Deferred);
        assert_eq!(
            t.pending(),
            1,
            "a deferred cancel leaves the request pending"
        );
        let first = never_returned.remove(0);
        assert!(!t.finish(first));
        assert!(
            matches!(t.cancel(over), Cancel::Answered(_)),
            "one returned, so one more fits"
        );
        assert_eq!(t.cancelled_running(), MAX_CANCELLED_RUNNING);
    }

    /// At `maxInFlight` 1, the 65th cancel finds 64 cancelled handlers still running. It is no
    /// fault: the request keeps its place, a new request is over `maxInFlight`, and the
    /// handler's own result answers the request and frees the place.
    #[test]
    fn the_65th_cancel_at_max_in_flight_1_is_deferred_and_the_result_answers_it() {
        let mut t = InFlight::new(1);
        let mut never_returned = Vec::new();
        for id in 1..=64 {
            never_returned.push(t.admit(id).unwrap());
            assert_eq!(t.cancel(id), Cancel::Answered(CancelledResponse::new(id)));
        }
        let sixty_fifth = t.admit(65).unwrap();
        assert_eq!(t.cancel(65), Cancel::Deferred);
        assert_eq!(t.pending(), 1, "the deferred request is still pending");
        assert_eq!(
            t.admit(66),
            Err(Refusal::Fault(HostFault::OverMaxInFlight { max: 1 })),
            "and it counts toward maxInFlight"
        );
        assert_eq!(
            t.cancel(65),
            Cancel::Deferred,
            "a second cancel changes nothing"
        );
        assert!(t.finish(sixty_fifth), "the handler's own result answers it");
        assert_eq!((t.pending(), t.cancelled_running()), (0, 64));
        assert_eq!(t.admit(66).map(|k| k.id()), Ok(66));
        drop(never_returned);
    }

    /// The host never reuses an id, but the late result of a cancelled request must not answer
    /// a newer request that carries its id.
    #[test]
    fn a_late_result_does_not_answer_a_newer_request_with_the_same_id() {
        let mut t = InFlight::new(1);
        let old = t.admit(1).unwrap();
        assert!(matches!(t.cancel(1), Cancel::Answered(_)));
        let new = t.admit(1).unwrap();
        assert!(!t.finish(old), "the cancelled handler's result is dropped");
        assert_eq!(t.pending(), 1, "the newer request still waits");
        assert!(t.finish(new));
    }

    #[test]
    fn a_ticket_from_another_table_changes_nothing() {
        let mut a = InFlight::new(1);
        let mut b = InFlight::new(1);
        let from_a = a.admit(1).unwrap();
        let from_b = b.admit(1).unwrap();
        assert!(matches!(b.cancel(1), Cancel::Answered(_)));
        let again = b.admit(1).unwrap();
        assert!(!b.finish(from_a), "A's ticket does not answer B's request");
        assert_eq!((b.pending(), b.cancelled_running()), (1, 1));
        assert!(!b.finish(from_b));
        assert!(b.finish(again));
    }

    #[test]
    fn a_cancel_for_an_unknown_id_is_ignored_and_a_pending_id_is_refused_alone() {
        let mut t = InFlight::new(4);
        assert_eq!(t.cancel(9), Cancel::Unknown);
        let one = t.admit(1).unwrap();
        assert_eq!(t.admit(1), Err(Refusal::IdPending { id: 1 }));
        assert_eq!(t.pending(), 1, "the pending request keeps its place");
        assert!(t.finish(one), "and its answer");
    }

    #[test]
    fn the_cancelled_answer_is_a_request_cancelled_error_object() {
        assert_eq!(
            serde_json::to_string(&CancelledResponse::new(7)).unwrap(),
            r#"{"jsonrpc":"2.0","id":7,"error":{"code":-32005,"message":"request cancelled","data":{"slopvac_code":"request-cancelled"}}}"#
        );
    }
}
