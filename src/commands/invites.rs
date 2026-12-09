//! TODO(port): commands not yet ported.

use crate::ctx::Ctx;
use crate::error::Result;
use clap::{ArgMatches, Command};

pub fn commands() -> Vec<(&'static str, Command)> {
    vec![]
}

pub fn dispatch(_ctx: &mut Ctx, _group: &str, _sub: &str, _m: &ArgMatches) -> Option<Result<()>> {
    None
}
