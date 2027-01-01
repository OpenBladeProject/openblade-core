---
title: Holding NVIDIA driver files to keep the GPU asleep on battery
author: Jack
date: 2026-12-25
branch: feat/dgpu-battery-block
cost: { minutes: 26, tokens: 660339 }
touches:
  - Directory.Build.props
  - README.md
  - README.ru-RU.md
  - build/Capture-LocalizationSnapshots.ps1
  - docs/README.md
  - docs/ru-RU/README.md
  - src/OpenBlade.Contracts/IpcMessageCodec.cs
  - src/OpenBlade.Contracts/ServiceMessages.cs
  - src/OpenBlade.Service/ControlRequestHandler.cs
  - src/OpenBlade.Service/InteractiveSessionAuthority.cs
---

## Decided
- The LocalSystem service holds the adapter's registered user-mode driver files (UserModeDriverName, VulkanDriverName, OpenGLDriverName, OpenCLDriverName, their Wow variants, and nvcuda.dll) so new apps fall back to the built-in graphics. It never disables the GPU and never calls NVIDIA APIs, which would wake it.
- Each hold uses FileShare.Delete so a driver installer can still move the file, and a second open must fail with a sharing violation before the hold counts.
- Settings live in their own gpu-block.json and travel in ControlOperationResult, so no profile schema change was needed. Status stays out of ServiceStatusSnapshot.
- The feature has no model gate: it uses only Windows APIs and sends no laptop command.
## Tried and ruled out
- Asserting on Environment.ProcessPath in a process-path test: from a subst drive, Windows reports the real path instead.
## Watch out
- Windows enforces a share-read denial only when the holder has write permission on the file, so a non-elevated test on the real driver files proves nothing.
- An external display wired to the NVIDIA GPU can stay blank if the hold is not released in time. Release on the monitor interface arrival notification, before any other work.
- sed -i in Git Bash can turn a CRLF file into LF. Check git ls-files --eol afterwards.
