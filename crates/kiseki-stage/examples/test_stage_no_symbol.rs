// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//! A shared library that is no stage (tests).
#![allow(unsafe_code, missing_docs)]

// SAFETY: a name of its own.
#[unsafe(no_mangle)]
extern "C" fn kiseki_test_no_stage() {}
