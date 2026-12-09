//! Wrapbook domain logic: page parsers (pure), live reads, and form-filling write paths.
//! Parsers return `serde_json::Value` with the same keys, order and types as the Python version.

// Agent A
pub mod documents;
pub mod importers;
pub mod kit;
pub mod parse;
pub mod projects;
pub mod status;
pub mod timecard;
pub mod writes;
// Agent B
pub mod allowances;
pub mod earnings;
// Agent C
pub mod account;
pub mod invites;
pub mod invoices;
pub mod onboarding;
