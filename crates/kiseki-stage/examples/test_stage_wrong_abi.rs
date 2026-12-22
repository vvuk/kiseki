// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//! A stage library as another version of the ABI would have it (tests).
#![allow(unsafe_code, missing_docs)]

// SAFETY: the name is the stage ABI's; nothing else in here defines it.
#[unsafe(no_mangle)]
extern "C" fn kiseki_stage_motor_offset_v1() -> *const u32 {
    // Aligned as the table of functions is.
    #[repr(align(16))]
    struct Table([u32; 2]);
    static ALIGNED: Table = Table([99, 8]);
    ALIGNED.0.as_ptr()
}
