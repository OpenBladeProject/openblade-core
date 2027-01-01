---
title: "Review the GPU parking helper's way back"
author: Jack
date: 2027-01-01
branch: feat/gpu-park
cost: { minutes: 25, tokens: 186751 }
touches:
  - docs/gpu-park.md
  - src/OpenBlade.GpuPark/WindowsGpuParkPlatform.cs
  - src/OpenBlade.GpuPark/GpuParkLog.cs
  - src/OpenBlade.GpuPark/GpuParkOperation.cs
  - src/OpenBlade.Platform/GpuParkState.cs
  - tests/OpenBlade.GpuPark.Tests/GpuParkOperationTests.cs
  - tests/OpenBlade.GpuPark.Tests/GpuParkPartsTests.cs
  - tests/OpenBlade.GpuPark.Tests/ParkedDriverTests.cs
  - src/OpenBlade.GpuPark/GpuParkMeasurement.cs
  - src/OpenBlade.GpuPark/GpuParkRestoreTask.cs
---

## Decided
- Nothing about the records folder may block the restore. Others' write access is repaired and the records are cleared; the restore then works from the devices it finds.
- A volatile HKLM key marks each driver call. It survives a dead helper and Fast Startup and disappears at a real restart, so no second driver call happens in the same boot after one that did not return.
- The restore task compares the record from before it waited for the mutex, not the clock. An unreadable record never makes it skip.

## Tried and ruled out
- Refusing to work when the folder has an extra permission: Explorer grants full control to anyone who opens the folder and confirms, which blocked every restore.
- Clearing the folder recursively: a program with write access can swap an inner folder for a junction, and the elevated helper then deletes files elsewhere. Delete only the files that OpenBlade names.

## Watch out
- A handle without FILE_SHARE_DELETE stops rename and delete, but an empty folder can still become a junction in place. Check for a redirect again once a file in it is open.
- Clear the records before repairing the permissions. Otherwise a failed clean-up leaves untrusted records in a folder that looks protected.
- The desktop can be redirected to OneDrive, so $HOME\Desktop may not exist.
