---
title: "Give each laptop one read pause and end the curve's wait at a halt"
author: Jack
date: 2026-12-30
branch: fix/native-thermal-read-backoff
---

## Decided
- A laptop with a reviewed usage pair pauses its reads in `thermal_pause`. Every other one pauses in `functional/kept.rs`. No job uses both, because a functional read never reports to `Queries::thermal_reads`.
- `Kept::refused` keeps the later of the old and the new end of a pause. A read made at once can run out of time while a pause runs, and that alone starts no pause, so without this it ended the running one.
- A curve step that may have sent its setter ends the spacing wait and does not count as unanswered. It halts the loop anyway, and its prereads were answered.

## Tried and ruled out
- Spacing the look at an interrupted fan change (`fan_settlement`, every 15 s): every other write waits for that look, so its pace is unchanged. On a silent laptop it uses the 254 IDs in about an hour. The guide says so.

## Watch out
- With 31 IDs a silent collection is read for 1 h 48 min to 1 h 58 min, depending on how many getters the read has. `kept` pauses from the first failure, `thermal_pause` from the second.
- A session, power or suspend notice does not shorten the pause of `kept`.
