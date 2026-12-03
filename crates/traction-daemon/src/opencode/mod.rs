//! The OpenCode Adapter.
//!
//! - [`plugin`]: the posts of the Traction OpenCode plugin (V1 and V2),
//!   mapped to at most one content-free Traction Event each, plus Session
//!   Pause. The route path and the event-id helpers (shared with the
//!   `opencode.db` poller) live there.

pub mod plugin;
