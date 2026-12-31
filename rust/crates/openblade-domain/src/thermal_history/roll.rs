//! The changes that make room in an active journal.
use super::*;

/// The one change that makes room in an active journal: its files, in the order
/// they are written, and the journal that replaces it last. Every byte follows
/// from the journal and the segments before it, so the old journal is the
/// authority until the new one takes its name, and one that was cut off can be
/// finished from that journal alone, as often as it takes. It is metadata,
/// NEVER a firmware submission: it starts only at a settled row and changes no
/// row.
///
/// - A full roll seals the whole tail, which leaves nothing live.
/// - A split roll seals the rows up to the last one that left nothing live, and
///   carries the ones after it, byte for byte, into the new journal.
/// - A compaction (`compacted`) seals nothing and leaves the segments as they
///   are.
pub struct Roll {
    /// None for a compaction.
    pub(super) files: Vec<(String, Vec<u8>)>,
    pub(super) active: Vec<u8>,
    pub(super) next: Sealed,
    /// How many of its files and the stage an earlier try left.
    pub(super) left: usize,
}
impl Roll {
    /// The full roll of `view`, which `sealed` precedes.
    pub(super) fn new(
        sealed: &Sealed,
        view: &View,
        join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        let rows = rows_from(&view.tail, sealed.last.clone(), join)?;
        if rows.owners.fan.is_some() {
            return Err(capacity_refusal());
        }
        if rows.last.as_ref().is_none_or(|e| !settled(e.progress)) {
            return Err(deny());
        }
        let whole = Boundary {
            length: view.tail.len(),
            records: rows.records,
            last: rows.last,
        };
        Self::at(sealed, view, whole)
    }
    /// The full roll of `view`, or the split one where its rows leave anything
    /// live. No row before the first live one is a refusal of capacity: a roll
    /// makes no room there.
    pub(super) fn split(
        sealed: &Sealed,
        view: &View,
        join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        let rows = rows_from(&view.tail, sealed.last.clone(), join)?;
        if rows.last.as_ref().is_none_or(|e| !settled(e.progress)) {
            return Err(deny());
        }
        if rows.settled.length == 0 {
            return Err(capacity_refusal());
        }
        Self::at(sealed, view, rows.settled)
    }
    /// The roll that seals the rows of `view` up to `end`.
    fn at(sealed: &Sealed, view: &View, end: Boundary) -> io::Result<Self> {
        let (segment, carried) = view.tail.split_at_checked(end.length).ok_or_else(deny)?;
        if segment.is_empty() {
            return Err(deny());
        }
        let sequence = sealed.sequence.checked_add(1).ok_or_else(deny)?;
        let checkpoint = Checkpoint {
            sequence,
            previous: sealed.head.clone(),
            segment: digest(segment),
            length: segment.len() as u64,
            records: end.records,
            dropped: view.dropped.clone(),
        }
        .bytes();
        let next = Sealed {
            sequence,
            head: digest(&checkpoint),
            last: end.last,
            carried: None,
        };
        let old = sealed.active(&view.dropped, &view.tail);
        let record = rolled(&old, &next, carried);
        let next = if carried.is_empty() {
            next
        } else {
            let before = &old[..old.len() - carried.len()];
            next.carrying(&record, before, segment.len(), false)?
        };
        Ok(Self {
            active: next.active(&Dropped::default(), carried),
            files: vec![
                (name("segment", sequence), segment.to_vec()),
                (name("checkpoint", sequence), checkpoint),
                (name("roll", sequence), record),
            ],
            next,
            left: 0,
        })
    }
    /// The operation that left `left` of its files (`namespace`) beside
    /// `view`, which `sealed` precedes. A file is written only once the one
    /// before it is flushed and read back, so every file but the last must
    /// hold exactly its bytes. The last was being written: it may hold any
    /// bytes a write of that length can leave. No operation starts beside a
    /// row being staged, at an unsettled row or where it would make no room, so
    /// files beside such a journal refuse.
    pub fn unfinished(
        b: &impl Backend,
        view: &View,
        sealed: &Sealed,
        left: Left,
        mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        if b.read(PENDING, SEGMENT + 2048)?.is_some() {
            return Err(deny_roll());
        }
        // Read once: a store keeps a file open that this read, and shares it with
        // no one.
        let mut first = None;
        let (roll, left) = match left {
            Left::Nothing => return Err(deny()),
            Left::Roll(left) => {
                let sequence = sealed.sequence.checked_add(1).ok_or_else(deny)?;
                let segment = required(b, &name("segment", sequence), SEGMENT)?;
                let length = segment.len();
                first = Some(segment);
                let roll = match Self::split(sealed, view, &mut join) {
                    Ok(split) if length <= split.files[0].1.len() => Ok(split),
                    Err(error) if !known_capacity_refusal(&error) => Err(error),
                    // A full roll over something live. An exit of owned
                    // HyperBoost makes one where the journal has no room left.
                    _ => Self::new(sealed, view, join),
                };
                (roll, left)
            }
            Left::Compaction => (
                compacted(sealed, view, join)
                    .and_then(|compacted| compacted.ok_or_else(capacity_refusal)),
                1,
            ),
        };
        let roll = roll.map_err(|error| {
            if known_capacity_refusal(&error) {
                deny_roll()
            } else {
                error
            }
        })?;
        let files = roll.files.iter().map(|(name, bytes)| (&**name, bytes));
        for (index, (name, bytes)) in files.chain([(STAGING, &roll.active)]).enumerate() {
            if index < left {
                // `read` refuses a file longer than its bytes.
                let found = match first.take() {
                    Some(segment) => segment,
                    None => required(b, name, bytes.len())?,
                };
                if found.len() > bytes.len() || index + 1 < left && found != *bytes {
                    return Err(deny_roll());
                }
            }
        }
        Ok(Self { left, ..roll })
    }
    /// Writes the files after the ones an earlier try left, the last of those
    /// again, and replaces the active journal of `view`. Immutable evidence is
    /// published before the journal that names it.
    pub fn finish(self, b: &impl Backend, view: &View) -> io::Result<Sealed> {
        let stage = self.files.len() + 1;
        for (index, (name, bytes)) in self.files.iter().enumerate() {
            if index + 1 >= self.left {
                b.once(name, bytes, index + 1 == self.left)?;
            }
        }
        // Compares the active journal with `view` before it stages the new one.
        b.publish_active(view.physical.as_deref(), &self.active, self.left == stage)?;
        Ok(self.next)
    }
}
/// Makes room for `needed` more bytes of rows after the tail of `view`, which
/// `sealed` precedes. `None` when they already fit: nothing was written.
/// Otherwise the settled tail is sealed as the next segment, and the segments
/// returned are derived from the exact bytes that were published and read back.
/// The caller has established that no roll is unfinished (`namespace`).
pub fn reserve(
    b: &impl Backend,
    view: &View,
    sealed: &Sealed,
    needed: usize,
    join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<Option<Sealed>> {
    if needed > SEGMENT {
        return Err(capacity_refusal());
    }
    if view.tail.len().checked_add(needed).ok_or_else(deny)? <= SEGMENT {
        return Ok(None);
    }
    let roll = Roll::new(sealed, view, join)?;
    // Beside a row being staged a roll could not be told from its leftovers.
    if b.read(PENDING, SEGMENT + 2048)?.is_some() {
        return Err(deny());
    }
    roll.finish(b, view).map(Some)
}
