//! Validation plugin `rs-provider-wire`: a raw wire fixture for the provider item-id rule.
//!
//! The SDK echoes every item id itself, so no SDK plugin can send a wrong one. This plugin
//! speaks the protocol by hand with the frame codec of `slopvac-plugin` and no driver. It
//! completes the handshake like an SDK plugin, then answers each `provider/complete` request
//! with one entry per request item, each under the id the host sent. When the text of an item
//! holds `vp-change-id`, it changes exactly one id, the last, to `vp-wrong-item`, which the
//! host never sent. The host refuses the whole result (plugin-protocol.md section 5.3), and
//! `slopvac review` reports it as `review-provider-reply-invalid`. The same reply without the
//! marker succeeds, which shows that the one changed id is the whole fault.

use std::io::{self, BufReader, Write};

use serde_json::{Value, json};
use slopvac_plugin::{DEFAULT_MAX_MESSAGE_BYTES, read_frame, write_frame};

/// One entry per request item. The marker `vp-change-id` in any item text changes the id of the
/// last entry and nothing else.
fn complete(params: &Value) -> Vec<Value> {
    let items = params["items"].as_array().map_or(&[][..], Vec::as_slice);
    let marked = items.iter().any(|i| {
        i["text"]
            .as_str()
            .is_some_and(|t| t.contains("vp-change-id"))
    });
    let last = items.len().saturating_sub(1);
    items
        .iter()
        .enumerate()
        .map(|(n, i)| {
            let id = if marked && n == last {
                "vp-wrong-item"
            } else {
                i["id"].as_str().unwrap_or_default()
            };
            json!({"item": id, "text": "VP-REVIEW", "model": params["model"]})
        })
        .collect()
}

/// The JSON-RPC result for one request, or `None` for a notification.
fn answer(method: &str, params: &Value) -> Option<Value> {
    match method {
        "initialize" => Some(json!({
            "protocolVersion": 1,
            "pluginInfo": {"name": "rs-provider-wire", "version": "1.0.0"},
            "capabilities": {
                "hooks": [{"kind": "provider", "id": "probe"}],
                "features": {"required": [], "optional": []},
                "requiresNetwork": false,
            },
            "limits": {
                "maxMessageBytes": DEFAULT_MAX_MESSAGE_BYTES,
                "maxBatchDocuments": 64,
                "maxInFlight": 1,
            },
        })),
        "provider/complete" => Some(json!({"results": complete(params)})),
        "shutdown" => Some(Value::Null),
        _ => None,
    }
}

fn main() -> io::Result<()> {
    let limit = usize::try_from(DEFAULT_MAX_MESSAGE_BYTES).unwrap_or(usize::MAX);
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = io::stdout().lock();
    while let Some(body) = read_frame(&mut input, limit).map_err(io::Error::other)? {
        let message: Value = serde_json::from_slice(&body).map_err(io::Error::other)?;
        let method = message["method"].as_str().unwrap_or_default();
        if method == "exit" {
            return Ok(());
        }
        let Some(id) = message.get("id").filter(|id| !id.is_null()) else {
            continue; // a notification, such as `initialized`
        };
        let reply = match answer(method, &message["params"]) {
            Some(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            None => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": "method not found"},
            }),
        };
        write_frame(&mut output, reply.to_string().as_bytes())?;
        output.flush()?;
    }
    Ok(())
}
