//! Command modules. Each one owns its own commands and plugs into the shared groups:
//!
//! - `commands()` returns `(group, subcommand)` pairs, e.g. `("allowance", Command::new("add"))`.
//!   Group names and their help text live in `cli.rs` (`GROUPS`).
//! - `dispatch(ctx, group, sub, matches)` runs a command and returns `None` if it isn't this module's.
//!
//! Commands print through `ctx.emit(&value, |v| human...)` and return `Err` for failures; `main` turns
//! errors into `{"error", "message"}` (with --json) and the exit code.

use crate::ctx::Ctx;
use crate::error::Result;
use clap::{ArgMatches, Command};

pub mod account;
pub mod allowances;
pub mod core;
pub mod debug;
pub mod earnings;
pub mod invites;
pub mod invoices;
pub mod onboarding;

type CommandsFn = fn() -> Vec<(&'static str, Command)>;
type DispatchFn = fn(&mut Ctx, &str, &str, &ArgMatches) -> Option<Result<()>>;

pub const MODULES: &[(CommandsFn, DispatchFn)] = &[
    (core::commands, core::dispatch),
    (allowances::commands, allowances::dispatch),
    (earnings::commands, earnings::dispatch),
    (account::commands, account::dispatch),
    (invoices::commands, invoices::dispatch),
    (invites::commands, invites::dispatch),
    (onboarding::commands, onboarding::dispatch),
    (debug::commands, debug::dispatch),
];
