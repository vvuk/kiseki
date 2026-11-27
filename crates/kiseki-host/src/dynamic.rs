// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Call a device endpoint by path with dynamic (JSON) values, using only a
//! dumped schema file — no compiled-in knowledge of the message types.
//!
//! JSON mapping (serde_json-like, externally tagged): structs are objects,
//! tuples/arrays are arrays, `Option` is `null` or the value, unit is `null`,
//! unit enum variants are `"Name"`, other variants `{"Name": value}`.
//! Unsupported: `Schema`-typed values, maps with non-string keys.

use crate::{Client, HostError};
use kiseki_link::BlockingLink;
use kiseki_proto::Key;
use kiseki_proto::schema_file::SchemaFile;
use postcard_schema::schema::owned::{
    OwnedDataModelType as T, OwnedDataModelVariant as V, OwnedNamedType,
};
use serde_json::{Map, Value};

/// Dynamic encode/decode errors.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum DynError {
    /// Value does not fit the schema.
    #[error("type mismatch at {0}")]
    Mismatch(String),
    /// Input ended early.
    #[error("unexpected end of input")]
    Eof,
    /// Unsupported schema feature.
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
    /// Endpoint not in the schema.
    #[error("no endpoint {0}")]
    NoEndpoint(String),
}

fn varint(out: &mut Vec<u8>, mut v: u128) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

fn zigzag(v: i128) -> u128 {
    ((v << 1) ^ (v >> 127)) as u128
}

fn mismatch(ty: &OwnedNamedType) -> DynError {
    DynError::Mismatch(ty.name.clone())
}

/// Encode `v` as postcard bytes according to `ty`.
pub fn encode_value(ty: &OwnedNamedType, v: &Value, out: &mut Vec<u8>) -> Result<(), DynError> {
    // Integers beyond 64 bits travel as decimal strings (see `num`).
    let int = || {
        v.as_i64()
            .map(i128::from)
            .or_else(|| v.as_u64().map(i128::from))
            .or_else(|| v.as_str().and_then(|s| s.parse::<i128>().ok()))
            .ok_or_else(|| mismatch(ty))
    };
    match &ty.ty {
        T::Bool => out.push(u8::from(v.as_bool().ok_or_else(|| mismatch(ty))?)),
        T::U8 => out.push(u8::try_from(int()?).map_err(|_| mismatch(ty))?),
        T::I8 => out.push(i8::try_from(int()?).map_err(|_| mismatch(ty))? as u8),
        T::U16 | T::U32 | T::U64 | T::U128 | T::Usize => {
            let i = int()?;
            if i < 0 {
                return Err(mismatch(ty));
            }
            varint(out, i as u128)
        }
        T::I16 | T::I32 | T::I64 | T::I128 | T::Isize => varint(out, zigzag(int()?)),
        T::F32 => {
            out.extend_from_slice(&(v.as_f64().ok_or_else(|| mismatch(ty))? as f32).to_le_bytes())
        }
        T::F64 => out.extend_from_slice(&v.as_f64().ok_or_else(|| mismatch(ty))?.to_le_bytes()),
        T::Char | T::String => {
            let s = v.as_str().ok_or_else(|| mismatch(ty))?;
            varint(out, s.len() as u128);
            out.extend_from_slice(s.as_bytes());
        }
        T::ByteArray => {
            let a = v.as_array().ok_or_else(|| mismatch(ty))?;
            varint(out, a.len() as u128);
            for b in a {
                out.push(
                    b.as_u64()
                        .and_then(|x| u8::try_from(x).ok())
                        .ok_or_else(|| mismatch(ty))?,
                );
            }
        }
        T::Option(inner) => {
            if v.is_null() {
                out.push(0);
            } else {
                out.push(1);
                encode_value(inner, v, out)?;
            }
        }
        T::Unit | T::UnitStruct => {}
        T::NewtypeStruct(inner) => encode_value(inner, v, out)?,
        T::Seq(inner) => {
            let a = v.as_array().ok_or_else(|| mismatch(ty))?;
            varint(out, a.len() as u128);
            for x in a {
                encode_value(inner, x, out)?;
            }
        }
        T::Tuple(items) | T::TupleStruct(items) => {
            let a = v
                .as_array()
                .filter(|a| a.len() == items.len())
                .ok_or_else(|| mismatch(ty))?;
            for (t, x) in items.iter().zip(a) {
                encode_value(t, x, out)?;
            }
        }
        T::Map { key, val } => {
            let o = v.as_object().ok_or_else(|| mismatch(ty))?;
            varint(out, o.len() as u128);
            for (k, x) in o {
                encode_value(key, &Value::String(k.clone()), out)?;
                encode_value(val, x, out)?;
            }
        }
        T::Struct(fields) => {
            let o = v.as_object().ok_or_else(|| mismatch(ty))?;
            for f in fields {
                let x = o
                    .get(&f.name)
                    .ok_or_else(|| DynError::Mismatch(format!("{}.{}", ty.name, f.name)))?;
                encode_value(&f.ty, x, out)?;
            }
        }
        T::Enum(vars) => {
            let (name, inner) = match v {
                Value::String(s) => (s.as_str(), &Value::Null),
                Value::Object(o) if o.len() == 1 => o
                    .iter()
                    .next()
                    .map(|(k, x)| (k.as_str(), x))
                    .ok_or_else(|| mismatch(ty))?,
                _ => return Err(mismatch(ty)),
            };
            let (idx, var) = vars
                .iter()
                .enumerate()
                .find(|(_, x)| x.name == name)
                .ok_or_else(|| mismatch(ty))?;
            varint(out, idx as u128);
            match &var.ty {
                V::UnitVariant => {}
                V::NewtypeVariant(t) => encode_value(t, inner, out)?,
                V::TupleVariant(items) if items.len() == 1 && !inner.is_array() => {
                    // 1-tuple variants (e.g. Result's Ok/Err) accept the bare value.
                    if let Some(t) = items.first() {
                        encode_value(t, inner, out)?;
                    }
                }
                V::TupleVariant(items) => {
                    let a = inner
                        .as_array()
                        .filter(|a| a.len() == items.len())
                        .ok_or_else(|| mismatch(ty))?;
                    for (t, x) in items.iter().zip(a) {
                        encode_value(t, x, out)?;
                    }
                }
                V::StructVariant(fields) => {
                    let o = inner.as_object().ok_or_else(|| mismatch(ty))?;
                    for f in fields {
                        encode_value(&f.ty, o.get(&f.name).ok_or_else(|| mismatch(ty))?, out)?;
                    }
                }
            }
        }
        T::Schema => return Err(DynError::Unsupported("Schema values")),
    }
    Ok(())
}

struct Rd<'a>(&'a [u8]);
impl Rd<'_> {
    fn byte(&mut self) -> Result<u8, DynError> {
        let (b, r) = self.0.split_first().ok_or(DynError::Eof)?;
        self.0 = r;
        Ok(*b)
    }
    fn take(&mut self, n: usize) -> Result<&[u8], DynError> {
        if self.0.len() < n {
            return Err(DynError::Eof);
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn varint(&mut self) -> Result<u128, DynError> {
        let mut v = 0u128;
        for i in 0..19 {
            let b = self.byte()?;
            v |= u128::from(b & 0x7f) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(DynError::Mismatch("varint".into()))
    }
}

fn num(i: i128) -> Value {
    i64::try_from(i)
        .map(Value::from)
        .or_else(|_| u64::try_from(i).map(Value::from))
        .unwrap_or_else(|_| Value::String(i.to_string()))
}

fn decode_inner(ty: &OwnedNamedType, r: &mut Rd<'_>) -> Result<Value, DynError> {
    Ok(match &ty.ty {
        T::Bool => Value::Bool(r.byte()? != 0),
        T::U8 => Value::from(r.byte()?),
        T::I8 => Value::from(r.byte()? as i8),
        T::U16 | T::U32 | T::U64 | T::U128 | T::Usize => {
            let v = r.varint()?;
            i128::try_from(v)
                .map(num)
                .unwrap_or_else(|_| Value::String(v.to_string()))
        }
        T::I16 | T::I32 | T::I64 | T::I128 | T::Isize => {
            let z = r.varint()?;
            num(((z >> 1) as i128) ^ -((z & 1) as i128))
        }
        T::F32 => {
            let b = r.take(4)?;
            Value::from(f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])))
        }
        T::F64 => {
            let mut a = [0u8; 8];
            a.copy_from_slice(r.take(8)?);
            Value::from(f64::from_le_bytes(a))
        }
        T::Char | T::String => {
            let n = r.varint()? as usize;
            Value::String(String::from_utf8_lossy(r.take(n)?).into_owned())
        }
        T::ByteArray => {
            let n = r.varint()? as usize;
            Value::from(r.take(n)?.to_vec())
        }
        T::Option(inner) => {
            if r.byte()? == 0 {
                Value::Null
            } else {
                decode_inner(inner, r)?
            }
        }
        T::Unit | T::UnitStruct => Value::Null,
        T::NewtypeStruct(inner) => decode_inner(inner, r)?,
        T::Seq(inner) => {
            let n = r.varint()? as usize;
            let mut a = Vec::new();
            for _ in 0..n {
                a.push(decode_inner(inner, r)?);
            }
            Value::Array(a)
        }
        T::Tuple(items) | T::TupleStruct(items) => Value::Array(
            items
                .iter()
                .map(|t| decode_inner(t, r))
                .collect::<Result<_, _>>()?,
        ),
        T::Map { key, val } => {
            let n = r.varint()? as usize;
            let mut m = Map::new();
            for _ in 0..n {
                let k = decode_inner(key, r)?;
                let k = k
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| k.to_string());
                m.insert(k, decode_inner(val, r)?);
            }
            Value::Object(m)
        }
        T::Struct(fields) => {
            let mut m = Map::new();
            for f in fields {
                m.insert(f.name.clone(), decode_inner(&f.ty, r)?);
            }
            Value::Object(m)
        }
        T::Enum(vars) => {
            let idx = r.varint()? as usize;
            let var = vars.get(idx).ok_or_else(|| mismatch(ty))?;
            let inner = match &var.ty {
                V::UnitVariant => return Ok(Value::String(var.name.clone())),
                V::NewtypeVariant(t) => decode_inner(t, r)?,
                V::TupleVariant(items) if items.len() == 1 => match items.first() {
                    Some(t) => decode_inner(t, r)?,
                    None => Value::Null,
                },
                V::TupleVariant(items) => Value::Array(
                    items
                        .iter()
                        .map(|t| decode_inner(t, r))
                        .collect::<Result<_, _>>()?,
                ),
                V::StructVariant(fields) => {
                    let mut m = Map::new();
                    for f in fields {
                        m.insert(f.name.clone(), decode_inner(&f.ty, r)?);
                    }
                    Value::Object(m)
                }
            };
            let mut m = Map::new();
            m.insert(var.name.clone(), inner);
            Value::Object(m)
        }
        T::Schema => return Err(DynError::Unsupported("Schema values")),
    })
}

/// Decode postcard bytes according to `ty`.
pub fn decode_value(ty: &OwnedNamedType, bytes: &[u8]) -> Result<Value, DynError> {
    decode_inner(ty, &mut Rd(bytes))
}

/// Call endpoint `path` with JSON `args`, using only the schema file.
pub fn call<L: BlockingLink>(
    c: &mut Client<L>,
    schema: &SchemaFile,
    path: &str,
    args: &Value,
) -> Result<Value, HostError>
where
    L::Error: std::fmt::Debug,
{
    let ep = schema
        .endpoints
        .iter()
        .find(|e| e.request.path == path)
        .ok_or_else(|| HostError::Invalid(DynError::NoEndpoint(path.into()).to_string()))?;
    let mut body = Vec::new();
    encode_value(&ep.request.ty, args, &mut body).map_err(|e| HostError::Invalid(e.to_string()))?;
    // Keys come from the file, so they must be trusted as computed there; we
    // recompute from (path, schema) to make sure the file is self-consistent.
    let req_key = Key::for_owned_schema_path(&ep.request.path, &ep.request.ty);
    let resp_key = Key::for_owned_schema_path(&ep.response.path, &ep.response.ty);
    if req_key.to_bytes() != ep.request.key || resp_key.to_bytes() != ep.response.key {
        return Err(HostError::Schema(format!(
            "schema file keys inconsistent for {path}"
        )));
    }
    let seq = c.send_raw_body(kiseki_proto::WireKey(ep.request.id), &body)?;
    let resp = c.wait_raw(kiseki_proto::WireKey(ep.response.id), seq, "dynamic call")?;
    decode_value(&ep.response.ty, &resp).map_err(|e| HostError::Invalid(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiseki_proto::*;
    use postcard_schema::Schema;

    fn rt<
        S: Schema + serde::Serialize + for<'a> serde::Deserialize<'a> + PartialEq + std::fmt::Debug,
    >(
        v: S,
    ) {
        let ty: OwnedNamedType = S::SCHEMA.into();
        let bytes = postcard::to_stdvec(&v).unwrap();
        let j = decode_value(&ty, &bytes).unwrap();
        let mut out = Vec::new();
        encode_value(&ty, &j, &mut out).unwrap();
        assert_eq!(out, bytes, "json {j}");
        assert_eq!(postcard::from_bytes::<S>(&out).unwrap(), v);
    }

    #[test]
    fn roundtrips_through_json() {
        rt(StreamStart {
            motor: 1,
            seq: 200,
            start: u32::MAX,
            end: true,
            segment: WireSegment {
                duration: 5,
                d1: -(1 << 40),
                d2: 3,
                d3: i64::MIN,
            },
        });
        rt(Fault {
            source: FaultSource::Motor(3),
            code: FaultCode::SequenceGap,
            severity: Severity::StopMotion,
            tick: 7,
            detail: 9,
        });
        let r: EnqueueResult = Err(EnqueueError::SequenceGap {
            expected: 1,
            got: 2,
        });
        rt(r);
        rt(SensorBatch {
            sensor: 0,
            first_tick: 1,
            interval_ticks: 2,
            samples: [9; SENSOR_BATCH_LEN],
        });
        let p: PositionResult = Ok(PositionReport {
            motor: 0,
            tick: 1,
            stream_ticks: 2,
            last_completed_seq: None,
            position: i128::MIN + 1,
            moving: true,
            enabled: false,
        });
        rt(p);
    }
}
