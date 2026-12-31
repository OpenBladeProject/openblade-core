//! The sealed segments, and the files an unfinished change left beside them.
use super::*;

/// Names are fixed or checked counters; implementations MUST use protected
/// relative handles under the SAME owner writer and a durable readback.
///
/// `once` and `publish_active` make their file new, and fail where it exists.
/// With `cut` it must exist instead, as an unfinished roll or compaction left
/// it (`Roll::unfinished`), and its bytes are written again from the start.
/// `change` is the one that the file belongs to: whoever made a file remembers
/// it, because the files of a cut one do not always say which it was.
pub trait Backend {
    fn read(&self, name: &str, max: usize) -> io::Result<Option<Vec<u8>>>;
    fn once(&self, change: Change, name: &str, bytes: &[u8], cut: bool) -> io::Result<()>;
    fn publish_active(
        &self,
        change: Change,
        expected: Option<&[u8]>,
        bytes: &[u8],
        cut: bool,
    ) -> io::Result<()>;
    /// Refuses every name but the files of the segments up to `sequence`, all
    /// of them there, and the files an operation that was cut off left.
    fn namespace(&self, sequence: u64) -> io::Result<Left>;
}
/// The files that an unfinished operation left beside the active journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    Nothing,
    /// The first files of the next roll in the order it writes them, at least
    /// one: `segment`, `checkpoint` and `roll`, then the stage of the active
    /// journal.
    Roll(usize),
    /// The stage of the active journal alone, which is all a compaction writes.
    Compaction,
}
/// What `Backend::namespace` returns, from which files of the next roll exist
/// in the order it writes them. A file without the ones before it is not what
/// a roll leaves, and the stage alone is a compaction's.
pub fn left_files(present: [bool; 4]) -> io::Result<Left> {
    if present == [false, false, false, true] {
        return Ok(Left::Compaction);
    }
    let count = present.iter().take_while(|there| **there).count();
    if present[count..].contains(&true) {
        return Err(deny_roll());
    }
    Ok(if count == 0 {
        Left::Nothing
    } else {
        Left::Roll(count)
    })
}
pub(super) fn required(b: &impl Backend, n: &str, max: usize) -> io::Result<Vec<u8>> {
    b.read(n, max)?.ok_or_else(deny)
}
/// The sealed segments of a history, every one of them authenticated: the head
/// an active journal must name and the row its tail must follow. It is a
/// function of the sealed bytes alone, so it holds exactly as long as they are
/// known not to have changed. No checkpoint replaces original evidence or
/// original owner/producer joins: only `authenticate`, and sealing one more
/// authenticated tail (`Roll`), make one.
#[derive(Clone)]
pub struct Sealed {
    pub(super) sequence: u64,
    pub(super) head: String,
    pub(super) last: Option<Entry>,
    /// Set where the last roll was a split one.
    pub(super) carried: Option<Carried>,
}
/// What a split roll (`ThermalRoll.v2`) says of the rows it carried into the
/// journal after it. They begin that journal's rows, and later the next
/// segment, unless a compaction took some of them out: then its count says so
/// and the roll's digests of whole journals have nothing left to be compared
/// with.
#[derive(Clone)]
pub(super) struct Carried {
    length: usize,
    rows: String,
    old: String,
    new: String,
    /// The old journal up to the end of the segment.
    before: Sha256,
}
impl Sealed {
    /// No segment yet.
    pub(super) fn none() -> Self {
        Self {
            sequence: 0,
            head: "0".repeat(64),
            last: None,
            carried: None,
        }
    }
    /// Reads every segment up to `sequence` with its checkpoint and roll,
    /// one segment at a time, and joins each of their rows.
    pub fn authenticate(
        b: &impl Backend,
        sequence: u64,
        mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        let mut sealed = Self::none();
        for seq in 1..=sequence {
            let checkpoint = required(b, &name("checkpoint", seq), 2048)?;
            let segment = required(b, &name("segment", seq), SEGMENT)?;
            let (next, dropped, live) = sealed.then(&checkpoint, &segment, &mut join)?;
            let roll = required(b, &name("roll", seq), 2048)?;
            let before = sealed.active(&dropped, &segment);
            sealed = if roll.starts_with(b"OpenBlade.ThermalRoll.v2\n") {
                next.carrying(&roll, &before, segment.len(), live)?
            } else if roll == rolled(&before, &next, &[]) {
                next
            } else {
                return Err(deny());
            };
        }
        Ok(sealed)
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    /// Refuses a `view` whose envelope does not name exactly these segments.
    pub fn precedes(&self, view: &View) -> io::Result<()> {
        if view.sequence != self.sequence || view.head != self.head {
            return Err(deny());
        }
        Ok(())
    }
    /// Validates the complete rows of `tail`, from which `dropped` were taken,
    /// as the ones after these segments.
    pub fn continues(
        &self,
        tail: &[u8],
        dropped: &Dropped,
        join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        self.begins(tail, dropped)?;
        rows_from(tail, self.last.clone(), join).map(drop)
    }
    /// Refuses `rows` that do not begin with the ones the last roll carried.
    fn begins(&self, rows: &[u8], dropped: &Dropped) -> io::Result<()> {
        let Some(carried) = self.carried.as_ref().filter(|_| !dropped.any()) else {
            return Ok(());
        };
        let rows = rows.get(..carried.length).ok_or_else(deny)?;
        let mut old = carried.before.clone();
        old.update(rows);
        if digest(rows) != carried.rows
            || !rows.ends_with(b"\n")
            || format!("{:x}", old.finalize()) != carried.old
            || digest(&self.active(&Dropped::default(), rows)) != carried.new
        {
            return Err(deny());
        }
        Ok(())
    }
    /// The physical active journal that holds `tail`, from which `dropped` were
    /// taken, after these segments.
    pub fn active(&self, dropped: &Dropped, tail: &[u8]) -> Vec<u8> {
        if self.sequence == 0 && !dropped.any() {
            tail.to_vec()
        } else {
            enveloped(self.sequence, &self.head, dropped, tail)
        }
    }
    /// These segments, after the split roll `roll` of a journal that was
    /// `before` up to the end of the last of them. Unlike a v1 roll it seals
    /// only rows that leave nothing live, so `live` refuses it.
    pub(super) fn carrying(
        self,
        roll: &[u8],
        before: &[u8],
        sealed: usize,
        live: bool,
    ) -> io::Result<Self> {
        let f = parse(roll, "OpenBlade.ThermalRoll.v2", 6)?;
        let length = usize::try_from(number(f[3])?).map_err(|_| deny())?;
        if live
            || !hex(f[0], 64)
            || !hex(f[1], 64)
            || f[2] != self.head
            || length == 0
            || length > SEGMENT - sealed
            || !hex(f[4], 64)
            || f[5] != CONTRACT
        {
            return Err(deny());
        }
        Ok(Self {
            carried: Some(Carried {
                length,
                rows: f[4].into(),
                old: f[0].into(),
                new: f[1].into(),
                before: Sha256::new_with_prefix(before),
            }),
            ..self
        })
    }
    /// These segments and `segment`, which `checkpoint` must describe, with
    /// what was dropped from it and whether it leaves anything live. A segment
    /// ends settled, with no owned fan.
    fn then(
        &self,
        checkpoint: &[u8],
        segment: &[u8],
        join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<(Self, Dropped, bool)> {
        let cp = Checkpoint::parse(checkpoint)?;
        self.begins(segment, &cp.dropped)?;
        let Rows {
            records,
            last,
            owners,
            ..
        } = rows_from(segment, self.last.clone(), join)?;
        if self.sequence.checked_add(1) != Some(cp.sequence)
            || cp.previous != self.head
            || cp.segment != digest(segment)
            || cp.length != segment.len() as u64
            || cp.records != records
            || owners.fan.is_some()
            || last.as_ref().is_none_or(|e| !settled(e.progress))
        {
            return Err(deny());
        }
        Ok((
            Self {
                sequence: cp.sequence,
                head: digest(checkpoint),
                last,
                carried: None,
            },
            cp.dropped,
            owners.any(),
        ))
    }
}
/// The one roll record that takes the active journal `old` to the one after
/// `next` that holds only `carried`.
pub(super) fn rolled(old: &[u8], next: &Sealed, carried: &[u8]) -> Vec<u8> {
    let mut fields = vec![
        digest(old),
        digest(&next.active(&Dropped::default(), carried)),
        next.head.clone(),
    ];
    let header = if carried.is_empty() {
        "OpenBlade.ThermalRoll.v1"
    } else {
        fields.extend([carried.len().to_string(), digest(carried)]);
        "OpenBlade.ThermalRoll.v2"
    };
    fields.push(CONTRACT.into());
    lines(header, &fields)
}
