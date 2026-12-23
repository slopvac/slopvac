//! Validation plugin `rs-provider-wire`: a raw wire fixture for the provider item-id rule.
//!
//! The SDK echoes every item id itself, so no SDK plugin can send a wrong one. This plugin
//! speaks the protocol by hand with the frame codec of `slopvac-plugin` and no driver. It
//! completes the handshake like an SDK plugin, then answers each `provider/complete` request
//! with one entry for the item `vp-wrong-item`, an id the host never sent. The host refuses
//! the whole result (plugin-protocol.md section 5.3), and `slopvac review` reports it as
//! `review-provider-reply-invalid`.

use std::io::{self, BufReader, Write};

use serde_json::{Value, json};
use slopvac_plugin::{DEFAULT_MAX_MESSAGE_BYTES, read_frame, write_frame};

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
        "provider/complete" => Some(json!({
            "results": [{
                "item": "vp-wrong-item",
                "text": "VP-REVIEW",
                "model": params["model"],
            }],
        })),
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
