//! Room in a journal that keeps something live: which change makes it, and when one
//! is worth it.
use super::*;

/// What a change that keeps everything live in the journal is for (`make_room`).
#[derive(Clone, Copy, Debug)]
pub enum Room {
    /// Room for this many more bytes, now.
    Beside(usize),
    /// Less to write with each later row, where a change is worth it. Every row
    /// writes the whole journal again, and a curve that runs for days writes six
    /// a step. It also keeps a journal from ever running out of the room that
    /// these changes can make.
    Tidy,
}
/// The bytes of replaced curve steps that a compaction is worth: some eight
/// steps. A step then writes 0.16 MB, its share of the compaction included.
pub const COMPACT: usize = 32 * 1024;
/// The bytes of rows before the first live one that a split roll is worth while a
/// curve runs. Each step would write them again six times; but every segment, short
/// or long, costs each later start some 1.5 ms on top of its rows, and stays open.
pub const SPLIT: usize = 128 * 1024;
impl Room {
    /// The next change of `view`, which `sealed` precedes, if one helps.
    /// Compactions come first, since they seal nothing. A roll that would carry
    /// nothing is not one of them: nothing is live then, and `reserve` rolls.
    fn next(
        self,
        sealed: &Sealed,
        view: &View,
        mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
    ) -> io::Result<Option<Roll>> {
        let length = view.tail.len();
        let enough = |taken: usize, worth: usize| match self {
            Self::Beside(needed) => (length - taken)
                .checked_add(needed)
                .is_some_and(|n| n <= SEGMENT),
            Self::Tidy => taken >= worth,
        };
        if length == 0 || enough(0, 1) {
            return Ok(None);
        }
        let compacted = compacted(sealed, view, &mut join)?;
        if compacted
            .as_ref()
            .is_some_and(|c| enough(length - c.rows, COMPACT))
        {
            return Ok(compacted);
        }
        let split = match Roll::split(sealed, view, join) {
            Ok(split) => Some(split).filter(|split| split.rows > 0),
            Err(error) if known_capacity_refusal(&error) => None,
            Err(error) => return Err(error),
        };
        if split
            .as_ref()
            .is_some_and(|s| enough(length - s.rows, SPLIT))
        {
            return Ok(split);
        }
        Ok(match self {
            Self::Beside(_) => compacted.or(split),
            Self::Tidy => None,
        })
    }
}
/// Changes the journal of `view`, which `sealed` precedes, by one compaction or
/// split roll for `want`: the segments and the rows then. `None` where none
/// helps, with nothing written. A caller that needs more room asks again. Rows
/// are never refused here: what still does not fit is `reserve`'s to refuse.
/// The caller has established that no change is unfinished (`namespace`).
pub fn make_room(
    b: &impl Backend,
    view: &View,
    sealed: &Sealed,
    want: Room,
    join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<Option<(Sealed, Vec<u8>)>> {
    let Some(roll) = want.next(sealed, view, join)? else {
        return Ok(None);
    };
    // Beside a row being staged a change could not be told from its leftovers.
    if b.read(PENDING, SEGMENT + 2048)?.is_some() {
        return Err(deny());
    }
    let tail = roll.tail().to_vec();
    roll.finish(b, view).map(|sealed| Some((sealed, tail)))
}
/// The rows that each change for `want` leaves of `tail`, one after the other
/// (`make_room`). They follow from the rows alone, so a caller that lost the
/// result of a change knows it by them.
pub fn made(tail: &[u8], want: Room) -> io::Result<Vec<Vec<u8>>> {
    let mut made: Vec<Vec<u8>> = Vec::new();
    // A compaction and a split roll, each at most once.
    while made.len() < 2 {
        let view = View {
            physical: None,
            tail: made.last().map_or(tail, |rows| rows).to_vec(),
            sequence: 0,
            head: "0".repeat(64),
            dropped: Dropped::default(),
        };
        let Some(roll) = want.next(&Sealed::none(), &view, |_, _| Ok(()))? else {
            break;
        };
        made.push(roll.tail().to_vec());
    }
    Ok(made)
}
