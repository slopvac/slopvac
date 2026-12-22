//! The plugin side of requests in flight and cancellation (plugin-protocol.md sections 6.1
//! and 6.2).
//!
//! [`InFlight`] holds the ids of the hook requests that the host still waits for. It admits a
//! request only while fewer than `maxInFlight` are pending, and a request past that bound is a
//! [`HostFault`]: the plugin exits with status 1, as for a framing error from the host. A cancel
//! for a pending request answers it at once with `request-cancelled` and frees its place,
//! because the host discards any answer to a cancelled request. The handler may still run; its
//! late result is dropped, so the id gets exactly one answer. The table owns no thread and no
//! descriptor: a driver calls it from its reader and its workers.

use std::collections::HashMap;

use serde::Serialize;
use thiserror::Error;

use crate::codes::REQUEST_CANCELLED;
use crate::limits::REQUEST_CANCELLED_MESSAGE;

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
    /// A request reused the id of a request still pending.
    #[error("request id {id} reused")]
    IdReused {
        /// The reused id.
        id: u64,
    },
}

/// Where one admitted request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    /// The host waits for its answer.
    Pending,
    /// A cancel answered it; its handler still runs.
    Answered,
}

/// The requests a plugin admitted and has not finished.
#[derive(Debug, Clone)]
pub struct InFlight {
    max: usize,
    requests: HashMap<u64, Status>,
}

impl InFlight {
    /// A table for the negotiated `maxInFlight`.
    #[must_use]
    pub fn new(max_in_flight: usize) -> Self {
        Self {
            max: max_in_flight,
            requests: HashMap::new(),
        }
    }

    /// How many requests the host still waits for.
    #[must_use]
    pub fn pending(&self) -> usize {
        self.requests
            .values()
            .filter(|s| **s == Status::Pending)
            .count()
    }

    /// Admit the hook request `id`.
    ///
    /// # Errors
    /// [`HostFault::OverMaxInFlight`] when `maxInFlight` requests are already pending, and
    /// [`HostFault::IdReused`] when `id` is still in the table.
    pub fn admit(&mut self, id: u64) -> Result<(), HostFault> {
        if self.requests.contains_key(&id) {
            return Err(HostFault::IdReused { id });
        }
        if self.pending() >= self.max {
            return Err(HostFault::OverMaxInFlight { max: self.max });
        }
        self.requests.insert(id, Status::Pending);
        Ok(())
    }

    /// Take the host's `$/cancelRequest` for `id`. For a pending request this returns the
    /// `request-cancelled` answer to send now, and the request no longer counts toward
    /// `maxInFlight`. A cancel for an unknown, answered or finished id returns `None` and is
    /// ignored.
    pub fn cancel(&mut self, id: u64) -> Option<CancelledResponse> {
        let status = self.requests.get_mut(&id)?;
        if *status != Status::Pending {
            return None;
        }
        *status = Status::Answered;
        Some(CancelledResponse::new(id))
    }

    /// The handler of `id` returned. Returns whether its result goes to the host: `false` when
    /// a cancel already answered the request, or when `id` was never admitted.
    pub fn finish(&mut self, id: u64) -> bool {
        self.requests.remove(&id) == Some(Status::Pending)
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
        assert_eq!(t.admit(1), Ok(()));
        assert_eq!(t.admit(2), Ok(()));
        assert_eq!(t.admit(3), Err(HostFault::OverMaxInFlight { max: 2 }));
        assert!(t.finish(1));
        assert_eq!(t.admit(3), Ok(()));
    }

    #[test]
    fn a_cancel_answers_at_once_frees_the_place_and_drops_the_late_result() {
        let mut t = InFlight::new(1);
        t.admit(1).unwrap();
        assert_eq!(t.cancel(1), Some(CancelledResponse::new(1)));
        assert_eq!(t.cancel(1), None, "a second cancel changes nothing");
        assert_eq!(t.pending(), 0);
        assert_eq!(t.admit(2), Ok(()), "the answered request no longer counts");
        assert!(!t.finish(1), "the late result is dropped");
        assert!(t.finish(2));
    }

    #[test]
    fn a_cancel_for_an_unknown_id_is_ignored_and_a_pending_id_is_not_reused() {
        let mut t = InFlight::new(4);
        assert_eq!(t.cancel(9), None);
        t.admit(1).unwrap();
        assert_eq!(t.admit(1), Err(HostFault::IdReused { id: 1 }));
    }

    #[test]
    fn the_cancelled_answer_is_a_request_cancelled_error_object() {
        let wire = serde_json::to_value(CancelledResponse::new(7)).unwrap();
        let (value, _) = crate::strict::parse_wire(&serde_json::to_vec(&wire).unwrap()).unwrap();
        let crate::Envelope::Reply {
            id: 7,
            body: crate::ReplyBody::Error(e),
        } = crate::read_envelope(&value, &crate::Overflow::default()).unwrap()
        else {
            panic!("{value}");
        };
        let e = crate::parse_error_object(e).unwrap();
        assert_eq!(
            (e.code, e.slopvac_code.as_str()),
            (REQUEST_CANCELLED.number, REQUEST_CANCELLED.name)
        );
    }
}
