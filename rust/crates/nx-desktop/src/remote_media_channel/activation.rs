//! Activation and session ownership are kept in `SessionAuthority` in `mod.rs`.
//! This boundary documents that activation receipts are channel-owned and keeps
//! platform-specific activation helpers out of frame delivery code.
