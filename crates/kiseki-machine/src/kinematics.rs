// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Kinematics: the [`KinematicsModel`] trait, the [`Kinematics`] enum the
//! machine holds and the linear implementation, defined in
//! [`kiseki_config::kinematics`] (so that config validation can share the
//! one copy of the rows; it still uses `Role::row()` until slice 4, K-592)
//! and re-exported here so machine paths stay
//! `kiseki_machine::kinematics::…`. Design:
//! `docs/kinematics-trait-proposal.md`.

pub use kiseki_config::kinematics::*;
