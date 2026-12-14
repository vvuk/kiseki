// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one rule for a write whose board identity is NOT checked, shared by
//! every flash method (user decision 2026-12-02): when the user named the
//! target with its flag (`--probe`, `--usb-path`, `--uf2-dir`, `--port`)
//! AND gave `--yes`, the write goes ahead without a question, on a
//! terminal or not; otherwise a terminal is asked, and without a terminal
//! the write is refused before anything is touched, naming the flags.
//!
//! The caller prints the notice (what is about to be written and that the
//! identity is not checked) before calling this, whichever way it is
//! answered; the question itself is the short `Continue? [y/N]`
//! ([`go_ahead`]). This rule is only about identity: an unknown board state
//! (`--accept-unknown-state`) and the energised-board refusals are not
//! answered here.

use crate::Failure;
use crate::env::Env;
use kiseki_term::Message;

/// How an unchecked identity was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unchecked {
    /// The naming flag and `--yes` answered it: no question.
    ByFlags,
    /// A terminal is there and the question must be asked (the caller asks
    /// it, alone or together with other questions, through [`ask`]).
    Ask,
}

/// The one question the tool asks before it writes, whatever the reason:
/// the lines above it say what is about to happen.
pub(crate) fn go_ahead(env: &mut dyn Env) -> bool {
    env.confirm("Continue?")
}

/// The decision for an unchecked identity. `named`: the naming flag was
/// given; `naming`: how to name the target (e.g. `--probe VID:PID:SERIAL`);
/// `question`: what is not checked, named in the refusal.
pub(crate) fn decide(
    env: &mut dyn Env,
    yes: bool,
    named: bool,
    naming: &str,
    name: &str,
    question: &str,
) -> Result<Unchecked, Failure> {
    if yes && named {
        env.line(&format!("--yes with {naming}: continuing"));
        return Ok(Unchecked::ByFlags);
    }
    if env.interactive() {
        return Ok(Unchecked::Ask);
    }
    Err(Failure::refused(
        Message::error(format!(
            "{name}: identity not checked ({question}) and no terminal to ask"
        ))
        .help(format!("run it on a terminal, or with {naming} --yes")),
    ))
}

/// [`decide`], with the question asked here when it must be: the caller
/// has printed the yellow notice, this asks `Continue?`.
pub(crate) fn ask(
    env: &mut dyn Env,
    yes: bool,
    named: bool,
    naming: &str,
    name: &str,
    question: &str,
) -> Result<(), Failure> {
    match decide(env, yes, named, naming, name, question)? {
        Unchecked::ByFlags => Ok(()),
        Unchecked::Ask => {
            if go_ahead(env) {
                Ok(())
            } else {
                Err(Failure::refused("not confirmed"))
            }
        }
    }
}
