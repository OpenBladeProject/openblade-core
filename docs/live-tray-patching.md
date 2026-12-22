# Live tray patching on the installed machine

Use this procedure for UI-only changes on a machine that already runs an
installed OpenBlade. [AGENTS.md](../AGENTS.md) points here.

Use this path only when shared Contracts and both IPC versions are unchanged.
If either changed, do a coordinated full install instead. Do not repeatedly
retry a failed Program Files copy: sandbox escalation is not Windows
administrator elevation.

1. Commit the patch first so the deployed `ProductVersion` contains the exact
   commit hash, then rebuild the tray:

   ```powershell
   dotnet build src\OpenBlade.Tray\OpenBlade.Tray.csproj `
       -c Release -r win-x64 -p:NuGetAudit=false --no-restore
   ```

   The source directory is
   `src\OpenBlade.Tray\bin\Release\net10.0-windows10.0.26100.0\win-x64`.
2. Before stopping either installed process, copy the complete matching tray
   payload into a new staging directory outside `%ProgramFiles%`:
   `OpenBlade.Tray.exe`, `OpenBlade.Tray.dll`, `OpenBlade.Tray.Core.dll`,
   `OpenBlade.Session.dll`, `OpenBlade.Tray.pri`, and `MainWindow.xbf`.
   Verify every staged file exists, is non-empty, and matches the SHA-256 of
   its Release-build source. Do not stage directly into the install directory,
   and do not stop or relaunch anything if this preflight is incomplete.
   Missing `.dll`, `.pri`, or `.xbf` files can make the Session Agent or tray
   exit immediately.
3. Treat `OpenBlade.Tray.Core.dll` and `OpenBlade.Session.dll` as shared,
   process-loaded files. If either differs, stop both the installed tray and
   Session Agent after verifying their executable paths are exactly under
   `%ProgramFiles%\OpenBlade`. Stopping only the tray leaves Tray.Core locked
   by `OpenBlade.SessionAgent.exe`.
   The tray also loads `OpenBlade.NativeCustody.dll`, which the running Service
   holds open. If `src/OpenBlade.NativeCustody` changed since the installed
   build, the DLL is not installed, or the tray has a higher product version
   than the installed DLL, do a coordinated full install instead. Otherwise keep
   the installed DLL. Do not compare its hash: every build stamps the commit into
   it.
4. Use two deployment phases:
   - A normal-integrity parent launches one short-lived PowerShell child with
     `Start-Process -Verb RunAs -Wait`.
   - The elevated child stops the exact installed processes, waits for the
     target files to accept an exclusive read/write open, copies only from the
     verified staging directory, verifies all target hashes, writes a JSON
     report, and exits. It must not launch the tray or Session Agent.
   - After the elevated child exits, the normal-integrity parent must read the
     report and relaunch nothing unless all required target files exist and
     match their staged hashes. On failure, restore the complete previous
     payload or leave both processes stopped; never launch a partial payload.
   - After a successful report, the normal-integrity parent starts the
     unchanged installed Session Agent hidden with `-WorkingDirectory` set to
     the installation directory, confirms that it remains alive with the
     expected shared-DLL versions, then starts the installed tray from that same
     working directory.
   - When a [native installation](windows-native-package-epochs.md#the-tray-and-the-installed-session-agent)
     is selected, the Session Agent runs from its own folder. Do not stop or
     start the `%ProgramFiles%` Session Agent. Start only the tray, which starts
     the right one, and look for that Session Agent in the checks below.
5. Do not start the long-lived tray or Session Agent from the elevated child.
   They inherit elevation, Computer Use cannot inspect them normally, and the
   parent `-Wait` can remain blocked on the elevated process tree until those
   applications exit.
6. Before and after copying, record SHA-256, `ProductVersion`, and
   `FileVersion` for at least `OpenBlade.Service.exe` and
   `OpenBlade.SessionAgent.exe`; fail if either protected executable changes.
   Verify every deployed file hash equals its Release-build source.
7. Final live checks:
   - exactly one tray and one Session Agent run from `%ProgramFiles%\OpenBlade`;
   - Computer Use can inspect the tray without a higher-integrity warning;
   - tray and Tray.Core show the intended commit in `ProductVersion`;
   - the service and Session Agent executable hashes match the pre-patch report;
   - a read-only service-status query confirms the changed setting reached the
     authoritative service state. A sandboxed named-pipe probe may return
     `UnauthorizedAccessException`; run that read-only probe outside the
     sandbox after approval instead of changing pipe permissions.

Known failure signatures:

- `Access to ... Program Files\OpenBlade ... is denied`: the copy is not
  elevated. Use the single UAC phase; do not retry the same command.
- `OpenBlade.Tray.Core.dll ... is being used by another process`: the Session
  Agent is still running.
- The wrapper times out but the deployment report is complete: the elevated
  child launched a long-lived process and `-Wait` is following its process
  tree. Correct the two-phase restart; do not assume the copy failed.
- Computer Use reports that OpenBlade has higher Windows integrity: stop the
  elevated tray and Session Agent, then relaunch both from the normal parent.
- The tray starts and immediately exits after a XAML patch: verify the matching
  `.pri` and `MainWindow.xbf` were copied with the binaries.
- Media keys are temporarily dead and Event Viewer reports
  `FileNotFoundException` for `OpenBlade.Tray.Core`: the Session Agent was
  relaunched against a partial payload. Stop relaunch attempts, complete or
  restore the entire staged payload, verify all hashes, and start the Session
  Agent only after the deployment report passes.
