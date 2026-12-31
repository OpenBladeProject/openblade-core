# Thermal history and managed handback v1

This offline Windows migration slice retains the managed product selection, UI,
IPC versions and exact-device command admission. It adds no firmware command or
installation authority. Physical and installed-runtime validation remain separate.

## Grammar and bounds

The production grammar and deterministic engine are in the existing portable
openblade-domain crate, under its thermal-history feature. This feature uses
allocation, serde and SHA-256 with std::io error values; it calls no OS supplier.
The existing allocation-free policy core remains no_std when this feature is off.
The Windows host implements its protected Backend under the original owner writer.
WindowsNativeThermalHistory is the managed reader. Both use the exact UTF-8 vectors
in tools/openblade-windows-host/tests/data/thermal-history-v1.json.

Each raw JSON row is at most 16,384 bytes including its LF. Empty rows, duplicate
members, unknown typed fields, invalid original owner/request/caller identity,
invalid intent digests and contradictory chronology refuse admission. Typed
destinations are Balanced=1 and Performance=2. Progress is 0 Prepared, 1 first
intent, 2 first acknowledgement, 3 second intent, 4 second acknowledgement,
5 Confirmed, or 6 KnownNotSubmitted. Only 0->1->2->3->4->5 and 0->6 settle.
Confirmed retains its reviewed independent paired-read producer guarantee;
KnownNotSubmitted retains its separately positive original transport-retirement
guarantee. Neither grammar nor metadata recovery creates either guarantee.

Readers built with `openblade-domain/hyperboost-exit`
(`service-thermal-hyperboost-exit-v1`) and WindowsNativeThermalHistory also
admit the HyperBoost exit to a battery preset (destinations 3 and 4 only):
0, then 80 first restore intent, 81 first restore acknowledgement, 82 second
restore intent, 83 second restore acknowledgement, then 1->2->3->4->5. The
restore rows never settle: 83 continues only to 1, so a row cannot confirm
without its battery pair, and a restore row after the battery pair, on any
other destination, or without that feature is refused. The
`hyperBoostExitRows` vectors pin both readers.

Readers built with `openblade-domain/hyperboost` (`service-hyperboost-v1`)
and a WindowsNativeThermalHistory whose artifact names that capability also
admit owned HyperBoost rows: destination 100 with a null requested override,
on the pair chain 0->1->2->3->4->5 or 0->6. A restore row, a Custom chain, a
requested override or a skipped setter is refused, and so is any destination
100 row without the feature or that capability. An unsettled row is handed
back as `pending` family `hyperBoost` (1-4) or `abandonedPrepared` (0). The
`hyperBoostRows` vectors pin both readers.

The legacy raw journal is imported unchanged as segment 1 at the first rollover.
Each immutable segment and active raw tail is bounded to 1 MiB. A segment ends
settled and a new operation starts with Prepared. Request chronology is checked
across segment boundaries; segmentation cannot restart the same request.
Original row bytes remain intact indefinitely. So does every owner record: old
closed runs move into sealed files that give back their exact records
(windows-native-package-epochs.md, Sealed runs). No original
row is relabeled to the checkpoint publisher. Segmentation resets no owner or
attempt budget and frees no native transaction ID.

Files under owner/thermal-history use checked unsigned 64-bit counters:
segment-NNNNNNNNNNNNNNNNNNNN.bin contains exact raw rows. The corresponding
checkpoint file has LF-separated fields, ending in LF:

    OpenBlade.ThermalCheckpoint.v1
    sequence
    previous checkpoint SHA-256 (64 zeroes for sequence 1)
    exact raw segment SHA-256
    raw byte length
    row count
    service-thermal-mutation-v1/rows-v1

The roll file has header OpenBlade.ThermalRoll.v1, old physical active SHA-256,
new empty active SHA-256, checkpoint SHA-256, and the same producer/schema contract.
Both records are at most 2,048 bytes. Counter spellings are canonical decimal;
hashes are lowercase hexadecimal. Checkpoints form a checked contiguous chain.
A full authentication streams one bounded segment at a time and checks the
complete namespace; missing, extra, unknown, out-of-order or corrupt files
remain fenced. A process does it once (`The head a process keeps` below).

After rollover, thermal-mutation.journal contains header OpenBlade.ThermalActive.v1,
sequence, checkpoint SHA-256, contract, a blank line, then the bounded raw tail.
Before Prepared, Storage serializes the exact operation row and reserves the
complete progress rows of its destination's longest legal chain: six for a
preset pair, ten for Custom, and ten for a battery preset when the HyperBoost
exit is compiled, whose direct pair then leaves four unspent. An oversized
operation or unavailable reservation fails before Prepared and before firmware intent.

### Records of format 2

Both readers also take two changes that make room while something is still live:
held manual fans, a temporary full charge or owned HyperBoost. Every byte follows
from the active journal and the segments before it. A process finishes only the kind of
change that it began. When the Service writes them is in
[Making room beside something live](#making-room-beside-something-live).

**Split roll.** The segment ends at the last row that settled with nothing live
after it. The rows behind it are carried into the new journal byte for byte, so
whoever is live stays in the active rows, where every reader looks for it. The
roll file then is

    OpenBlade.ThermalRoll.v2
    old physical active SHA-256
    new active SHA-256, with the carried rows
    checkpoint SHA-256
    byte length of the carried rows
    SHA-256 of the carried rows
    service-thermal-mutation-v1/rows-v1

A roll that carries nothing keeps the v1 record. A segment under a v2 roll leaves
nothing live. The next journal, and later the next segment, begins with the carried
rows, and the old and the new digest are checked against them, until a compaction
takes some of them out.

**Compaction.** The active journal is replaced by itself without the curve steps
that later ones replaced. A step goes only as a whole request, and only if:

- it is a curve's step (the v4 fan contract) and not the entry, with exactly the rows
  0, 10, 11, 12, 13, 30, or 0, 6. One that needed a reading to settle (90) stays;
- it is older than the request that owns the fans, and of the same Service run;
- no battery or temporary-charge row names it as the fans' owner.

The rows that are left must be valid by themselves, end in the same row and leave
the same owners. The journal then begins with

    OpenBlade.ThermalActive.v2
    sequence (0 before the first segment)
    checkpoint SHA-256 (64 zeroes for sequence 0)
    how many requests were taken out since the last checkpoint
    digest over them
    service-thermal-mutation-v1/rows-v1

and a blank line. The digest starts from 64 zeroes and takes one request at a time,
in the order of their first rows: the SHA-256 of the LF-separated lines
OpenBlade.ThermalDroppedRequest.v1, the digest before it and the SHA-256 of the
request's rows. It says how much was taken out and stands for those exact rows, but the rows are
gone: nobody can compute it again from what is left. The next
checkpoint keeps the count and the digest as OpenBlade.ThermalCheckpoint.v2, between
the row count and the contract. A v2 active journal or checkpoint names at least one
request; without one the v1 record is written.

The vectors in thermal-history-v2.json pin both readers: the result of each change,
every cut of it, and histories that break one rule each. generate-thermal-history-v2.js
beside them writes them from this section and from neither reader. An older reader
refuses each v2 record by its header.

### Temporary-charge source cancellation IDs

A temporary-full-charge enable row (`tfc`) reserves eight `cancel_ids` for
its automatic source cancel, and an automatic cancel row (`origin` set) names
them as its `ids`. A cancel whose earlier attempt sent some of them draws
fresh IDs instead, and its row names the reserved ones in the optional member
`superseded_ids`, placed after `cancel_ids`:

- `superseded_ids` is valid only on an automatic cancel (`enabled` false,
  `origin` set). It is eight IDs, disjoint from the row's `ids`, and
  `cancel_ids` stays null. An explicit null is refused.
- The journal binds every automatic cancel to its live enable by
  `cancel_ids == superseded_ids`, or `cancel_ids == ids` when the member is
  absent.
- The first superseding request replaces the reserved IDs for that enable.
  The journal refuses any other automatic cancel request of the same enable
  after it, with reserved or fresh IDs, until the next temporary-charge 72
  or 73 row. So one enable's cancels send at most two ID sets.

Rows without the member keep their bytes, canonical form and intent digest,
and no existing row changes meaning. A reader that predates the member
refuses a row that carries it: the Rust domain type denies unknown fields, and
`WindowsNativeTemporaryChargeHistory` admits only its exact member set. That
refusal is permanent for the whole history. Managed recovery stops with
`NativeRecoveryException` (`FirmwareOwnerUnresolved`), and native
`Storage::open_with` fails. A row with the member stripped and rehashed is still
refused, because its `ids` no longer match the enable's `cancel_ids`. The
shared vectors in
`tools/openblade-windows-host/tests/data/temporary-charge-history-v1.json`
cover the valid sequences and each refusal for both readers, including a tfc
row with one unknown or duplicated member and an unchanged intent.

`service-thermal-mutation-v1/rows-v1`, the `tfc` contract
(`service-temporary-charge-v1/rz09-0581-v1`) and the `service-temporary-charge-v1`
capability keep their names only because no release has shipped a
temporary-charge reader yet: it first appeared in a882588c, which no tag or
`main` contains. The first release that ships the temporary-charge reader must
include the `superseded_ids` member in both readers. If it does not, adding the
member later needs a new `tfc` contract and capability.

Handback needs no new record field, since the record carries no transaction
IDs. A fresh retry is handed back by its progress and desired state like any
other cancel: a crash after its Prepared is an abandoned Prepared, after its
70 or 71 a pending temporary-charge write whose target reads the charge off,
and after its 72 nothing. The enable's charge stays live until the retry
confirms.

Before any job runs, a new Service process quarantines in its transaction
pool the journal IDs whose replies an earlier process may have left in the
mailbox (`transaction_seed`). Reading a reply does not clear it, and a new
process has answered nothing, so a confirmed request's IDs are as exposed as
an unsettled one's. The seed takes every ID that each family's newest fan,
battery and temporary-charge request may have sent, whatever its progress:
a fan record's `preflight`, `ids` and `cleanup`, a battery record's `ids`, and
a temporary-charge record's `ids` and `superseded_ids`. It adds the
reservations of the owners still live at the end of the journal (a manual fan
owner's `cleanup` and a temporary-charge owner's `cancel_ids`). It then takes,
newest first and as far as its limit allows, the IDs of known-not-submitted
(6) requests and `superseded_ids` sets. A retired fan request adds its
`preflight` and `ids`, not its `cleanup`: the newest fan row can be an older
owner's settle-only 51, which sends no 07/8C, so the retired request's
preflight can hold the newest 07/8C reply. Older settled requests, the
reservations of replaced owners and performance rows add none. Neither does
an earlier request's reply to a command that the newest request of its
family did not send again, such as a setter it never reached. With
keyboard Driver-mode ownership, the seed first takes the four IDs that
`keyboard-driver-mode.bin` names: the newest claiming 00/04 job's
baseline, setter, readback and spare, whatever the record's state, or,
after a revert, the IDs of the record that job's claim replaced. A
record that is absent, unreadable or refused adds none. At most 80 are
taken: the largest live set (78, the record's four included) always fits,
and 174 of the 254 IDs stay free. That is twice the most IDs reserved at
once (66: a live fan owner's whole record, a temporary-charge owner's
cancellation, the next fan request with its Custom levels, and a read with
its Custom levels). Mutation jobs run one at a time, so a Driver-mode job is
such a next request. Three such peaks would not fit beside any limit that
holds the live set. The journal format is unchanged.

The seed reads the journal as release does (`journal_read_release`). That
authenticates the active tail and, unless this process already did, every
archived segment, opening the historical package files that prove each battery
and temporary-charge row's producer, but never finishes a roll. Beside an
unfinished roll it reads the old journal. No later mutation follows: a process
that starts over an unfinished roll does not follow a clean end and never writes
([restart continuity](windows-native-package-epochs.md#restart-continuity)).
The seed searches only the active tail, so a request in an archived segment adds
nothing. A failed read is retried once. A read that fails fatal admission is not retried; the source
keeps that failure, as its own reads keep it. So an owner store inconsistent
with the journal, which `join_row`'s original owner binding rejects, stops
the Service at start, including the provisional start of a new package: the
startup status probe fails with the kept failure and the Service never
reports RUNNING. Before the seed, such a Service started and failed at its
first capture. A journal that still cannot be read or validated adds none,
which is the window before this seed, and an absent one does not delay
startup.

## Making room beside something live

Every row writes the whole journal again, and a held curve writes six rows a step
for as long as a game runs. A Service with `service-fan-curve-v1` therefore keeps
the journal small with the two changes of format 2 (`thermal_history::make_room`).
One without that feature reads them and never writes them.

- **After an applied curve step** (`Storage::tidy`), once 32 KiB of replaced steps are
  in the journal, it takes them out. That is about every ninth step. Once 128 KiB of
  rows stand before the first live one, it seals those. The step is over by then, so
  this uses none of its time, and the loop still holds the write gate, so no other
  change is under way.
- **When a request's rows do not fit** (`Storage::make_room`), before its first row:
  a fan, battery, temporary-charge or performance change beside held fans, a live
  charge or owned HyperBoost. It takes the replaced steps out if that is enough,
  seals the earlier rows if that is enough, and otherwise does both. While a curve
  runs, the change after each step has already kept that room free.

Nothing live, open or uncertain is ever taken out or sealed: a journal whose last
request is not settled is not changed, and Stop, an unplug's handback and Setup find
the same owners in the same rows as before. The 64 KiB kept for the fans' return and
for the HyperBoost exit are not this change's to use. It counts them as needed, and
where it cannot make enough room, the request is refused as before.

A split roll writes its files in the order of any roll. A compaction writes only the
new journal beside the old one and then gives it the name, so it seals nothing and
leaves no file. A cut in either is finished as a cut roll is
([below](#publication-and-metadata-recovery)).

A change after a step is no part of a request. If one fails, the Service reads the
journal again for up to half a second, which finishes what was begun. A journal
that is still the old one costs nothing: the next step tries again. Only if it
cannot be read does the process take no other change until it ends, as after a
failed row.

### Why no older version meets these records

An older reader refuses a format 2 record by its header, so three rules keep one
from having to read it:

1. A release with both readers comes before the first package with
   `service-fan-curve-v1`. So the version that an update replaces can read them.
2. Setup refuses to install a native package without `thermal-history-record-v2` over
   a history that has such a record, before it changes anything. The installed
   version keeps running.
3. A native Service writes only after Setup has retired the version before it, and a
   retired version never starts again. If an update fails before the new Service
   first starts, the old files come back, and the new Service has written no row. If
   it fails later, nothing is put back: the next step is to repair or to install a
   version that can read the history
   ([package epochs](windows-native-package-epochs.md)).

### What Setup can and cannot check afterwards

- After a cut change, Setup commits to the rows that stay once the change is
  finished, not to the ones that it was taking out. Both are read from the same
  files, and the process that began the change leaves the same commitment when it
  finishes it.
- A split roll repeats the live rows at the start of the new journal and writes down
  their length and digest. That can be compared until a compaction takes some of them
  out. From then on the digest in the roll file only says what they once were. The
  sealed segment, its checkpoint and the chain are checked as before.
- The count and digest of rows that were taken out are a record of the Service about
  its own finished steps. They prove no fan state and settle nothing.

## Publication and metadata recovery

A roll creates four files, each only after the one before it is flushed and
read back: segment-N, checkpoint-N and roll-N, then
thermal-mutation.journal.rollover with the new journal, which finally takes the
journal's name. The old journal is compared right before that rename. Until the
rename it stays the authority, and it still holds every row the segment
repeats. The rename is flushed, and the new journal is read back under its
name. The Service writes, flushes and reads back each file through the one
handle that created it, held without sharing. A virus scanner or another
program that opens new files at once can therefore not come between a file and
its readback, which would fail the roll.

A crash, a power loss or a full disk can cut this anywhere. What is then on disk
is the old journal and the first one to four of these files, or already the new
journal. `Roll` (`thermal_history.rs`) and `WindowsNativeThermalHistory.Read`
judge those files the same way, from the journal alone:

- They are the first files in the order above, numbered right after the
  journal's sequence, with nothing else beside them.
- Every file but the last holds exactly the bytes that follow from the journal.
  The last was being written, so it may hold anything up to its full length, or
  nothing.
- The journal ends in a settled row and there is no
  thermal-mutation.journal.pending. A roll never starts otherwise, so an open row or a
  staged one is never hidden behind it.
- The journal has the row where such a roll ends. A full roll ends at the last row and
  needs only that no fans are held: a charge or HyperBoost that is live is sealed with
  the rest, also from the first row on. An exit of owned HyperBoost makes such a roll
  once refused exits have used its reserve, and so does a request beside a charge that
  an earlier run turned on. A split roll needs a row after which nothing was live.

The finished segment tells the two apart. One that is still being written, with no
checkpoint beside it, may be either's. The process that began the roll remembers which
it was and finishes that one (`Roll::unfinished`). Every other reader counts it as the
full one's unless fans are held (`Roll::explained`), gets nothing to finish, and writes
nothing. So a short segment never asks for a build that reads the records of format 2,
and no process turns another one's full roll into a split one.

A compaction writes only thermal-mutation.journal.rollover. That file without a
segment, checkpoint and roll file is a compaction's, and is judged by the same
rules: the journal ends in a settled row, holds the fans and has a step to take out.

| Who finds them | What it does |
| --- | --- |
| The process whose roll failed | Finishes the roll for the same request, or else at its Stop, before it retires its run: it writes the last file again and the ones after it, then renames. A cut there leaves the same kind of files. |
| A later Service process | Reads the old journal and changes nothing. The run that rolled is still open, so the process is recovery-only. |
| Setup, with the proven exit of the process that rolled | Reads the old journal, commits to the digests of the files, retires the generation and changes none of them. |
| Anything else, such as a reader without that proof, or a run that is Retired | Refuses. |

A request makes the room for all its rows before its first one. When that fails,
it reads the journal once more, for a preset, fan or battery change alike
(`Storage::reserve_rows`): that read finishes the roll, and the request goes on.
So a file that is held for a moment, or one failed write, costs the user
nothing. If another program holds the journal, the request first waits 25 ms.
The second try needs a new authorization, so there is none during a suspend or
after a Stop. If the PC has already resumed, the second try runs, and the request
then ends before its first setter, because its own authorization is gone. The
second try finishes only a roll that this process began, of exactly the rows
that the request saw, and it takes a journal as the new one only if its last
sealed segment holds exactly those rows. A lack of room that is known, or lost
custody, is not tried again. A program that opens the owner record that every try
proves first does not end the custody, because the Service keeps that record open
itself ([Package epochs](windows-native-package-epochs.md)).

The rename of the new journal waits for whoever holds one of its files, half a
second for a request and one second at most at a Stop
(`held_file::rename_over`). After that the old journal keeps its bytes, and the
roll is unfinished as after any other failure. Once the new journal has its
name, the roll is done, and it is read back whatever the time.

The second try authenticates the whole history again, about 14 ms of CPU time
for each sealed segment. It has at most half a second, and never more than is
left until the request's deadline, because a Stop that arrives meanwhile waits
for it. It does not begin if the last authentication took longer than that,
which is at about 35 segments. The request's rows are timed only after it, so a
request that is left with too little time for them still ends as too slow,
before its first setter, and the next one works.

If the second try fails too, or has no time, the request fails with the first
error. The process then takes no other change until it ends (`Storage` gives
the journal up), so no later request reads the journal. Its Stop is the point that
always comes. Only a request of another Windows user opens the journal afresh
before that, and that read finishes the roll. The Stop has the time that its
other last records have (`Store::finish_roll`). It authenticates the whole history again, begins no
file after that time, and tries again while another program has a file open. If
it finishes the roll, the run ends as Retired and the next start may write. If
it cannot, the run stays open as before, and the error that ends the Stop names
the cause.

Rows are never lost or counted twice: the finished segment and the carried rows
are exactly the rows of the old journal, and the generation commitment follows
the rows, not the files. A compaction takes rows out of its own run only, so the
commitment of a run that ended does not change. Beside a cut compaction Setup
commits to the rows that finishing it leaves, so its proof holds before and after.
Only the process that began it finishes it. Files that break any of the rules
above refuse everywhere and stay as they are, with the reason that they are files of
a roll that the journal does not explain. A stage named thermal-mutation.journal.pending always preserves
possible firmware-submission ambiguity; no roll starts beside it, consumes it,
deletes it or reclassifies it. Finishing a roll sends no firmware command,
publishes no Retired record and replays nothing.

A stage that admits writes after a crash has to finish the roll before its
first row. No such stage exists today.

## The head a process keeps

The native owner store authenticates every sealed segment, checkpoint and roll
once in a process: at its first journal read, which is the owner continuity
check (`clean_end`) before the first row, under the owner writer lock it
already holds. It keeps what the next row needs of them (`Sealed`): the last
sequence, the last checkpoint's SHA-256 and the last sealed row. It also keeps
every sealed file open with no sharing (`Kept`). Rows, formats, the order of
durable writes and what Setup reads are unchanged.

A row (`journal_replace`) then does this, whatever the number of segments:

| Step | What it proves |
| --- | --- |
| Read the active journal | It names the kept sequence and head, and its rows are the ones the caller extends |
| Look for the rollover stage and list `thermal-history` | No roll is unfinished, and there are exactly three files for each segment, so none was added |
| Check the new rows, once, after the last sealed row | The grammar, the request order across the boundary, and each row's original owner and producer |
| Read back the stage through its own handle | The bytes that will be renamed are the new journal |
| Read the active journal before the rename | It is still the one the rows extend |
| Read it again after the rename and flush, through a new open | The name now holds the new journal |

Each read first proves the owner custody. The new rows must start with the rows
on disk, so the ones on disk are checked as part of the new ones: a replacement
that is no append is refused, and so is one that would complete a torn last row.
A read (`journal_read`) is the first two steps and a check of the tail. A
reservation adds nothing unless it rolls.

What finds a sealed file that changed while the process runs:

- Changed, replaced, renamed or removed: Windows refuses it. The files are held
  without sharing, which also stops an administrator's ordinary tools. The files
  a roll seals are held from their creation on.
- Added: the list of names finds it at the next read or row. A row lists them
  before it stages, so a name added between that and its rename lets this one
  row through, with the setter it announces, and refuses the row after it.
- Another head, sequence or tail in the active journal: every read and row
  compares it.
- A changed access list, a new hard link or a reparse point: sharing does not
  cover those, so the next process start finds them, where the next row did
  before. None gives anyone the bytes to change while the files are held.
- Anything below the file system, such as a raw disk write or a failing disk:
  only the full authentication of the next process start finds it. Before, the
  next row did. The rows that follow carry only the head this process
  authenticated, so the next start refuses the history instead of accepting the
  change.

Each operation takes the kept head and its files out of the store before it
reads the journal, and puts them back only when all of it succeeded. A roll puts
back the head of the exact bytes it sealed and read back. A failed read, a
failed or uncertain write at any point of a row or a roll, or a panic drops
them: the next operation authenticates everything again, finishing an unfinished
roll of its own process, or refuses. A capacity refusal is decided
before anything is written and keeps them. An orderly end closes the files
before it releases the writer lock. After a kill Windows closes them in any
order, for some milliseconds, which Setup and the next start do not meet because
they wait for the end of the process.

A start seals old owner runs after it read the journal and before it opens its
own run, so it does that with a kept head, never between two rows of a recipe.
The owner history is then loaded again. It must end in the same record, whose
predecessor digests name every record before it, so the owners that the sealed
rows were joined to are the same and the head stays, also when the seal itself
failed. A history that no longer reads, or that ends in another record, drops
the head.

### What a row costs

Measured with the real store over real files, each segment at its full 1 MiB of
preset rows, in an optimized build on a busy development laptop
(`the_cost_of_a_row_by_sealed_segments`, run by hand with
`--release --features service-fan-mutation-v2 -- --ignored --nocapture`). Only
the security verdict is injected. Milliseconds of CPU time and, after the slash,
of elapsed time:

| Sealed segments | Start, before | Start, now | One row, before | One row, now | Preset request, before | now | Fixed fan, before | now | Stop handback, before | now |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | 1 / 1 | 1 / 1 | 6 / 12 | 7 / 19 | 65 / 86 | 34 / 110 | 167 / 204 | 89 / 208 | 125 / 130 | 31 / 130 |
| 1 | 6 / 6 | 5 / 5 | 54 / 62 | 3 / 13 | 344 / 438 | 31 / 106 | 641 / 690 | 94 / 221 | 380 / 387 | 73 / 138 |
| 2 | 9 / 10 | 9 / 9 | 98 / 107 | 5 / 15 | 625 / 663 | 29 / 109 | 979 / 1,099 | 99 / 199 | 573 / 623 | 52 / 137 |
| 4 | 37 / 37 | 31 / 32 | 380 / 380 | 4 / 20 | 2,271 / 2,615 | 28 / 85 | 3,781 / 4,325 | 109 / 181 | 2,068 / 2,815 | 52 / 105 |
| 16 | 309 / 306 | 219 / 214 | 3,083 / 3,210 | 2 / 15 | 17,651 / 49,875 | 28 / 83 | 29,089 / 123,070 | 78 / 184 | 16,328 / 87,789 | 47 / 124 |

A preset request is 6 rows, a fixed fan request 10, and a Stop handback 6 rows.
The start is one full authentication. The cost of a row still grows with the
active tail it checks and rewrites, at most one segment: 18 / 29 with a full
one.

The measurement now runs over an owner history whose first 64 runs are sealed.
That changes no row: with 0 and 16 segments a start costs 2 / 2 and 188 / 194, a
row 3 / 14 and 5 / 13, and a preset request 18 / 86 and 21 / 79.

### What a long curve costs

Measured the same way with `the_cost_of_a_thousand_steps` and
`the_cost_of_small_segments` (feature `service-fan-curve-v1`), on a laptop busy
with other builds: 1,000 steps of one held curve, entered over 900 KB of older rows.

| What | How often | Median, longest | Written |
| --- | ---: | ---: | ---: |
| A step, its six rows | 1,000 | 92 ms | 0.16 MB, with its share of the changes |
| Taking replaced steps out | 111 | 20 ms, 0.8 s | 10 KB |
| Sealing the older rows | 1 | 73 ms | 0.94 MB |

The journal never grew past 43 KB, and the run sealed one segment. The changes run
after a step, so their time is not part of any step's.

The same 16 MiB of rows cost a process start 285 ms in 16 segments of 1 MiB,
360 ms in 64 of 256 KiB, 468 ms in 128 of 128 KiB and 623 ms in 256 of 64 KiB. So a
segment costs some 1.5 ms besides its rows, which is why a running curve waits
for 128 KiB before it seals.

### Whether segments ever need folding

Not for the features that ship today. A segment holds about 550 preset changes
or 50 to 100 fixed fan sessions, and each sealed one adds about 14 ms of CPU
time to a process start, 1 MiB of disk and three open files. Fifty preset
changes a day seal about 33 segments a year, half a second at each start. Fifty
fixed fan sessions a day seal 180 to 365, which is 2.6 to 5 seconds after a
year.

Only the start grows, so its cost decides when folding is worth it. About 70
segments cost one second, which is where to look at it again. Folding would
need a record that both readers accept in place of the original rows, and none
exists: no segment is folded or deleted.

Fan curves (`service-fan-curve-v1`, not packaged) write six rows for an applied
step, some 3.95 KB. Kept whole, a segment would hold about 245 steps before the
space for the fans' return, one session of a game. The replaced steps are therefore
taken out ([Making room beside something live](#making-room-beside-something-live)),
and a curve seals no segment of its own: only what stood before it, once.

## Positive managed admission and proof compatibility

AcquireRetiredOwner parses the complete owner chain and thermal namespace under
the owner writer. Each raw row joins exactly one original Active owner record.
Every production proof route then checks the original signed package/generation,
startup policy, process launch and independent transport drain. Original custody
is acquired before the owner writer, including historical thermal generations
used by direct retirement. Current owner identity cannot replace those joins.

The stable generation commitment starts with SHA-256 of canonical lines headed
OpenBlade.ThermalGeneration.v1 and installation, epoch and service artifact ID.
For each original row in order, SHA-256 of OpenBlade.ThermalGenerationRow.v1,
previous generation digest, exact row SHA-256 (including LF), and original Active
owner-record SHA-256 extends it. Physical boundaries do not affect this digest.

OpenBlade.ThermalHistory.v1 commits sequence, checkpoint head and exact physical
active digest (or explicit known-empty). Beside an unfinished roll it is
OpenBlade.ThermalHistory.v2, with the digest of each of the roll's files after
them, and beside an unfinished compaction OpenBlade.ThermalHistory.v3, with the digest
of its stage. OpenBlade.NativeOwnerHistory.v2 commits
the legacy owner-chain commitment and fresh thermal commitment. Truly no-thermal
history keeps its existing v1 owner commitment.

Thermal producers require NativeRetirementProof.v3: the existing seven v2 fields
followed by the stable generation thermal digest. Global owner/thermal admission
is always fresh; retained-generation comparisons separately include the stable
thermal field. PublishProofSnapshot, ParseResolution, RequirePreservedResolution
and all RequireDrained consumers understand this version together. Existing v1/v2
snapshots remain preserved; v1/v2 proofs cannot certify thermal settlement.
A preserved v2 terminal can survive a fresh v3 read only when the independently
authenticated original generation has the explicit empty thermal digest. Adding
any original-generation thermal rows removes that compatibility; no old proof
can substitute for their settlement commitment.
Existing v2 opaque resolution/generation envelopes retain their explicitly parsed
inner proof version and field count.

A rollback reader must implement this grammar and v3 proof contract before a
mutation-capable producer is activated. Compatible rollback uses a fresh epoch,
including an identical package. Previous readers explicitly refuse thermal
history/new namespace, and current retirement refuses a legacy producer claiming
thermal rows. No evidence is deleted to make an incompatible predecessor start.
This stage performs no producer activation, packaging default switch or install.

## Native-to-managed handback

A thermal producer that crashed, or whose Stop found this journal in doubt,
leaves its terminal owner record Active or Retiring. Setup's
RetireRecoverableSelection, under the exact reacquired custody of that epoch,
proves that process exited: its launch record exists and no drain does. The
proof is held in memory as the expected attempts/exited-PID-CREATED.bin, with
the lines OpenBlade.NativeAttemptExited.v1, epoch, launch-record SHA-256, PID
and creation time. Attempt history, thermal classification, the handback record
and the retirement proof are all validated with that in-memory exit. Nothing is
written until every refusal check passes; a refused retirement leaves the
attempts directory byte-identical. The commit sequence is then: handback record,
proof snapshot, exit marker, retirement. The native launcher refuses the unknown
marker name, so the marker is published only directly before retirement. A crash
anywhere in the sequence reruns from the same evidence. A handback record
already published is reused when it carries the same epoch and history
commitment. One that holds only standing state (below) is written anew, because
the Service may have run again and settled it since; any other existing record
refuses. The proof snapshot and exit
marker already published must be byte-identical and are reused. Other readers
accept only an existing exact marker. Metadata-only producers never publish one,
and only the custody holder of that epoch receives the exit.

The handback is one-way. Native never settles the handed-back tail, and every
reader without a proven exit requires settled history, so no later native
generation can own firmware state after a handback; managed holds those
obligations from then on. Which ends of a Service retire and which Setup refuses
is one table in [the package
guide](windows-native-package-epochs.md#how-a-process-ends).

With that exit, the tail is classified instead of refused. Every unsettled or
owned row must belong to the exited owner:

- pending: an open frontier past its last unsent step, a possibly submitted write;
  the HyperBoost exit's restore rows (80-83) are pending only for Battery Saver
  or Battery Balanced;
- abandonedPrepared: an open frontier at Prepared (0) or fan release
  preparation (31), neither of which has sent a setter;
- ownedFan: manual fan control the exited owner held (progress 30, or a 90 row
  that proves manual fans, which is recorded as 30);
- liveTemporaryCharge: a temporary full charge the exited owner itself started
  (rows 72 and 73). One started by an earlier owner is not handed back.

These are the items of a run. The owner directory can also hold standing state,
which outlasts the run that left it, so it is handed back after a clean Stop
too, for the last generation in the owner history:

- oneShot: the one-shot laptop controls whose change was never confirmed or did
  not take effect, from the entries of laptop-control-pending.json, with their
  requested values and the laptop they belong to;
- driverMode: the keyboard Driver-mode record when it says AcquireIntent, Owned
  or ReleaseIntent;
- ownedHyperBoost: the HyperBoost entry that is still in effect. A confirmed
  entry ends with a later confirmed performance change. An entry sealed by a
  journal roll is no longer in the active journal and is not reported.

[Records beside the journal](#keyboard-driver-mode-record-in-setup) says which
contents of the two files refuse instead.

Standing state stays in the owner directory after managed took it over, and a
later native version inherits it. Managed can have a newer request by then, so an
item is handed over once. Each item names the run that left it: the Driver-mode
record and the HyperBoost row by their owner, and each entry of
laptop-control-pending.json by its Owner member. An item is left out when the
generation of that run, or a later one before the last, has a resolution in which
managed finished that kind of item (NativeHandbackTakeovers). Managed resolves
only the last generation, so the resolutions of the earlier ones are final and
every start derives the same handback. The resolution of the last generation itself is
not used, because it is bound to that handback. What managed did not finish is
handed over by the next generation that had a run. A request that the later
version made itself names its own run, and is handed over also when it repeats an
earlier one. An earlier record or resolution that cannot be read refuses.

A staged thermal-mutation.journal.pending is preserved and its SHA-256 committed,
whatever it holds and also when it holds no bytes.
The files of an unfinished roll are read as described
[above](#publication-and-metadata-recovery). They are no handback of their own,
because the journal still holds their rows.

The record lives in the handed-back generation's own directory of the native
namespace, ProgramData\OpenBlade.NativeEpochs\EPOCH\handback.json, beside the
history it is bound to, and shares that history's lifetime. Setup writes it
through the same epoch-files view that holds custody, with that view's
exact-path, non-reparse, trusted-ACL checks. Because it names user SIDs,
requested settings and override digests, the record and its resolution are
published with the private-custody recipe: a protected DACL granting only SYSTEM
and Administrators, owned by Administrators, rather than the namespace's
inherited read access for Users. Ordinary reads accept that descriptor.
Uninstall and purge removes ProgramData\OpenBlade but not the native namespace,
so a start after purge still finds the record and its resolution together with
the history that binds them. The record holds its schema, the
history commitment, the record commitment, the items with their original request,
user SID and target, the staged-journal digest, and the SHA-256 of each user's
preserved manual-overrides.json.pending. The parser admits only the slot, family
and progress that classification produces, and refuses a temporary charge with
protection off. A resolution without its record, or a record path that cannot be
published, refuses retirement.

A record without standing state has schema 1, byte for byte as before. Standing
state gives it schema 2: the three members oneShot, driverMode and
ownedHyperBoost at the end, one line for each under the same names in the history
commitment, and the v2 headers of both commitments. A managed version that knows
only schema 1 cannot use such a record. After a clean Stop it expects no record
at all, so its custody gate refuses and its Service does not start. With a
one-shot record or a Driver-mode intent in the owner directory it does not start
either, whatever the end was. Only after a crash without these does it start: it
refuses the unknown members and keeps performance, fan and battery writes
paused. This reader names a schema it does not know: "Native handback record has
schema 3, which this version of OpenBlade cannot read."

The history commitment is the SHA-256 of canonical lines headed
OpenBlade.NativeHandback.v1, or v2 with standing state. NativeRetirementProof.v4
appends the v1 commitment of the items of the run to the eight v3
fields, only for a generation that has any; other generations keep
byte-identical v3 proofs. Standing state stays out of the proof because a later
native owner may settle it, while a proof never changes; the owner commitment
in the proof covers both files as they were. Retained and fresh proofs compare every thermal field
and must have the same version. The only cross-version match is the existing v2
to v3 empty-thermal case. The record commitment additionally covers the
pending-override digests (OpenBlade.NativeHandbackRecord.v1 or v2). Custody recomputes
the history commitment at every start, so a change to classification, to these
lines or to the record encoding would block every handed-back machine. The
known-answer vector tests/Fixtures/Parity/native-handback-record-v1.json pins,
for a classified journal and for a record using the other slots and a staged
journal, both sets of commitment lines, their digests and the exact record
bytes; change that format only with a new versioned header.
native-handback-record-v2.json does the same for schema 2, after a crash and
after a clean Stop, from the journal and both records to the record's bytes.
Setup's reader and the Service's store both read it. No packaged build could
leave standing state, so no retired generation gained an item.

At every start, the Service's mandatory native custody gate reacquires the
retired owner and recomputes the handback from native history. Custody refuses
a handback record or resolution beside any generation it does not hand back.
The one exception is a readable record of standing state alone beside a
generation that had a run: once a later native owner has settled that state, the
record is history. Startup admission carries the generations it does hand back, with their
fresh history commitments, to the Service through ServiceMailboxHandoff, which
the hosted ServiceMailboxCustodyStartup opens before Worker. The store reads that
binding lazily; its first read is unexpected-exit startup in Worker, after every
hosted-service constructor. The
Service adopts a record only for a generation in that binding and only when its
history commitment matches. A bound generation without a record, a record that
differs from its history, or unresolved items from more than one generation keep
performance, fan and battery writes blocked. An admission that never opened, or
a custody refusal, is not read as "no handback": it propagates as the custody
failure it is. An empty binding reads nothing. Records are never deleted. The
Service does not check the v4 proof itself: the custody gate already recomputes
the same commitment from the same authenticated history, so the proof adds no
independent evidence.

Standing state writes nothing to the laptop:

- HyperBoost is reported once: "The previous native service may have left
  HyperBoost on. OpenBlade did not change it; turn it off if you don't need it."
  After a crash while it was turning off, it may be off already. As for any
  HyperBoost that managed did not start, performance and fan changes from
  profiles wait until it is off.
- Driver mode is reported once. Managed's keyboard owner reads the mode before
  it writes it, so it finds whatever native left.
- The one-shot controls are merged into managed's own
  laptop-control-pending.json (NativeOneShotImport). Native's request replaces an
  entry that managed has for the same control, because it is the newer one, and
  waits for a fresh reading; a missing entry is added. The merged file is saved
  before the item is resolved as "imported". A stop between the two repeats the
  merge, and until then managed sends no one-shot control, so the repeat never
  replaces a newer request. That holds as well for a start that cannot read the
  handback evidence. Managed's existing
  read-only reconciliation then clears an entry the laptop confirms and keeps
  any other as an answered request, which is not sent again. Until the import is
  saved and resolved, every control write is paused. It also waits while
  managed's file holds entries of another laptop that can be read back, so
  neither side loses one.

Beside a schema 2 record the resolution has the header
OpenBlade.NativeHandbackResolution.v2 and one more field for each of the three.

Unresolved items of a run start the unexpected-exit recovery path. Pending performance,
fan and battery writes, and a live temporary charge, become pending write
confirmations. They block Reapply and convergence until a fresh read resolves
them. A target comes from the record, not from user configuration, so these
confirmations resolve while recovery still waits for the active user; deferred
recovery can complete only once nothing is pending. A match is confirmed, and a
difference is reported as an external change for an explicit reapply. An
unreadable value stays pending. Thermal channels that still disagree after the
read's own retry resolve as a difference only when the next fresh observation
reports the same disagreement, which rules out a transition still in progress;
any other result restarts that count. The report then states that thermal
changes cannot be applied until both channels report the same state, because
every thermal write is refused while they disagree. Each outcome is persisted
to EPOCH\handback.resolved, beside the record and bound to its record
commitment, before the Service acts on it; if it cannot be persisted, the item
stays pending.

The external-change latch a mismatch raises lives in memory, as it does for
any managed external change; only the outcome is persisted. After a restart a
resolved item is not seeded again, and the Service starts from the user's
settings like any other start, without writing on native's behalf.

A confirmed temporary charge is persisted as "continuing" until a user's
configuration is active. It then continues as managed's temporary full charge
only for the user who started it, when that user's battery settings include it,
and becomes "matched"; otherwise it is "reported". A restart before that
sign-in seeds a continuing charge again, and a fresh read confirms it before it
continues, because it may have ended in between; this holds whether the charge
was confirmed from the live slot or from a pending enable request. One that has
ended is reported
without an external change, and no case writes the battery. Owned fans and
unsent preparations are reported only. Forced recovery from a handback alone,
without a managed run marker, arms no manual-fan safety floor, curve recovery or
shutdown handback, so managed makes no fan write at start, on later ticks or at
shutdown until the user reapplies a fan setting.

Still deferred: the Rust reader does not accept the exit marker, and inherited
fan ownership is not adopted.
Performance confirmation compares the preset only, not native GPU offsets.

## Keyboard Driver-mode record in Setup

The native Service journals its keyboard 00/04 setters in
owner\keyboard-driver-mode.bin, beside the thermal journal, and stages each
replace as keyboard-driver-mode.bin.pending. WindowsNativeDriverModeHistory
reads both names under the owner writer, and the owner-chain walk skips them as
it skips the thermal namespace. NativeDriverModeRecord parses the record with
the grammar of openblade-domain driver_mode_history.rs and replays its shared
vectors, tools/openblade-windows-host/tests/data/driver-mode-record-v1.json:
the same accepted records and fields, the same rejections, and the canonical
re-encoding. Setup never writes, renames or removes either name.

AcquireRetiredOwner classifies the record before thermal history, so every owner
admission applies the same rule: retirement, a crashed generation's handback,
managed mailbox custody and Begin.

- Absent: unchanged. Commitments, proofs and handback records keep their bytes.
- Clear: admitted. The record's SHA-256 joins the owner commitment
  under OpenBlade.NativeOwnerDriverMode.v1, so the retirement proof attests it.
  The handback record is the one the thermal history alone gives.
- AcquireIntent, Owned or ReleaseIntent: admitted the same way, and handed back as
  the driverMode item. Managed reads the keyboard mode before any Driver-mode
  write of its own, so an intent whose setter may have reached firmware needs no
  answer from Setup.
- Unknown: a record that does not parse, is a directory or reparse point,
  exceeds 2048 bytes, or names an owner the chain never made Active. Refused.
- A leftover stage, an ordinary file of at most the record's size: ignored and
  kept, beside a readable record or beside none. The Service renames the stage
  over the record before it sends the setter that the record announces, so a
  stage that is still there announced nothing that was sent. Beside a record that
  cannot be read, the record refuses. The Service's own store removes such a
  stage at its next start after a clean end (Store::remove_leftover).
- Anything else under the stage's name, such as a directory: refused.

The one-shot record, owner\laptop-control-pending.json with its .pending stage,
follows the same rules (WindowsNativeOneShotHistory). Its SHA-256 joins the
commitment after the Driver-mode record's, under
OpenBlade.NativeOwnerOneShot.v1. Every entry is handed back except the microphone
light, which has no reading. An answered request is among them: managed does not
send an exact repeat of its own answered requests, after a restart either
(LaptopControlExecutor.ExecuteAsync), so it has to know native's too. Unknown is
anything the Service's own reader (one_shot_mutation.rs) refuses, and anything it
would not have written itself: an unknown, missing or repeated member, another version, a control that is named twice or has no valid
value, more than 8192 bytes, or an entry whose owner never became Active.

The document is managed's with an Owner for each entry, the Active nonce of the
run that made the request. An entry that is kept, answered or restored keeps its
owner. The document has version 2 for that reason. Version 1 is refused, also by
an uninstall and by the managed version. Only development builds wrote it, so it
exists only on computers that ran such a build. The planned Setup step that sets
unreadable native records aside (approved on 2026-12-30, not built yet) is the
way out there.

Each refusal is FirmwareOwnerUnresolved, names the case and leaves every owner,
attempt and generation byte as it was.

A native version is installed over these files when it can read all of them and
nothing in them is in doubt. Setup judges the authenticated build of the incoming
Service:

- A record, or its stage, needs the capability marker of the feature that writes it
  and the name of its format, keyboard-driver-mode-record-v1 or
  laptop-control-record-v2. The feature brings that name into the build's
  features (Cargo.toml). A changed format gets a new name; tests tie each name to
  the version in the record. A Service without the feature refuses the record
  names in its owner history.
- An observation Service opens an empty owner history only, so any owner record or
  thermal journal refuses it.
- A Service with service-thermal-mutation-v1 reads the journal, and needs
  service-hyperboost-v1 or service-thermal-hyperboost-exit-v1 for the HyperBoost
  rows that each of them writes. Where any record is a v2 one, or a cut roll or
  compaction can only be explained by them, the build must also name
  thermal-history-record-v2, which service-thermal-mutation-v1 brings with it since
  the reader exists. An earlier build is refused before it is installed.
- In doubt are an unknown record, AcquireIntent and ReleaseIntent, and a one-shot
  entry that the Service still has to read back. The last three are settled once
  managed took the item over: managed then answers for it, and Setup asks managed
  before it leaves that version. The microphone light has no reading and is never in
  doubt.

A Service without a mailbox role never opens the owner directory, so none of this
is asked for it, and it may follow and repair a crashed version. A record in doubt
does not refuse it either: refusing would block the repair after exactly the crash
that leaves one, and nothing is lost, because the item stays in the handback of the
version that left it until managed answers. A record that Setup itself cannot read
still refuses, because Setup then cannot close the crashed version.

Setup asks before it changes anything. As long as the native Service may run,
only the names of the files are compared, so no record is held open while the
Service replaces it (RequireOpenableForIncoming). The contents follow when the
store has no open generation, after the Service has stopped and before the first
record of its retirement, and under the epoch writer in Begin
(RequireInheritable). A refusal leaves the installed version as it was.
Uninstalling or going back to the managed version does not ask: only an install
passes an incoming package, and the product registers no Repair.

WindowsNativePackage still refuses both features by name, so no package passes
this over either record today. A version that controls the laptop also takes over
from a running managed version, never from a native one directly.

Do not move or delete these files by hand, on a development machine either. The
handback record is bound to them, so the managed version would find a history
that differs from its record and keep performance, fan and battery changes
paused. After a development build with one of these features, uninstall or
install the managed version: Setup hands over what the record holds, and the
managed version works on. The next native install stays refused as long as
packaging refuses these features. An unknown record also refuses the
uninstall; report its message.

## Verification limits

Executed checks use only inspected pure/injected test bodies, inert signed-package
fixtures and supplied own-SID private NTFS roots. Production adapters compile but
real identity, service, pipe, HID, sensor and helper suppliers never execute.
Injected publication failures are process-visible cuts, not physical power-loss
proof. The format retains lifetime disk evidence and linear streaming validation;
it does not claim constant disk use, adversarial privileged rollback resistance,
finite transaction-ID reuse, full Windows parity or runtime/cutover readiness.
