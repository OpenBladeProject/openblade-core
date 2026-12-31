//! The changes that make room in an active journal.
use super::*;

/// The changes that make room in an active journal (`Roll`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Full,
    Split,
    Compaction,
}
/// The one change that makes room in an active journal: its files, in the order
/// they are written, and the journal that replaces it last. Every byte follows
/// from the journal and the segments before it, so the old journal is the
/// authority until the new one takes its name, and one that was cut off can be
/// finished from that journal alone, as often as it takes. It is metadata,
/// NEVER a firmware submission: it starts only at a settled row and changes no
/// row.
///
/// - A full roll seals the whole tail. Held fans refuse it; a charge or
///   HyperBoost that is live goes under the segment with it.
/// - A split roll seals the rows up to the last one that left nothing live, and
///   carries the ones after it, byte for byte, into the new journal.
/// - A compaction (`compacted`) seals nothing and leaves the segments as they
///   are.
pub struct Roll {
    pub(super) change: Change,
    /// None for a compaction.
    pub(super) files: Vec<(String, Vec<u8>)>,
    pub(super) active: Vec<u8>,
    /// How many bytes of `active` are rows.
    pub(super) rows: usize,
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
        Self::at(Change::Full, sealed, view, whole)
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
        Self::at(Change::Split, sealed, view, rows.settled)
    }
    /// The roll that seals the rows of `view` up to `end`.
    fn at(change: Change, sealed: &Sealed, view: &View, end: Boundary) -> io::Result<Self> {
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
            change,
            active: next.active(&Dropped::default(), carried),
            rows: carried.len(),
            files: vec![
                (name("segment", sequence), segment.to_vec()),
                (name("checkpoint", sequence), checkpoint),
                (name("roll", sequence), record),
            ],
            next,
            left: 0,
        })
    }
    /// The `change` of `view`, which `sealed` precedes.
    pub(super) fn of(
        change: Change,
        sealed: &Sealed,
        view: &View,
        join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        match change {
            Change::Full => Self::new(sealed, view, join),
            Change::Split => Self::split(sealed, view, join),
            Change::Compaction => compacted(sealed, view, join)?.ok_or_else(capacity_refusal),
        }
    }
    /// The `change` that this process began and that left `left`
    /// (`Backend::namespace`) beside `view`, which `sealed` precedes. A file is
    /// written only once the one before it is flushed and read back, so every one
    /// but the last must hold exactly the bytes that follow from the journal. The
    /// last was being written and may hold anything up to its length, also
    /// nothing. Files of another change are refused, and never finished as this
    /// one: a full roll over something live must not become a split one, which
    /// makes less room and has a record that older builds do not read.
    pub fn unfinished(
        b: &impl Backend,
        view: &View,
        sealed: &Sealed,
        left: Left,
        change: Change,
        join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Self> {
        let found = Self::found(b, view, left)?;
        let roll = Self::of(change, sealed, view, join).map_err(|error| {
            if known_capacity_refusal(&error) {
                deny_roll()
            } else {
                error
            }
        })?;
        if !roll.leaves(&found) {
            return Err(deny_roll());
        }
        let left = found.len();
        Ok(Self { left, ..roll })
    }
    /// Refuses the files `left` beside `view`, which `sealed` precedes, unless
    /// some change of it leaves them. For a process that did not begin that
    /// change: it reads the journal, which is still the authority, and gets
    /// nothing to finish, so it writes no record either.
    ///
    /// A segment that is still being written fits a full and a split roll alike.
    /// It counts as the full one's where nothing holds the fans, and Setup reads
    /// it so too (`WindowsNativeThermalHistory.Read`): no record on disk is a v2
    /// one then, so no build has to read those.
    pub fn explained(
        b: &impl Backend,
        view: &View,
        sealed: &Sealed,
        left: Left,
        mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let found = Self::found(b, view, left)?;
        let changes: &[Change] = if left == Left::Compaction {
            &[Change::Compaction]
        } else {
            &[Change::Full, Change::Split]
        };
        for change in changes {
            match Self::of(*change, sealed, view, &mut join) {
                Ok(roll) if roll.leaves(&found) => return Ok(()),
                Err(error) if !known_capacity_refusal(&error) => return Err(error),
                _ => {}
            }
        }
        Err(deny_roll())
    }
    /// The files `left` beside `view`, in the order they were written. Each is
    /// read once: a store keeps a file open that this read, and shares it with no
    /// one.
    fn found(b: &impl Backend, view: &View, left: Left) -> io::Result<Vec<(String, Vec<u8>)>> {
        if b.read(PENDING, SEGMENT + 2048)?.is_some() {
            return Err(deny_roll());
        }
        let sequence = view.sequence.checked_add(1).ok_or_else(deny)?;
        let names = [
            (name("segment", sequence), SEGMENT),
            (name("checkpoint", sequence), 2048),
            (name("roll", sequence), 2048),
            (STAGING.to_owned(), SEGMENT + 2048),
        ];
        let names = match left {
            Left::Nothing => None,
            Left::Roll(count) => names.get(..count),
            Left::Compaction => names.get(3..),
        };
        let names = names.ok_or_else(deny)?.iter();
        names
            .map(|(name, max)| Ok((name.clone(), required(b, name, *max)?)))
            .collect()
    }
    /// Whether this change leaves the files `found` where it is cut.
    fn leaves(&self, found: &[(String, Vec<u8>)]) -> bool {
        let files = self.files.iter().map(|(name, bytes)| (&**name, bytes));
        let mut files = files.chain([(STAGING, &self.active)]);
        let Some(((last, cut), whole)) = found.split_last() else {
            return false;
        };
        whole
            .iter()
            .all(|(name, bytes)| files.next() == Some((name.as_str(), bytes)))
            && files
                .next()
                .is_some_and(|(name, bytes)| name == last && cut.len() <= bytes.len())
    }
    /// The rows of the journal it leaves.
    pub(super) fn tail(&self) -> &[u8] {
        &self.active[self.active.len() - self.rows..]
    }
    /// Writes the files after the ones an earlier try left, the last of those
    /// again, and replaces the active journal of `view`. Immutable evidence is
    /// published before the journal that names it.
    pub fn finish(self, b: &impl Backend, view: &View) -> io::Result<Sealed> {
        let stage = self.files.len() + 1;
        for (index, (name, bytes)) in self.files.iter().enumerate() {
            if index + 1 >= self.left {
                b.once(self.change, name, bytes, index + 1 == self.left)?;
            }
        }
        // Compares the active journal with `view` before it stages the new one.
        let expected = view.physical.as_deref();
        b.publish_active(self.change, expected, &self.active, self.left == stage)?;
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
