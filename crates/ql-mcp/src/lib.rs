//! MCP client for `qwenlake mcp`: connect to a server only for the operations a task needs,
//! then disconnect. Untrusted servers need the user's approval for every call (through the
//! running qwenlake's UI; refused without it); tool definitions are pinned on first use.

pub mod approval;
pub mod client;
pub mod config;
pub mod trust;
