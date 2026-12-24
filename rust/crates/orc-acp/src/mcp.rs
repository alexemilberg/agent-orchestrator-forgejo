//! Tool servers (MCP) an agent starts for its session.

use std::path::PathBuf;

use serde_json::{Value, json};

/// An MCP server on stdio, the transport every ACP agent supports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub command: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// The `mcpServers` of `session/new`, `session/load` and `session/resume`.
pub(crate) fn wire(servers: &[McpServer]) -> Value {
    servers
        .iter()
        .map(|s| {
            let env: Vec<Value> = s
                .env
                .iter()
                .map(|(name, value)| json!({ "name": name, "value": value }))
                .collect();
            json!({ "name": s.name, "command": s.command.to_string_lossy(), "args": s.args, "env": env })
        })
        .collect()
}
