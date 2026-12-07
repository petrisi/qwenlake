//! MCP client for `qwenlake mcp`: connect to a server only for the operations a task needs,
//! then disconnect. Untrusted servers need the user's approval for every call (through the
//! running qwenlake's UI, or a human's own terminal); tool definitions are pinned on first use.

pub mod ancestry;
pub mod approval;
pub mod client;
pub mod config;
pub mod trust;
