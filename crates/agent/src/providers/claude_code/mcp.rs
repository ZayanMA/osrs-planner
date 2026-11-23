//! Our tools as an "sdk" MCP server: the Agent SDK's `createSdkMcpServer`, spoken over the CLI's
//! control protocol. Claude Code sends each MCP JSON-RPC message for the server to its host as a
//! `control_request` with subtype `mcp_message` on stdout, and the host answers with a
//! `control_response` carrying `{ mcp_response: <JSON-RPC response> }` on stdin. This module
//! builds those JSON-RPC responses the way the SDK's in-process `McpServer` does; `tools/call` is
//! the one method that needs the [`ToolRunner`], so the caller runs it and uses
//! [`tool_call_result`] for the reply.

use crate::tool_api::{ToolResult, ToolSpec};
use serde_json::{Value, json};

/// `createSdkMcpServer({ name: "osrs", version: "0.1.0" })`. The CLI names the tools
/// `mcp__osrs__<name>` from this.
pub const SERVER_NAME: &str = "osrs";
const SERVER_VERSION: &str = "0.1.0";

/// The MCP versions the SDK's server accepts; anything else is answered with the latest, as the
/// MCP SDK's `Server` does for a version it doesn't know.
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &[
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];

/// What to do with one MCP message from the CLI.
pub enum Handled {
    /// Answer straight away with this JSON-RPC response.
    Reply(Value),
    /// A `tools/call` for a tool we offer: run it, then answer with [`tool_call_result`].
    CallTool {
        id: Value,
        name: String,
        args: Value,
    },
}

/// `tools/list`'s entries, as the SDK's `McpServer` lists a tool registered with `tool(name,
/// description, shape, handler, { annotations: { readOnlyHint: !t.writes } })`.
pub fn tool_entries(specs: &[ToolSpec]) -> Vec<Value> {
    specs
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "inputSchema": t.input_schema,
                "annotations": { "readOnlyHint": t.read_only },
                "execution": { "taskSupport": "forbidden" },
            })
        })
        .collect()
}

pub fn handle(message: &Value, specs: &[ToolSpec]) -> Handled {
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    let Some(id) = message.get("id").cloned() else {
        // A notification (`notifications/initialized`, say) has no reply in MCP, but the control
        // protocol still wants a response to the control request; the SDK sends this one.
        return Handled::Reply(json!({ "jsonrpc": "2.0", "result": {}, "id": 0 }));
    };
    let ok =
        |result: Value| Handled::Reply(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    match method {
        "initialize" => {
            let requested = message
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("");
            let version = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                SUPPORTED_PROTOCOL_VERSIONS[0]
            };
            ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": true } },
                "serverInfo": { "name": SERVER_NAME, "version": SERVER_VERSION },
            }))
        }
        "ping" => ok(json!({})),
        "tools/list" => ok(json!({ "tools": tool_entries(specs) })),
        "tools/call" => {
            let name = message
                .pointer("/params/name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if !specs.iter().any(|t| t.name == name) {
                // The MCP SDK's `McpServer` turns its own "not found" error into a tool error
                // result rather than a JSON-RPC error.
                return ok(error_result(&format!(
                    "MCP error -32602: Tool {name} not found"
                )));
            }
            let args = message
                .pointer("/params/arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            Handled::CallTool { id, name, args }
        }
        _ => Handled::Reply(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": "Method not found" },
        })),
    }
}

/// The handler's `{ content: [{ type: "text", text: result.output }], isError: !result.ok }`.
pub fn tool_call_result(id: Value, result: &ToolResult) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{ "type": "text", "text": result.output }],
            "isError": !result.ok,
        },
    })
}

fn error_result(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn specs() -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "ping".into(),
            description: "Returns pong.".into(),
            input_schema: json!({ "type": "object", "properties": {} }),
            read_only: true,
        }]
    }

    fn reply(h: Handled) -> Value {
        match h {
            Handled::Reply(v) => v,
            Handled::CallTool { .. } => panic!("expected a reply"),
        }
    }

    #[test]
    fn initialize_echoes_a_supported_version() {
        // As recorded from Claude Code 2.1.310.
        let msg = json!({"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"claude-code","version":"2.1.310"}},"jsonrpc":"2.0","id":0});
        let r = reply(handle(&msg, &specs()));
        assert_eq!(r["id"], 0);
        assert_eq!(r["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(r["result"]["serverInfo"]["name"], "osrs");
        let msg = json!({"method":"initialize","params":{"protocolVersion":"2099-01-01"},"jsonrpc":"2.0","id":0});
        assert_eq!(
            reply(handle(&msg, &specs()))["result"]["protocolVersion"],
            "2025-11-25"
        );
    }

    #[test]
    fn notifications_get_the_sdks_placeholder_reply() {
        let msg = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        assert_eq!(
            reply(handle(&msg, &specs())),
            json!({"jsonrpc":"2.0","result":{},"id":0})
        );
    }

    #[test]
    fn lists_tools_with_read_only_hint() {
        let msg = json!({"method":"tools/list","jsonrpc":"2.0","id":1});
        let r = reply(handle(&msg, &specs()));
        assert_eq!(r["result"]["tools"][0]["name"], "ping");
        assert_eq!(r["result"]["tools"][0]["annotations"]["readOnlyHint"], true);
        assert_eq!(r["result"]["tools"][0]["inputSchema"]["type"], "object");
    }

    #[test]
    fn calls_known_tools_and_rejects_unknown_ones() {
        let msg = json!({"method":"tools/call","params":{"name":"ping","arguments":{"a":1}},"jsonrpc":"2.0","id":2});
        match handle(&msg, &specs()) {
            Handled::CallTool { id, name, args } => {
                assert_eq!(id, 2);
                assert_eq!(name, "ping");
                assert_eq!(args, json!({"a":1}));
            }
            Handled::Reply(_) => panic!("expected a call"),
        }
        let msg = json!({"method":"tools/call","params":{"name":"nope"},"jsonrpc":"2.0","id":3});
        let r = reply(handle(&msg, &specs()));
        assert_eq!(r["result"]["isError"], true);
        let msg = json!({"method":"resources/list","jsonrpc":"2.0","id":4});
        assert_eq!(reply(handle(&msg, &specs()))["error"]["code"], -32601);
    }
}
