//! The records beside the rows: checkpoints, and the header of an active journal.
use super::*;

pub(super) fn lines(header: &str, fields: &[String]) -> Vec<u8> {
    format!("{}\n{}\n", header, fields.join("\n")).into_bytes()
}
pub(super) fn parse<'a>(bytes: &'a [u8], header: &str, n: usize) -> io::Result<Vec<&'a str>> {
    if bytes.len() > 2048 || bytes.iter().any(|b| *b != 10 && !(32..=126).contains(b)) {
        return Err(deny());
    }
    let f: Vec<_> = std::str::from_utf8(bytes)
        .map_err(|_| deny())?
        .split('\n')
        .collect();
    if f.len() != n + 2 || f[0] != header || !f[n + 1].is_empty() {
        return Err(deny());
    }
    Ok(f[1..=n].to_vec())
}
pub(super) fn number(v: &str) -> io::Result<u64> {
    let n: u64 = v.parse().map_err(|_| deny())?;
    if n.to_string() != v {
        return Err(deny());
    }
    Ok(n)
}
pub fn name(kind: &str, seq: u64) -> String {
    format!("{kind}-{seq:020}.bin")
}
/// The curve steps that compactions took out of a journal since its last
/// checkpoint (`compacted`). The digest is evidence of what they were and can
/// not be computed again once they are gone. A record names them only where
/// there are any, and is a v2 one then; every other record keeps its v1 bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dropped {
    pub requests: u64,
    /// SHA-256 over the one before it and that of the request's rows, one
    /// request at a time in the order of their first rows. 64 zeroes for none.
    pub digest: String,
}
impl Default for Dropped {
    fn default() -> Self {
        Self {
            requests: 0,
            digest: "0".repeat(64),
        }
    }
}
impl Dropped {
    pub(super) fn any(&self) -> bool {
        self.requests > 0
    }
    fn fields(&self) -> [String; 2] {
        [self.requests.to_string(), self.digest.clone()]
    }
    fn parse(requests: &str, digest: &str) -> io::Result<Self> {
        let requests = number(requests)?;
        if requests == 0 || !hex(digest, 64) {
            return Err(deny());
        }
        Ok(Self {
            requests,
            digest: digest.into(),
        })
    }
    /// These and one more request, whose rows are `rows`.
    pub(super) fn and(&self, rows: &[u8]) -> io::Result<Self> {
        Ok(Self {
            requests: self.requests.checked_add(1).ok_or_else(deny)?,
            digest: digest(&lines(
                "OpenBlade.ThermalDroppedRequest.v1",
                &[self.digest.clone(), digest(rows)],
            )),
        })
    }
}
#[derive(Clone)]
pub struct Checkpoint {
    pub sequence: u64,
    pub previous: String,
    pub segment: String,
    pub length: u64,
    pub records: u64,
    pub dropped: Dropped,
}
impl Checkpoint {
    pub fn bytes(&self) -> Vec<u8> {
        let mut fields = vec![
            self.sequence.to_string(),
            self.previous.clone(),
            self.segment.clone(),
            self.length.to_string(),
            self.records.to_string(),
        ];
        let header = if self.dropped.any() {
            fields.extend(self.dropped.fields());
            "OpenBlade.ThermalCheckpoint.v2"
        } else {
            "OpenBlade.ThermalCheckpoint.v1"
        };
        fields.push(CONTRACT.into());
        lines(header, &fields)
    }
    pub fn parse(b: &[u8]) -> io::Result<Self> {
        let v2 = b.starts_with(b"OpenBlade.ThermalCheckpoint.v2\n");
        let f = if v2 {
            parse(b, "OpenBlade.ThermalCheckpoint.v2", 8)?
        } else {
            parse(b, "OpenBlade.ThermalCheckpoint.v1", 6)?
        };
        let v = Self {
            sequence: number(f[0])?,
            previous: f[1].into(),
            segment: f[2].into(),
            length: number(f[3])?,
            records: number(f[4])?,
            dropped: if v2 {
                Dropped::parse(f[5], f[6])?
            } else {
                Dropped::default()
            },
        };
        if v.sequence == 0
            || !hex(&v.previous, 64)
            || !hex(&v.segment, 64)
            || v.length == 0
            || v.length > SEGMENT as u64
            || v.records == 0
            || v.records > v.length
            || f.last() != Some(&CONTRACT)
            || v.bytes() != b
        {
            return Err(deny());
        }
        Ok(v)
    }
}
pub struct View {
    pub physical: Option<Vec<u8>>,
    pub tail: Vec<u8>,
    pub sequence: u64,
    pub head: String,
    /// What compactions took out of this tail.
    pub dropped: Dropped,
}
pub fn envelope(sequence: u64, head: &str, tail: &[u8]) -> Vec<u8> {
    enveloped(sequence, head, &Dropped::default(), tail)
}
pub(super) fn enveloped(sequence: u64, head: &str, dropped: &Dropped, tail: &[u8]) -> Vec<u8> {
    let mut fields = vec![sequence.to_string(), head.into()];
    let header = if dropped.any() {
        fields.extend(dropped.fields());
        "OpenBlade.ThermalActive.v2"
    } else {
        "OpenBlade.ThermalActive.v1"
    };
    fields.push(CONTRACT.into());
    let mut b = lines(header, &fields);
    b.push(b'\n');
    b.extend(tail);
    b
}
pub fn active(physical: Option<Vec<u8>>) -> io::Result<View> {
    let b = physical.as_deref().unwrap_or_default();
    if physical.as_ref().is_some_and(Vec::is_empty) {
        return Err(deny());
    }
    if b.starts_with(b"OpenBlade.ThermalActive.") {
        let end = b.windows(2).position(|v| v == b"\n\n").ok_or_else(deny)?;
        let v2 = b.starts_with(b"OpenBlade.ThermalActive.v2\n");
        let (f, dropped) = if v2 {
            let f = parse(&b[..end + 1], "OpenBlade.ThermalActive.v2", 5)?;
            let dropped = Dropped::parse(f[2], f[3])?;
            (f, dropped)
        } else {
            let f = parse(&b[..end + 1], "OpenBlade.ThermalActive.v1", 3)?;
            (f, Dropped::default())
        };
        let sequence = number(f[0])?;
        let tail = b[end + 2..].to_vec();
        let head = f[1].to_owned();
        // Only a compacted journal has a header before the first segment, and
        // it always keeps rows.
        let first = v2 && head.bytes().all(|b| b == b'0');
        if (sequence == 0) != first
            || !hex(&head, 64)
            || f.last() != Some(&CONTRACT)
            || tail.len() > SEGMENT
            || v2 && tail.is_empty()
        {
            return Err(deny());
        }
        Ok(View {
            physical,
            tail,
            sequence,
            head,
            dropped,
        })
    } else {
        if b.len() > SEGMENT {
            return Err(deny());
        }
        let tail = b.to_vec();
        Ok(View {
            physical,
            tail,
            sequence: 0,
            head: "0".repeat(64),
            dropped: Dropped::default(),
        })
    }
}
