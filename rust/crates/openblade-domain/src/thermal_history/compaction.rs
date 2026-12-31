//! The change that takes replaced curve steps out of an active journal.
use super::*;

/// The progress rows of a curve step that a compaction may drop: applied, or
/// known not to have been submitted. One that needed a reading to settle
/// (`fan_history::RECONCILED`), or that a return has closed, is never one.
const DROPPED: [&[u8]; 2] = [&[0, 10, 11, 12, 13, 30], &[0, 6]];
/// One request of a tail, as `compacted` judges it.
struct Request {
    rows: Vec<Range<usize>>,
    progress: Vec<u8>,
    /// A curve's step, not its entry.
    step: bool,
    owner: String,
    /// What a battery row that names it as the fans' owner holds.
    binding: Option<String>,
}
/// The compaction of `view`, which `sealed` precedes: the same journal without
/// the curve steps that later ones replaced, byte for byte otherwise. Nothing
/// where there is none.
///
/// Held fans keep their journal from rolling, and a curve that runs for days
/// writes a request each minute. A step goes only as a whole request, and only
/// if all of these hold:
/// - It is a curve's step (`CURVE_CONTRACT`) and not its entry, and its rows are
///   exactly `DROPPED`.
/// - It is older than the step or entry that owns the fans now, and of the
///   same Service run: a run that ended is committed to with its rows.
/// - No battery or temporary-charge row names it as the fans' owner.
///
/// What is left must be a valid tail with the same live owners.
pub(super) fn compacted(
    sealed: &Sealed,
    view: &View,
    mut join: impl FnMut(&Entry, &[u8]) -> io::Result<()>,
) -> io::Result<Option<Roll>> {
    let mut requests: Vec<Request> = Vec::new();
    let mut indices = BTreeMap::<String, usize>::new();
    let mut bound = HashSet::new();
    let mut position = 0;
    let before = rows_from(&view.tail, sealed.last.clone(), |entry, row| {
        let index = *indices.entry(entry.request.clone()).or_insert_with(|| {
            requests.push(Request {
                rows: Vec::new(),
                progress: Vec::new(),
                step: false,
                owner: entry.owner.clone(),
                binding: None,
            });
            requests.len() - 1
        });
        let request = &mut requests[index];
        if let Some(fan) = &entry.fan {
            request.step = fan.contract == crate::fan_history::CURVE_CONTRACT && !fan.entry;
            request.binding = Some(battery_fan_binding(entry)?);
        }
        let named = entry.battery.as_ref().map(|b| &b.fan_owner);
        bound.extend(named.or(entry.tfc.as_ref().map(|t| &t.fan_owner)).cloned());
        request.rows.push(position..position + row.len());
        request.progress.push(entry.progress);
        position += row.len();
        join(entry, row)
    })?;
    if before.last.as_ref().is_none_or(|e| !settled(e.progress)) {
        return Err(deny());
    }
    let Some(owner) = &before.owners.fan else {
        return Ok(None);
    };
    let current = *indices.get(&owner.request).ok_or_else(deny)?;
    let mut dropped = view.dropped.clone();
    let mut kept = vec![true; requests.len()];
    for (index, request) in requests[..current].iter().enumerate() {
        if request.step
            && request.owner == owner.owner
            && DROPPED.contains(&&request.progress[..])
            && !bound.contains(&request.binding)
        {
            let rows: Vec<u8> = request
                .rows
                .iter()
                .flat_map(|row| view.tail[row.clone()].iter().copied())
                .collect();
            dropped = dropped.and(&rows)?;
            kept[index] = false;
        }
    }
    if dropped == view.dropped {
        return Ok(None);
    }
    let mut rows: Vec<_> = requests
        .iter()
        .zip(kept)
        .filter(|(_, kept)| *kept)
        .flat_map(|(request, _)| request.rows.iter().cloned())
        .collect();
    rows.sort_by_key(|row| row.start);
    let tail: Vec<u8> = rows
        .into_iter()
        .flat_map(|row| view.tail[row].iter().copied())
        .collect();
    let after = rows_from(&tail, sealed.last.clone(), |_, _| Ok(()))?;
    if serde_json::to_vec(&after.last)? != serde_json::to_vec(&before.last)?
        || after.owners.bytes()? != before.owners.bytes()?
    {
        return Err(deny());
    }
    Ok(Some(Roll {
        change: Change::Compaction,
        files: Vec::new(),
        active: sealed.active(&dropped, &tail),
        rows: tail.len(),
        next: sealed.clone(),
        left: 0,
    }))
}
