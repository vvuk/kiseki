// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The JSON-RPC 2.0 envelope Moonraker's clients speak: requests (single
//! or batch), responses, errors and the server's `notify_*`
//! notifications. Pure: no I/O, no shim state.
//!
//! Moonraker's conventions this follows:
//! * `params` must be an object (named parameters); an array is
//!   [`INVALID_PARAMS`].
//! * a request without `id` is a notification: it runs, nothing is sent
//!   back.
//! * a notification from the server always carries a positional `params`
//!   array (omitted when there is no payload).
//! * errors use the JSON-RPC codes where they apply and the HTTP status
//!   otherwise (400, 401, 404, 500, 503), so a client can branch on them
//!   as it does with Moonraker.

use serde_json::{Map, Value, json};

/// Parse error (the message was not JSON).
pub const PARSE_ERROR: i32 = -32700;
/// Not a JSON-RPC request.
pub const INVALID_REQUEST: i32 = -32600;
/// No such method.
pub const METHOD_NOT_FOUND: i32 = -32601;
/// Parameters of the wrong shape.
pub const INVALID_PARAMS: i32 = -32602;

/// An answer that is not a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    /// JSON-RPC code, or an HTTP status.
    pub code: i32,
    /// For people.
    pub message: String,
}

impl RpcError {
    /// An error with a code and a message.
    pub fn new(code: i32, message: impl Into<String>) -> RpcError {
        RpcError {
            code,
            message: message.into(),
        }
    }
    /// `400 Bad Request`.
    pub fn bad(message: impl Into<String>) -> RpcError {
        RpcError::new(400, message)
    }
    /// `404 Not Found`.
    pub fn not_found(message: impl Into<String>) -> RpcError {
        RpcError::new(404, message)
    }
    /// `401 Unauthorized`.
    pub fn unauthorized(message: impl Into<String>) -> RpcError {
        RpcError::new(401, message)
    }
    /// `503 Service Unavailable`: the daemon is not there.
    pub fn unavailable(message: impl Into<String>) -> RpcError {
        RpcError::new(503, message)
    }
    /// `500 Internal Server Error`.
    pub fn internal(message: impl Into<String>) -> RpcError {
        RpcError::new(500, message)
    }
    /// No such method.
    pub fn no_method(name: &str) -> RpcError {
        RpcError::new(METHOD_NOT_FOUND, format!("method not found: {name}"))
    }

    /// The HTTP status line for this error (the JSON-RPC codes become
    /// `400`, except "method not found", which is `404`).
    pub fn status(&self) -> &'static str {
        match self.code {
            METHOD_NOT_FOUND | 404 => "404 Not Found",
            401 => "401 Unauthorized",
            403 => "403 Forbidden",
            409 => "409 Conflict",
            413 => "413 Content Too Large",
            500 => "500 Internal Server Error",
            503 => "503 Service Unavailable",
            _ => "400 Bad Request",
        }
    }

    /// As the JSON-RPC `error` member.
    pub fn to_value(&self) -> Value {
        json!({"code": self.code, "message": self.message})
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

/// The result of a method.
pub type Reply = Result<Value, RpcError>;

/// One request of a message.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The method name (`printer.objects.query`).
    pub method: String,
    /// Named parameters (an empty object when absent).
    pub params: Map<String, Value>,
    /// The id to answer with; `None` for a notification (no answer).
    pub id: Option<Value>,
}

/// What one received message holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// One request.
    One(Result<Call, (Option<Value>, RpcError)>),
    /// A batch; the answers go back as an array.
    Batch(Vec<Result<Call, (Option<Value>, RpcError)>>),
    /// Nothing to answer (an empty batch, or a response from the client).
    Nothing(Option<RpcError>),
}

/// Parse one received text frame.
pub fn parse(text: &str) -> Incoming {
    let v: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            return Incoming::Nothing(Some(RpcError::new(PARSE_ERROR, format!("not JSON: {e}"))));
        }
    };
    match v {
        Value::Array(items) => {
            if items.is_empty() {
                return Incoming::Nothing(Some(RpcError::new(
                    INVALID_REQUEST,
                    "empty batch".to_string(),
                )));
            }
            Incoming::Batch(items.into_iter().map(parse_one).collect())
        }
        Value::Object(ref o) if !o.contains_key("method") && o.contains_key("id") => {
            // A response to something this shim sent (it sends nothing):
            // ignored, as Moonraker ignores an answer it did not ask for.
            Incoming::Nothing(None)
        }
        other => Incoming::One(parse_one(other)),
    }
}

/// One member of a message into a [`Call`].
fn parse_one(v: Value) -> Result<Call, (Option<Value>, RpcError)> {
    let Value::Object(o) = v else {
        return Err((
            None,
            RpcError::new(INVALID_REQUEST, "a request must be an object"),
        ));
    };
    let id = o.get("id").filter(|i| !i.is_null()).cloned();
    let version_ok = o.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
    if !version_ok {
        return Err((
            id,
            RpcError::new(INVALID_REQUEST, "jsonrpc must be \"2.0\""),
        ));
    }
    let Some(method) = o.get("method").and_then(Value::as_str) else {
        return Err((
            id,
            RpcError::new(INVALID_REQUEST, "method must be a string"),
        ));
    };
    let params = match o.get("params") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(p)) => p.clone(),
        Some(_) => {
            return Err((
                id,
                RpcError::new(INVALID_PARAMS, "params must be an object (named)"),
            ));
        }
    };
    Ok(Call {
        method: method.to_string(),
        params,
        id,
    })
}

/// A successful answer.
pub fn result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "result": result, "id": id})
}

/// An error answer (`id` may be `null`).
pub fn error(id: Option<&Value>, e: &RpcError) -> Value {
    json!({
        "jsonrpc": "2.0",
        "error": e.to_value(),
        "id": id.cloned().unwrap_or(Value::Null),
    })
}

/// A `notify_*` notification with positional parameters (`params` is
/// omitted when `params` is empty).
pub fn notify(method: &str, params: Vec<Value>) -> Value {
    if params.is_empty() {
        json!({"jsonrpc": "2.0", "method": method})
    } else {
        json!({"jsonrpc": "2.0", "method": method, "params": params})
    }
}

/// The answer to one call, as the sender should see it (`None`: a
/// notification, which gets none).
pub fn answer(call: &Result<Call, (Option<Value>, RpcError)>, reply: Reply) -> Option<Value> {
    match call {
        Ok(c) => {
            let id = c.id.as_ref()?;
            Some(match reply {
                Ok(v) => result(id, v),
                Err(e) => error(Some(id), &e),
            })
        }
        Err((id, e)) => Some(error(id.as_ref(), e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_needs_named_params() {
        let Incoming::One(Ok(c)) = parse(r#"{"jsonrpc":"2.0","method":"server.info","id":4}"#)
        else {
            panic!("a plain request");
        };
        assert_eq!(c.method, "server.info");
        assert_eq!(c.id, Some(json!(4)));
        assert!(c.params.is_empty(), "absent params are an empty object");

        let Incoming::One(Err((id, e))) =
            parse(r#"{"jsonrpc":"2.0","method":"x","params":[1],"id":"a"}"#)
        else {
            panic!("positional params are refused");
        };
        assert_eq!(id, Some(json!("a")));
        assert_eq!(e.code, INVALID_PARAMS);
    }

    #[test]
    fn a_notification_gets_no_answer() {
        let Incoming::One(ref c) = parse(r#"{"jsonrpc":"2.0","method":"server.info"}"#) else {
            panic!("one request");
        };
        assert!(c.as_ref().is_ok_and(|c| c.id.is_none()));
        assert_eq!(answer(c, Ok(json!("ok"))), None);
    }

    #[test]
    fn errors_carry_the_id_when_there_is_one() {
        assert!(matches!(
            parse("not json"),
            Incoming::Nothing(Some(RpcError {
                code: PARSE_ERROR,
                ..
            }))
        ));
        let Incoming::One(ref c) = parse(r#"{"method":"x","id":9}"#) else {
            panic!("one request");
        };
        let a = answer(c, Ok(Value::Null)).expect("an answer");
        assert_eq!(a["id"], json!(9));
        assert_eq!(a["error"]["code"], json!(INVALID_REQUEST));
    }

    #[test]
    fn a_batch_answers_in_order_and_a_client_response_is_ignored() {
        let Incoming::Batch(calls) = parse(
            r#"[{"jsonrpc":"2.0","method":"a","id":1},{"jsonrpc":"2.0","method":"b"},{"x":1}]"#,
        ) else {
            panic!("a batch");
        };
        assert_eq!(calls.len(), 3);
        let answers: Vec<Value> = calls
            .iter()
            .filter_map(|c| answer(c, Ok(json!("ok"))))
            .collect();
        // The notification has no answer; the malformed member answers
        // with a null id.
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0]["id"], json!(1));
        assert_eq!(answers[1]["id"], Value::Null);
        assert_eq!(parse(r#"{"id":3,"result":"ok"}"#), Incoming::Nothing(None));
    }

    #[test]
    fn a_notification_from_the_server_is_positional() {
        assert_eq!(
            notify("notify_klippy_ready", vec![]),
            json!({"jsonrpc":"2.0","method":"notify_klippy_ready"})
        );
        assert_eq!(
            notify("notify_gcode_response", vec![json!("// hi")]),
            json!({"jsonrpc":"2.0","method":"notify_gcode_response","params":["// hi"]})
        );
    }

    #[test]
    fn statuses_follow_the_code() {
        assert_eq!(RpcError::not_found("x").status(), "404 Not Found");
        assert_eq!(RpcError::no_method("x").status(), "404 Not Found");
        assert_eq!(RpcError::bad("x").status(), "400 Bad Request");
        assert_eq!(
            RpcError::new(INVALID_PARAMS, "x").status(),
            "400 Bad Request"
        );
        assert_eq!(
            RpcError::unavailable("x").status(),
            "503 Service Unavailable"
        );
    }
}
