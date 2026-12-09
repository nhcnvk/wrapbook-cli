//! wrapbook-cli: worker-side CLI for Wrapbook (timecards, kit/box fees, allowances, pay, tax documents).
//! The binary is a thin `main.rs`; everything lives in this library so tests can reach the parsers.

pub mod error;

pub mod backend;
pub mod cdp;
pub mod cli;
pub mod commands;
pub mod core;
pub mod ctx;
pub mod html;
pub mod login;
pub mod mcp;
pub mod repl;
pub mod session;
