//! Hand-written MCP server over stdio (票 #106).
//!
//! Transport: line-delimited JSON-RPC 2.0 — one JSON object per line on stdin,
//! one response per line on stdout. No framing headers, no third-party MCP
//! crate (the workspace vendors none), no async runtime: a request is handled
//! synchronously before the next line is read.
//!
//! Supported methods: `initialize`, `tools/list`, `tools/call`, plus the
//! `notifications/*` family (ignored, as required by the MCP lifecycle).
//! Exposed tools are read-only: `search`, `preview`, `stats`, `failures`.
//! There is deliberately no scan/index trigger.

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use crate::error::Error;
use crate::ops;
use crate::params::{FailuresParams, PreviewParams, SearchParams};
use rstxt_core::agent_api::DataPaths;

const PROTOCOL_VERSION: &str = "2024-11-05";

/// Serve until stdin closes.
pub fn serve<R: BufRead, W: Write>(input: R, output: W) {
    serve_with(input, output, None);
}

/// Testable core: `pinned` fixes the data directory (unit tests); `None`
/// re-resolves per request so a relocated data dir is picked up live.
fn serve_with<R: BufRead, W: Write>(
    input: R,
    mut output: W,
    pinned: Option<DataPaths>,
) {
    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let paths = pinned.clone().unwrap_or_else(DataPaths::resolve);
        if let Some(response) = handle_line(&line, &paths) {
            let encoded = serde_json::to_string(&response)
                .unwrap_or_else(|_| r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"serialize failed"}}"#.to_string());
            let _ = writeln!(output, "{encoded}");
            let _ = output.flush();
        }
    }
}

fn handle_line(line: &str, paths: &DataPaths) -> Option<Value> {
    let request: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(_) => {
            return Some(error_response(
                Value::Null,
                -32700,
                "Parse error: line is not valid JSON",
            ))
        }
    };
    let object = match request.as_object() {
        Some(object) => object,
        None => {
            return Some(error_response(
                Value::Null,
                -32600,
                "Invalid Request: expected a JSON object",
            ))
        }
    };

    let id = object.get("id").cloned();
    let is_notification = id.is_none();
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return if is_notification {
            None
        } else {
            Some(error_response(
                id.unwrap_or(Value::Null),
                -32600,
                "Invalid Request: jsonrpc must be \"2.0\"",
            ))
        };
    }

    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return if is_notification {
            None
        } else {
            Some(error_response(
                id.unwrap_or(Value::Null),
                -32600,
                "Invalid Request: missing method",
            ))
        };
    };

    let params = object.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL_VERSION);
            respond(
                id,
                Ok(json!({
                    "protocolVersion": requested,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": {
                        "name": "rstxt-agent",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "instructions": "Read-only search/preview/stats/failures over the rsTxtSearcher index. No scan trigger is exposed.",
                })),
                is_notification,
            )
        }
        // Lifecycle notifications: acknowledged by silence.
        "notifications/initialized"
        | "notifications/cancelled"
        | "notifications/roots/list_changed"
        | "initialized" => None,
        "ping" => respond(id, Ok(json!({})), is_notification),
        "tools/list" => respond(id, Ok(json!({ "tools": tool_list() })), is_notification),
        "tools/call" => respond(id, tools_call(&params, paths), is_notification),
        other => {
            if is_notification {
                None
            } else {
                Some(error_response(
                    id.unwrap_or(Value::Null),
                    -32601,
                    &format!("Method not found: {other}"),
                ))
            }
        }
    }
}

/// Build the JSON-RPC envelope; notifications (no id) get no response at all.
/// `Err` carries a ready-made error object (`code` + `message`).
fn respond(
    id: Option<Value>,
    outcome: Result<Value, Value>,
    is_notification: bool,
) -> Option<Value> {
    if is_notification {
        return None;
    }
    let id = id.unwrap_or(Value::Null);
    match outcome {
        Ok(result) => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        })),
        Err(error) => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": error,
        })),
    }
}

fn tools_call(params: &Value, paths: &DataPaths) -> Result<Value, Value> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| error_object(-32602, "Invalid params: missing tool name"))?;
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let outcome: Result<Value, Error> = match name {
        "search" => deserialize::<SearchParams>(arguments)
            .and_then(|params| ops::search(paths, &params))
            .and_then(to_value),
        "preview" => deserialize::<PreviewParams>(arguments)
            .and_then(|params| ops::preview(paths, &params))
            .and_then(to_value),
        "stats" => ops::stats(paths).and_then(to_value),
        "failures" => deserialize::<FailuresParams>(arguments)
            .and_then(|params| ops::failures(paths, &params))
            .and_then(to_value),
        other => {
            return Err(error_object(
                -32602,
                &format!("Invalid params: unknown tool '{other}'"),
            ))
        }
    };

    match outcome {
        Ok(value) => match serde_json::to_string_pretty(&value) {
            Ok(text) => Ok(json!({
                "content": [{ "type": "text", "text": text }],
            })),
            Err(e) => Err(error_object(
                -32603,
                &format!("Internal error: {e}"),
            )),
        },
        Err(Error::Usage(message)) => Err(error_object(
            -32602,
            &format!("Invalid params: {message}"),
        )),
        Err(error) => Err(error_object(
            -32603,
            &format!("{}: {}", error.code(), error.message()),
        )),
    }
}

fn deserialize<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|e| Error::usage(format!("Invalid params: {e}")))
}

fn to_value<T: serde::Serialize>(value: T) -> Result<Value, Error> {
    serde_json::to_value(value).map_err(|e| Error::runtime("serialize_failed", e.to_string()))
}

fn error_object(code: i64, message: &str) -> Value {
    json!({ "code": code, "message": message })
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

fn tool_list() -> Vec<Value> {
    vec![
        json!({
            "name": "search",
            "description": "Full-text search over the indexed files. Same query syntax and modes as the desktop UI. Result filters and sorting are applied client-side; page with offset/limit.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Query string (same grammar as the UI: & | ! ( ) \"...\"; empty is rejected)." },
                    "mode": { "type": "string", "enum": ["precise", "fuzzy"], "default": "precise" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20000, "default": 20 },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 },
                    "sort": {
                        "type": "object",
                        "properties": {
                            "key": { "type": "string", "enum": ["name", "path", "category", "mtime", "size"] },
                            "asc": { "type": "boolean", "default": false }
                        },
                        "required": ["key"],
                        "additionalProperties": false
                    },
                    "filters": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "File name substring, case-insensitive." },
                            "path": { "type": "string", "description": "Full path substring, case-insensitive." },
                            "groups": {
                                "type": "array",
                                "items": { "type": "string", "enum": ["document", "sheet", "image", "other"] }
                            },
                            "exts": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Extensions, with or without the leading dot."
                            },
                            "time": { "type": "string", "enum": ["today", "yesterday", "60d"] },
                            "after": { "type": "string", "description": "YYYY-MM-DD local day, inclusive." },
                            "before": { "type": "string", "description": "YYYY-MM-DD local day, inclusive." },
                            "min_size": { "type": "integer", "description": "Bytes, inclusive." },
                            "max_size": { "type": "integer", "description": "Bytes, inclusive." }
                        }
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "preview",
            "description": "Read a file preview. Plain text/code/csv is read from disk in 256 KiB chunks (follow next_offset); pdf/docx/pptx/xlsx/xls return the indexed extract; unreadable or non-UTF-8 files fall back to the index snapshot and say why.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Indexed absolute path." },
                    "offset": { "type": "integer", "minimum": 0, "description": "Byte offset of the next disk chunk." }
                },
                "required": ["path"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "stats",
            "description": "Registry totals: indexed/failed files, unsupported coverage, category and failure-reason breakdowns. Read-only; never runs a scan.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "failures",
            "description": "Why files are not searchable: five groups (parse, encrypted, archive, image, other) derived from the extraction-failure and unsupported-format ledgers — the same groups the UI panel shows. Pass group to include the path drilldown for one group.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20000, "default": 50 },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 },
                    "group": { "type": "string", "enum": ["parse", "encrypted", "archive", "image", "other"], "description": "Group to drill into (path-ordered rows, failure rows carry reason/detail/failed_at, coverage rows carry seen_at)." }
                },
                "additionalProperties": false
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn round_trip(lines: &[&str]) -> Vec<Value> {
        let input = format!("{}\n", lines.join("\n"));
        let mut output = Vec::new();
        serve_with(
            Cursor::new(input.into_bytes()),
            &mut output,
            Some(DataPaths::at("/nonexistent-rstxt-agent-test")),
        );
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn initialize_echoes_the_client_protocol_and_advertises_tools() {
        let replies = round_trip(&[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        ]);
        assert_eq!(replies.len(), 1, "notification must not be answered");
        assert_eq!(replies[0]["id"], 1);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(replies[0]["result"]["serverInfo"]["name"], "rstxt-agent");
        assert_eq!(replies[0]["result"]["capabilities"]["tools"]["listChanged"], false);
    }

    #[test]
    fn tools_list_exposes_exactly_the_four_read_only_tools() {
        let replies = round_trip(&[
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        ]);
        let tools = replies[0]["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["search", "preview", "stats", "failures"]);
        assert!(tools
            .iter()
            .all(|t| t["inputSchema"]["type"] == "object"));
    }

    #[test]
    fn unknown_methods_and_tools_are_jsonrpc_errors() {
        let replies = round_trip(&[
            r#"{"jsonrpc":"2.0","id":"a","method":"resources/list"}"#,
            r#"{"jsonrpc":"2.0","id":"b","method":"tools/call","params":{"name":"scan","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":"c","method":"tools/call","params":{"name":"stats"}}"#,
        ]);
        assert_eq!(replies[0]["error"]["code"], -32601);
        assert_eq!(replies[1]["error"]["code"], -32602);
        assert!(replies[1]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown tool"));
        // stats is valid but the pinned data dir does not exist → runtime error.
        assert_eq!(replies[2]["error"]["code"], -32603);
        assert!(replies[2]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("data_unavailable"));
    }

    #[test]
    fn parse_errors_and_invalid_envelopes_use_the_rfc_codes() {
        let replies = round_trip(&[
            "{not json",
            r#"{"jsonrpc":"1.0","id":4,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":5}"#,
        ]);
        assert_eq!(replies[0]["error"]["code"], -32700);
        assert_eq!(replies[0]["id"], Value::Null);
        assert_eq!(replies[1]["error"]["code"], -32600);
        assert_eq!(replies[2]["error"]["code"], -32600);
    }

    #[test]
    fn search_rejects_bad_arguments_before_touching_the_index() {
        let replies = round_trip(&[
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"search","arguments":{"query":"x","mode":"regex"}}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"search","arguments":{}}}"#,
        ]);
        assert_eq!(replies[0]["error"]["code"], -32602);
        assert!(replies[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown mode"));
        assert_eq!(replies[1]["error"]["code"], -32602);
    }

    #[test]
    fn blank_lines_are_ignored() {
        let replies = round_trip(&["", "   ", r#"{"jsonrpc":"2.0","id":8,"method":"ping"}"#]);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["result"], json!({}));
    }
}
