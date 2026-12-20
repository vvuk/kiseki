// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Schema file support (std): dump to / load from JSON.
use crate::*;
use postcard_schema::schema::owned::OwnedNamedType;
use serde::{Deserialize, Serialize};

/// One message entry in a schema file.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct MessageEntry {
    /// Path.
    pub path: String,
    /// Assigned 1-byte wire key.
    pub id: u8,
    /// Full 8-byte postcard-rpc schema key (path + type schema).
    pub key: [u8; 8],
    /// Type schema.
    pub ty: OwnedNamedType,
}

/// One endpoint entry.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct EndpointEntry {
    /// Request.
    pub request: MessageEntry,
    /// Response.
    pub response: MessageEntry,
}

/// The whole schema file.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SchemaFile {
    /// [`SCHEMA_HASH`].
    pub schema_hash: u64,
    /// [`PROTOCOL_VERSION`].
    pub protocol_version: u16,
    /// [`crate::SEMANTIC_REVISION`] (0 in files written before it existed).
    #[serde(default)]
    pub semantic_revision: u16,
    /// Endpoints.
    pub endpoints: Vec<EndpointEntry>,
    /// Device -> host topics.
    pub topics_out: Vec<MessageEntry>,
    /// Host -> device topics.
    #[serde(default)]
    pub topics_in: Vec<MessageEntry>,
}

fn msg<T: Schema + ?Sized>(path: &str, id: WireKey, key: Key) -> MessageEntry {
    MessageEntry {
        path: path.into(),
        id: id.0,
        key: key.to_bytes(),
        ty: T::SCHEMA.into(),
    }
}

fn ep<E: EndpointId>() -> EndpointEntry {
    EndpointEntry {
        request: msg::<E::Request>(E::PATH, E::REQ_ID, E::REQ_KEY),
        response: msg::<E::Response>(E::PATH, E::RESP_ID, E::RESP_KEY),
    }
}

fn tp<T: TopicId>() -> MessageEntry {
    msg::<T::Message>(T::PATH, T::TOPIC_ID, T::TOPIC_KEY)
}

impl SchemaFile {
    /// Build the schema of this crate.
    pub fn current() -> Self {
        let s = Self {
            schema_hash: SCHEMA_HASH,
            protocol_version: PROTOCOL_VERSION,
            semantic_revision: crate::SEMANTIC_REVISION,
            endpoints: vec![
                ep::<Identify>(),
                ep::<GetClock>(),
                ep::<HostAliveEp>(),
                ep::<ScheduleToggleEp>(),
                ep::<ConfigureSensor>(),
                ep::<StartStream>(),
                ep::<Enqueue>(),
                ep::<EnqueueEnd>(),
                ep::<Position>(),
                ep::<HaltEp>(),
                ep::<ClearFaultEp>(),
                ep::<GroupJoinEp>(),
                ep::<TriggerArmEp>(),
                ep::<GroupDisarmEp>(),
                ep::<GroupListEp>(),
                ep::<InputReadEp>(),
                ep::<MotorEnableEp>(),
                ep::<DriverInfoEp>(),
                ep::<DriverRegEp>(),
                ep::<DriverConfiguredEp>(),
                ep::<HostTimeoutEp>(),
                ep::<BootloaderEnterEp>(),
                ep::<ChipIdEp>(),
                ep::<SystemInfoEp>(),
                ep::<InputConfigEp>(),
                ep::<TimingEp>(),
                ep::<LinkStatsEp>(),
                ep::<Describe>(),
                ep::<ThermalInfoEp>(),
                ep::<HeaterConfigEp>(),
                ep::<PwmConfigEp>(),
                ep::<EddyProbeConfigEp>(),
                ep::<EddyProbeStreamEp>(),
                ep::<EddyProbeStatsEp>(),
                ep::<LoadCellConfigEp>(),
                ep::<LoadCellStreamEp>(),
                ep::<LedInfoEp>(),
                ep::<AccelConfigEp>(),
                ep::<AccelStreamEp>(),
                ep::<MotorGroupSetEp>(),
                ep::<MotorGroupGetEp>(),
            ],
            topics_out: vec![
                tp::<FaultTopic>(),
                tp::<CreditTopic>(),
                tp::<SensorTopic>(),
                tp::<TriggeredTopic>(),
                tp::<TriggerAliveTopic>(),
                tp::<GroupStoppedTopic>(),
                tp::<ThermalTopic>(),
                tp::<EddyProbeTopic>(),
                tp::<LoadCellTopic>(),
                tp::<AccelTopic>(),
            ],
            topics_in: vec![
                tp::<GroupStopTopic>(),
                tp::<GroupAliveTopic>(),
                tp::<HeaterSetTopic>(),
                tp::<PwmSetTopic>(),
                tp::<LedWriteTopic>(),
            ],
        };
        debug_assert_eq!(s.endpoints.len(), ENDPOINTS.len());
        s
    }

    /// Serialize as pretty JSON.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Parse from JSON.
    pub fn from_json(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }

    /// Recompute the hash from the keys/paths in this file (detects edits).
    pub fn recompute_hash(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut upd = |b: &[u8]| {
            for x in b {
                h ^= u64::from(*x);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        upd(&self.protocol_version.to_le_bytes());
        if self.semantic_revision != 0 {
            upd(b"semantic-revision");
            upd(&self.semantic_revision.to_le_bytes());
        }
        for e in &self.endpoints {
            for m in [&e.request, &e.response] {
                upd(m.path.as_bytes());
                upd(&[m.id]);
                upd(&m.key);
            }
        }
        for m in self.topics_out.iter().chain(&self.topics_in) {
            upd(m.path.as_bytes());
            upd(&[m.id]);
            upd(&m.key);
        }
        h
    }

    /// File name convention: `kiseki-schema-<hash>.json`.
    pub fn file_name(hash: u64) -> String {
        format!("kiseki-schema-{hash:016x}.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_hash() {
        let s = SchemaFile::current();
        assert_eq!(s.recompute_hash(), SCHEMA_HASH);
        let j = s.to_json().unwrap();
        assert_eq!(SchemaFile::from_json(&j).unwrap(), s);
        // The file lists the declarations in declaration order.
        assert_eq!(s.endpoints.len(), ENDPOINTS.len());
        for (e, d) in s.endpoints.iter().zip(ENDPOINTS) {
            assert_eq!((e.request.path.as_str(), e.request.id), (d.path, d.id.0));
        }
        for (t, d) in s
            .topics_out
            .iter()
            .zip(TOPICS_OUT)
            .chain(s.topics_in.iter().zip(TOPICS_IN))
        {
            assert_eq!((t.path.as_str(), t.id), (d.path, d.id.0));
        }
        assert_eq!(s.topics_out.len(), TOPICS_OUT.len());
        assert_eq!(s.topics_in.len(), TOPICS_IN.len());
        for e in &s.endpoints {
            assert_eq!(
                Key::for_owned_schema_path(&e.request.path, &e.request.ty).to_bytes(),
                e.request.key
            );
        }
    }
}
