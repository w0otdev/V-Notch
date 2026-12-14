//! Night Light `CloudStore` records, including inherited per-device state.
//! Format: <https://github.com/kvnxiao/win-nightlight-cli/blob/main/docs/nightlight-registry-format.md>.
use crate::VnCoreError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
const PREFIX: &[u8] = &[0x43, 0x42, 1, 0, 0x0a, 2, 1, 0, 0x2a];
const HEADER: &[u8] = &[0x43, 0x42, 1, 0];
fn invalid() -> VnCoreError {
    VnCoreError::InvalidArg("unsupported Night Light record or option")
}
#[derive(Debug, Clone)]
struct Field {
    kind: u8,
    value: Vec<u8>,
}
#[derive(Debug, Clone)]
struct Body {
    fields: BTreeMap<u16, Field>,
    tail: Vec<u8>,
}
#[derive(Debug)]
struct Record {
    modified: u64,
    body: Body,
}
impl Record {
    fn parse(data: &[u8]) -> Result<Self, VnCoreError> {
        let mut r = Reader { data, offset: 0 };
        r.expect(PREFIX)?;
        let modified = if r.peek()? == 6 {
            r.byte()?;
            r.varint()?
        } else {
            0
        };
        r.expect(&[0x2a])?;
        let body = if r.peek()? == 0x2b {
            r.expect(&[0x2b, 0x0e])?;
            let length = usize::try_from(r.varint()?).map_err(|_| invalid())?;
            let payload = r.take(length)?;
            let mut inner = Reader {
                data: payload,
                offset: 0,
            };
            inner.expect(HEADER)?;
            let body = inner.body(0)?;
            if inner.offset != payload.len() {
                return Err(invalid());
            }
            body
        } else {
            Body {
                fields: BTreeMap::new(),
                tail: vec![0],
            }
        };
        r.expect(&[0, 0, 0])?;
        if r.offset != data.len() {
            return Err(invalid());
        }
        Ok(Self { modified, body })
    }
    fn encode(&self, now: u64) -> Result<Vec<u8>, VnCoreError> {
        let mut payload = HEADER.to_vec();
        payload.extend(self.body.encode());
        let mut data = PREFIX.to_vec();
        data.push(6);
        write_varint(
            &mut data,
            now.max(self.modified.checked_add(2).ok_or_else(invalid)?),
        );
        data.extend_from_slice(&[0x2a, 0x2b, 0x0e]);
        write_varint(
            &mut data,
            u64::try_from(payload.len()).map_err(|_| invalid())?,
        );
        data.extend(payload);
        data.extend_from_slice(&[0, 0, 0]);
        Ok(data)
    }
}
impl Body {
    fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (&id, f) in &self.fields {
            if id < 6 {
                bytes.push(u8::try_from(id).unwrap_or(0) << 5 | f.kind);
            } else if id <= 255 {
                bytes.extend_from_slice(&[0xc0 | f.kind, u8::try_from(id).unwrap_or(0)]);
            } else {
                bytes.push(0xe0 | f.kind);
                bytes.extend_from_slice(&id.to_le_bytes());
            }
            bytes.extend_from_slice(&f.value);
        }
        bytes.extend_from_slice(&self.tail);
        bytes
    }
    fn field(&self, id: u16, kind: u8) -> Result<Option<&Field>, VnCoreError> {
        self.fields
            .get(&id)
            .map(|f| {
                if f.kind == kind {
                    Ok(f)
                } else {
                    Err(invalid())
                }
            })
            .transpose()
    }
    fn boolean(&self, id: u16, default: bool) -> Result<bool, VnCoreError> {
        match self.field(id, 2)? {
            None => Ok(default),
            Some(f) => match f.value.as_slice() {
                [0] => Ok(false),
                [1] => Ok(true),
                _ => Err(invalid()),
            },
        }
    }
    fn number(&self, id: u16, kind: u8, default: u64) -> Result<u64, VnCoreError> {
        let Some(f) = self.field(id, kind)? else {
            return Ok(default);
        };
        Reader {
            data: &f.value,
            offset: 0,
        }
        .varint()
    }
    fn put_bool(&mut self, id: u16, value: bool) {
        self.fields.insert(
            id,
            Field {
                kind: 2,
                value: vec![u8::from(value)],
            },
        );
    }
    fn put_number(&mut self, id: u16, kind: u8, value: u64) {
        let mut bytes = Vec::new();
        write_varint(&mut bytes, value);
        self.fields.insert(id, Field { kind, value: bytes });
    }
    fn time(&self, id: u16, default: u16) -> Result<u16, VnCoreError> {
        let Some(f) = self.field(id, 10)? else {
            return Ok(default);
        };
        let body = Reader {
            data: &f.value,
            offset: 0,
        }
        .body(0)?;
        let byte = |id| -> Result<u16, VnCoreError> {
            let Some(f) = body.field(id, 14)? else {
                return Ok(0);
            };
            f.value.first().copied().map(u16::from).ok_or_else(invalid)
        };
        let (h, m) = (byte(0)?, byte(1)?);
        if h > 23 || m > 59 {
            return Err(invalid());
        }
        Ok(h * 60 + m)
    }
    fn put_time(&mut self, id: u16, minutes: u16) -> Result<(), VnCoreError> {
        if minutes >= 1440 {
            return Err(invalid());
        }
        let mut body = match self.field(id, 10)? {
            Some(f) => Reader {
                data: &f.value,
                offset: 0,
            }
            .body(0)?,
            None => Body {
                fields: BTreeMap::new(),
                tail: vec![0],
            },
        };
        for (id, v) in [(0, minutes / 60), (1, minutes % 60)] {
            body.fields.insert(
                id,
                Field {
                    kind: 14,
                    value: vec![u8::try_from(v).map_err(|_| invalid())?],
                },
            );
        }
        self.fields.insert(
            id,
            Field {
                kind: 10,
                value: body.encode(),
            },
        );
        Ok(())
    }
}
/// Native state with its original fields and inheritance footer.
#[derive(Debug)]
pub struct NightLightState {
    /// Whether Night Light is currently enabled.
    pub enabled: bool,
    /// Explicit driver availability, if recorded.
    pub usable: Option<bool>,
    record: Record,
}
impl NightLightState {
    /// Reads a supported `CloudStore` state, including empty defaults.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] for malformed or unsupported records and state fields.
    pub fn parse(data: &[u8]) -> Result<Self, VnCoreError> {
        let record = Record::parse(data)?;
        let enabled = record.body.field(0, 16)?.is_some();
        if enabled && record.body.number(0, 16, 0)? != 0 {
            return Err(invalid());
        }
        let usable = record
            .body
            .field(30, 2)?
            .map(|_| record.body.boolean(30, true))
            .transpose()?;
        Ok(Self {
            enabled,
            usable,
            record,
        })
    }
    /// Timestamp used to select the active global or per-device family.
    #[must_use]
    pub fn modified(&self) -> u64 {
        self.record.modified
    }
    /// Changes the manual state while preserving unrelated fields.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if the driver is unavailable or the record timestamp overflows.
    pub fn toggled(mut self, now: u64, filetime: u64) -> Result<Vec<u8>, VnCoreError> {
        if self.usable == Some(false) {
            return Err(invalid());
        }
        if self.enabled {
            self.record.body.fields.remove(&0);
        } else {
            self.record.body.put_number(0, 16, 0);
        }
        self.record.body.put_number(10, 16, 2);
        self.record.body.put_number(20, 6, filetime);
        self.record.encode(now)
    }
}
/// Display-ready settings snapshot; times are minutes since midnight.
#[derive(Debug, Serialize)]
pub struct NightLightOptions {
    /// Current on/off state.
    pub enabled: Option<bool>,
    /// Warmth percentage.
    pub strength: u8,
    /// Automatic schedule switch.
    pub schedule_enabled: bool,
    /// Solar schedule instead of custom hours.
    pub sunset_to_sunrise: bool,
    /// Start of a custom schedule.
    pub start_minutes: u16,
    /// End of a custom schedule.
    pub end_minutes: u16,
    /// Windows has computed solar times using location.
    pub sun_available: bool,
}
/// Sparse edit preserves settings changed by other Windows clients.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NightLightPatch {
    /// Optional warmth percentage.
    pub strength: Option<u8>,
    /// Optional automatic schedule switch.
    pub schedule_enabled: Option<bool>,
    /// Optional solar/custom mode.
    pub sunset_to_sunrise: Option<bool>,
    /// Optional custom start time.
    pub start_minutes: Option<u16>,
    /// Optional custom end time.
    pub end_minutes: Option<u16>,
}
/// Temperature and schedule record, separate from instantaneous state.
pub struct NightLightSettings(Record);
impl NightLightSettings {
    /// Parses an editable settings record.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] for malformed or unsupported records.
    pub fn parse(data: &[u8]) -> Result<Self, VnCoreError> {
        Ok(Self(Record::parse(data)?))
    }
    /// Converts validated settings to UI values.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] for invalid field types, temperatures, or times.
    pub fn options(&self, enabled: Option<bool>) -> Result<NightLightOptions, VnCoreError> {
        let b = &self.0.body;
        let kelvin = b.number(40, 15, 6500 * 2)? / 2;
        if !(1200..=6500).contains(&kelvin) {
            return Err(invalid());
        }
        Ok(NightLightOptions {
            enabled,
            strength: u8::try_from(((6500 - kelvin) * 100 + 2650) / 5300).map_err(|_| invalid())?,
            schedule_enabled: b.boolean(0, false)?,
            sunset_to_sunrise: b.boolean(10, true)?,
            start_minutes: b.time(20, 21 * 60)?,
            end_minutes: b.time(30, 7 * 60)?,
            sun_available: b.time(50, 0)? != b.time(60, 0)?,
        })
    }
    /// Updates only requested fields and validates schedule constraints.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] for out-of-range edits, unsupported stored fields,
    /// or invalid enabled schedules.
    pub fn apply(&mut self, p: &NightLightPatch) -> Result<(), VnCoreError> {
        let mut staged = Self(Record {
            modified: self.0.modified,
            body: self.0.body.clone(),
        });
        staged.stage_patch_fields(p)?;
        staged.validate_schedule_edit(p)?;
        self.0.body = staged.0.body;
        Ok(())
    }

    fn stage_patch_fields(&mut self, p: &NightLightPatch) -> Result<(), VnCoreError> {
        if let Some(v) = p.strength {
            if v > 100 {
                return Err(invalid());
            }
            self.0
                .body
                .put_number(40, 15, (6500 - u64::from(v) * 53) * 2);
        }
        if let Some(v) = p.schedule_enabled {
            self.0.body.put_bool(0, v);
        }
        if let Some(v) = p.sunset_to_sunrise {
            self.0.body.put_bool(10, v);
        }
        if let Some(v) = p.start_minutes {
            self.0.body.put_time(20, v)?;
        }
        if let Some(v) = p.end_minutes {
            self.0.body.put_time(30, v)?;
        }
        Ok(())
    }

    fn validate_schedule_edit(&self, p: &NightLightPatch) -> Result<(), VnCoreError> {
        let o = self.options(None)?;
        let schedule_edited = p.schedule_enabled.is_some()
            || p.sunset_to_sunrise.is_some()
            || p.start_minutes.is_some()
            || p.end_minutes.is_some();
        if schedule_edited
            && o.schedule_enabled
            && ((o.sunset_to_sunrise && !o.sun_available)
                || (!o.sunset_to_sunrise && o.start_minutes == o.end_minutes))
        {
            return Err(invalid());
        }
        Ok(())
    }
    /// Windows uses this bit to apply temperature changes immediately.
    pub fn set_preview(&mut self, v: bool) {
        self.0.body.put_bool(70, v);
    }
    /// Serializes a fresh monotonic envelope timestamp.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if advancing the timestamp overflows or the payload is too large.
    pub fn encode(&self, now: u64) -> Result<Vec<u8>, VnCoreError> {
        self.0.encode(now)
    }
}
fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 128 {
        out.push(u8::try_from(value & 0x7f).unwrap_or(0) | 0x80);
        value >>= 7;
    }
    out.push(u8::try_from(value).unwrap_or(0));
}
struct Reader<'a> {
    data: &'a [u8],
    offset: usize,
}
impl<'a> Reader<'a> {
    fn peek(&self) -> Result<u8, VnCoreError> {
        self.data.get(self.offset).copied().ok_or_else(invalid)
    }
    fn byte(&mut self) -> Result<u8, VnCoreError> {
        let v = self.peek()?;
        self.offset += 1;
        Ok(v)
    }
    fn take(&mut self, len: usize) -> Result<&'a [u8], VnCoreError> {
        let end = self.offset.checked_add(len).ok_or_else(invalid)?;
        let bytes = self.data.get(self.offset..end).ok_or_else(invalid)?;
        self.offset = end;
        Ok(bytes)
    }
    fn expect(&mut self, v: &[u8]) -> Result<(), VnCoreError> {
        if self.take(v.len())? != v {
            return Err(invalid());
        }
        Ok(())
    }
    fn varint(&mut self) -> Result<u64, VnCoreError> {
        let mut v = 0;
        for shift in (0..=63).step_by(7) {
            let n = self.byte()?;
            if shift == 63 && n > 1 {
                return Err(invalid());
            }
            v |= u64::from(n & 0x7f) << shift;
            if n < 128 {
                return Ok(v);
            }
        }
        Err(invalid())
    }
    fn body(&mut self, depth: u8) -> Result<Body, VnCoreError> {
        if depth > 8 {
            return Err(invalid());
        }
        let mut fields = BTreeMap::new();
        loop {
            let start = self.offset;
            let h = self.byte()?;
            if h <= 1 {
                if h == 1 {
                    self.body(depth + 1)?;
                }
                return Ok(Body {
                    fields,
                    tail: self.data[start..self.offset].to_vec(),
                });
            }
            let id = self.field_id(h)?;
            let kind = h & 31;
            let start = self.offset;
            self.skip_value(kind, depth)?;
            if fields
                .insert(
                    id,
                    Field {
                        kind,
                        value: self.data[start..self.offset].to_vec(),
                    },
                )
                .is_some()
            {
                return Err(invalid());
            }
        }
    }
    fn field_id(&mut self, header: u8) -> Result<u16, VnCoreError> {
        Ok(match header >> 5 {
            6 => u16::from(self.byte()?),
            7 => {
                let b = self.take(2)?;
                u16::from_le_bytes([b[0], b[1]])
            }
            id => u16::from(id),
        })
    }
    fn skip_value(&mut self, kind: u8, depth: u8) -> Result<(), VnCoreError> {
        match kind {
            2 | 3 | 14 => {
                self.take(1)?;
            }
            4..=6 | 15..=17 => {
                self.varint()?;
            }
            7 => {
                self.take(4)?;
            }
            8 => {
                self.take(8)?;
            }
            10 => {
                self.body(depth + 1)?;
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Reader;

    #[test]
    fn body_preserves_extended_ids_nested_values_and_inherited_footer() {
        let data = [0xc2, 6, 1, 0xea, 0x34, 0x12, 0x0e, 42, 0, 1, 0x0e, 9, 0];
        let mut reader = Reader {
            data: &data,
            offset: 0,
        };
        let body = reader.body(0).unwrap();
        assert_eq!(reader.offset, data.len());
        assert_eq!(body.fields[&6].value, [1]);
        assert_eq!(body.fields[&0x1234].value, [0x0e, 42, 0]);
        assert_eq!(body.tail, [1, 0x0e, 9, 0]);
        assert_eq!(body.encode(), data);
    }

    #[test]
    fn body_rejects_duplicates_truncation_unknown_types_and_excessive_depth() {
        for data in [
            &[0x02, 1, 0x02, 0, 0][..],
            &[0x07, 1, 2][..],
            &[0x09, 0][..],
        ] {
            assert!(Reader { data, offset: 0 }.body(0).is_err());
        }
        let mut nested = vec![0x0a; 9];
        nested.extend_from_slice(&[0; 10]);
        assert!(
            Reader {
                data: &nested,
                offset: 0
            }
            .body(0)
            .is_err()
        );
    }

    #[test]
    fn night_light_apply_leaves_settings_unmutated_on_invalid_schedule() {
        let raw = [
            0x43, 0x42, 1, 0, 0x0a, 2, 1, 0, 0x2a, 0x2a, 0x2b, 0x0e, 5, 0x43, 0x42, 1, 0, 0, 0, 0,
            0,
        ];
        let mut settings = super::NightLightSettings::parse(&raw).unwrap();
        let before = settings.options(None).unwrap();
        let err = settings.apply(&super::NightLightPatch {
            strength: Some(75),
            schedule_enabled: Some(true),
            sunset_to_sunrise: Some(false),
            start_minutes: Some(600),
            end_minutes: Some(600),
        });
        assert!(err.is_err());
        let after = settings.options(None).unwrap();
        assert_eq!(after.strength, before.strength);
        assert_eq!(after.schedule_enabled, before.schedule_enabled);
        assert_eq!(after.start_minutes, before.start_minutes);
    }
}
