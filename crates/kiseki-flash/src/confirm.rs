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
//! The caller prints the notice (what is about to be written, where, and
//! that the identity is not checked) before calling this, whichever way it
//! is answered. This rule is only about identity: an unknown board state
//! (`--accept-unknown-state`) and the energised-board refusals are not
//! answered here.

use crate::Failure;
use crate::env::Env;

/// How an unchecked identity was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unchecked {
    /// The naming flag and `--yes` answered it: no question.
    ByFlags,
    /// A terminal is there and the question must be asked (the caller asks
    /// it, alone or together with other questions, through [`ask`]).
    Ask,
}

/// The decision for an unchecked identity. `named`: the naming flag was
/// given; `naming`: how to name the target (e.g. `--probe VID:PID:SERIAL`);
/// `question`: what would be asked, quoted in the refusal.
pub(crate) fn decide(
    env: &mut dyn Env,
    yes: bool,
    named: bool,
    naming: &str,
    name: &str,
    question: &str,
) -> Result<Unchecked, Failure> {
    if yes && named {
        env.say(&format!(
            "--yes with {naming}: taken as the answer (the identity is not checked; the named target is written)"
        ));
        return Ok(Unchecked::ByFlags);
    }
    if env.interactive() {
        return Ok(Unchecked::Ask);
    }
    Err(Failure::refused(format!(
        "{name}: the identity is not checked and there is no terminal to ask: {question}\n\
         Run it interactively, or with {naming} --yes. Nothing was touched"
    )))
}

/// [`decide`], with the question asked here when it must be.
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
            if env.ask(question) {
                Ok(())
            } else {
                Err(Failure::refused("not confirmed; nothing was touched"))
            }
        }
    }
}
