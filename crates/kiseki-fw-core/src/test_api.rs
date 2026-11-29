// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Test-only entry points that used to be private `Device` methods: each
//! goes through the request path (`Device::handle`) and returns the
//! decoded reply, so tests exercise the routing to the owning core.

use crate::*;
extern crate std;
use std::vec::Vec;

struct Cap(Vec<Vec<u8>>, [u8; 512]);

impl Outbox for Cap {
    fn grant(&mut self) -> Result<&mut [u8], OutboxFull> {
        Ok(&mut self.1)
    }
    fn commit(&mut self, len: usize) {
        let v = self.1[..len].to_vec();
        self.0.push(v);
    }
}

impl<H: Hal, const M: usize, const Q: usize, const P: usize> Device<H, M, Q, P> {
    fn call<B: Serialize, R: serde::de::DeserializeOwned>(
        &mut self,
        req: WireKey,
        resp: WireKey,
        body: &B,
    ) -> R {
        let mut buf = [0u8; 512];
        let n = encode(&mut buf, req, 1, body).expect("encode");
        let mut c = Cap(Vec::new(), [0; 512]);
        self.l.not_host = true;
        self.handle(&buf[..n], &mut c);
        self.l.not_host = false;
        for m in &c.0 {
            let (h, b) = split(m).expect("split");
            if h.key == resp {
                return decode(b).expect("decode");
            }
        }
        panic!("no reply");
    }
    pub(crate) fn motor_enable(&mut self, r: MotorEnable) -> EnableResult {
        self.call(MotorEnableEp::REQ_ID, MotorEnableEp::RESP_ID, &r)
    }
    pub(crate) fn configure_input(&mut self, r: InputConfig) -> InputConfigResult {
        self.call(InputConfigEp::REQ_ID, InputConfigEp::RESP_ID, &r)
    }
    pub(crate) fn trigger_arm(&mut self, r: TriggerArm) -> ArmResult {
        self.call(TriggerArmEp::REQ_ID, TriggerArmEp::RESP_ID, &r)
    }
    pub(crate) fn group_join(&mut self, r: GroupJoin) -> JoinResult {
        self.call(GroupJoinEp::REQ_ID, GroupJoinEp::RESP_ID, &r)
    }
    pub(crate) fn schedule_toggle(&mut self, r: ScheduleToggle) -> ToggleResult {
        self.call(ScheduleToggleEp::REQ_ID, ScheduleToggleEp::RESP_ID, &r)
    }
    pub(crate) fn group_disarm(&mut self, r: GroupRef) -> DisarmAck {
        self.call(GroupDisarmEp::REQ_ID, GroupDisarmEp::RESP_ID, &r)
    }
    pub(crate) fn position(&self, motor: u8) -> PositionResult {
        self.m.position(&self.hal, motor)
    }
    pub(crate) fn cfg_mut(&mut self) -> &mut Config {
        &mut self.l.cfg
    }
    pub(crate) fn host_limit_ticks(&self) -> Option<u64> {
        self.h.host_limit()
    }
}
