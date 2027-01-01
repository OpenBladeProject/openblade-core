# OpenBlade agent guide

This file is the first instruction source for AI coding agents working in this
repository. Keep changes narrow, evidence-based, and suitable for a native
Windows hardware utility.

<!-- trail:start -->
## Trail — repo context graph

This repo is indexed in `.trail/cache/`: small linked markdown nodes that explain each
system and carry exact file:line spans, kept in sync with the code through git.

For ANY task here — understanding how something works, finding where code lives,
or scoping a change — get context from the graph before grepping or opening
source files. Re-ask freely (it's cheap) and reuse literal identifiers you
already have (symbol, error string, file name) as the query. New to this repo?
Run `trail map` first — a token-budgeted orientation (dir clusters, hubs,
hotspots), no LLM, no key.

- Run `trail ask "<your question>" --source` → ranked nodes with the relevant
  code spans inlined (each hit's ≤8-line crux by default; `--full` for whole
  definitions when the crux isn't enough). Match the tool to the task shape:
  for understanding or editing, the top node IS the answer — cite its
  `covers:` file:line spans and edit straight from `--source`. For
  exhaustive tasks ("every occurrence / every caller of this pattern"), ranked
  results are top-N, not complete — run `trail grep "<literal>"` instead
  (exhaustive over indexed files, grouped by enclosing symbol), falling back
  to raw `grep -rn` only for unindexed files.
- `trail skeleton <file>` → every definition's signature + span, ~10× cheaper
  than reading the file; use it to skim an API surface.
- `trail callers <symbol>` gives precomputed, exact edges — who calls this.
  Add `--direction out` for what it calls, or `--depth N` to walk
  transitively for the full blast radius. For structural questions, skip
  ranking and use this directly.
- Or browse: `.trail/cache/INDEX.md` lists every node; follow the links.
- Monorepos and folders of multiple repos rank fairly across sub-projects —
  hits carry `[scope/]` labels naming which one they're from. Narrow with
  `trail ask "<task>" --in <scope>/` once you know where you're working.

If a returned span is truncated ("+N more lines"), open the file at that exact
range before finalizing. Only open source files when a node genuinely lacks a
needed detail, and then at the exact file:line the node points to — never
re-read whole files.

After big code changes, refresh the graph with `trail build` (deterministic,
no API key, $0).
<!-- trail:end -->

## Working approach

Use parallel subagents when independent workstreams make the speed or quality
gain worth the token and coordination cost; prefer them for bounded, read-heavy
work such as exploration, reviews, test or log analysis, triage, and research.
Give each a clear, non-overlapping scope, wait for every result, then synthesize
and verify in the main task. Keep dependent work and overlapping edits with one
owner, and do not delegate trivial tasks or split write-heavy work when
coordination would outweigh the gain. When parallel editing helps, assign
disjoint files or components and inspect the combined diff before verification.

Use the smallest workflow that resolves a concrete uncertainty and completes
the required verification and reviews. Before adding a check, study, or
validation step, name what remains uncertain and how the result changes the
next action. Reuse conclusive evidence while the source, device, and conditions
are unchanged; repeat a check only after a change, failure, or unresolved
concern. Exact-head and fresh per-write safety checks stay required where this
guide specifies them.

Reuse explicit user authorization within its stated scope for the whole task;
do not ask again only because execution moves to another step or agent. Ask
when the next action exceeds that scope or a rule requires fresh approval,
including attended sleep/resume testing. Reused authorization grants no
hardware authority and waives no review, approval, or safety requirement.

## Hardware evidence

Ground hardware semantics in the exact model's vendor sources:

- Synapse device modules and installed components;
- BIOS images, including their ACPI tables and embedded modules;
- EC firmware, whether Razer ships it separately or inside the BIOS capsule;
- MCU firmware images for the keyboard, lighting, and other controllers;
- vendor definitions demonstrably shared with that exact model.

Pin and review each source before implementing it: record its version and
SHA-256 and the reviewed function, table, or offset, and keep vendor bytes out
of Git. USB and HID traffic recordings are
not an evidence source. A firmware download or matching image name alone does
not establish command semantics or applicability. Use user diagnostics when
these files are missing, do not work, or conflict with observed behavior; do
not ask users to repeat evidence that vendor code already establishes.
Distinguish source-backed behavior from physical observations. This evidence preference never admits a new firmware command, weakens
exact-device checks, or waives fresh per-write admission.

## Product boundary and support status

OpenBlade is a lightweight Windows utility for Razer Blade laptops. It admits
capabilities only for an exact product name and HID identity. Host admission
verifies the Razer manufacturer and exact product name in both Windows registry
sources. SKU is diagnostic metadata and must not reject a variant of an
admitted product; developer validation may pin a SKU for reproducibility.
Hardware-specific backends keep their own device and driver checks. Never copy
a command from another model, expose raw firmware commands, or weaken
exact-device checks to make a feature appear supported.

Both support bases below are official. Expose the source basis and the
physical-validation status separately in model metadata and diagnostics, keep
per-feature evidence, and document remaining tests. Never infer physical
validation from source review or claim another model's physical results.
Individual unfinished controls and separately experimental integrations keep
their own evidence and access limits.

- **Physically validated** capabilities also passed reviewed on-device
  validation. This support is exact-device scoped: the Razer Blade 16
  RZ09-0581 (`1532:02E0`) and RZ09-0528 (`1532:02C6`). Neither model's
  device-specific assumptions may be copied to another. Their
  physical-validation manifests stay required for those backends and do not
  automatically gate source-reviewed backends.
- **Source-reviewed** capabilities use the exact model's reviewed and pinned
  vendor or upstream model and command definitions, a bounded typed
  implementation, and software failure and recovery tests that pass before
  release. Physical validation is a separate status, not a prerequisite; the
  maintainer need not own every supported laptop. For a new admission,
  upstream definitions may corroborate but do not replace the vendor sources
  in [Adding a model](#adding-a-model). The admitted profiles are:
  - RZ09-0483 (`1532:029F`), RZ09-0482 (`1532:029D`), RZ09-0530 (`1532:02C5`), RZ09-0328 (`1532:0255`)
  - RZ09-0484 (`1532:02A0`), RZ09-0508 (`1532:02B6`), RZ09-0510 (`1532:02B7`), RZ09-0509 (`1532:02B8`)
  - RZ09-0529 (`1532:02C7`), RZ09-0427 (`1532:028C`), RZ09-0421 (`1532:028A`), RZ09-0423 (`1532:028B`)
  - RZ09-0370 (`1532:0270`), RZ09-0330 (`1532:0253`), RZ09-0351 (`1532:0268`), RZ09-0369 (`1532:026F`)
  - RZ09-0301 (`1532:0245`), RZ09-0300 (`1532:0246`), RZ09-0409 (`1532:0276`), RZ09-0406 (`1532:0279`)
  - RZ09-0287 (`1532:0234`), RZ09-0314 (`1532:024C`), RZ09-0313 (`1532:024B`), RZ09-0582 (`1532:02E1`)
  - RZ09-0485 (`1532:029E`), RZ09-0410 (`1532:027A`), RZ09-0368 (`1532:026E`), RZ09-0367 (`1532:026D`)
  - RZ09-0329 (`1532:0256`), RZ09-0327 (`1532:0259`), RZ09-03102 (`1532:0252`), RZ09-0310 (`1532:024A`)
  - RZ09-03135 (`1532:024D`), RZ09-0288 (`1532:023A`), RZ09-0281 (`1532:0239`), RZ09-0238 (`1532:0233`)
  - RZ09-0238 (`1532:0240`), RZ09-0270 (`1532:023B`)

  Their available controls turn on automatically when the exact profile is
  recognized, without a Settings opt-in or release-channel gate. They do not
  inherit another model's backends, drivers, or physical-validation status.
  See [source-reviewed support](docs/experimental-blade-support.md) for the
  bounded capabilities, upstream provenance, write-pause recovery, and tester
  reports.

BIOS versions recorded during validation are provenance. A capability may
restrict firmware only through an explicit reviewed admission rule, and no
shipped capability pins an exact BIOS version. Source-reviewed HyperBoost on
RZ09-0482 and RZ09-0483 enforces the reviewed minimum MCU versions listed in
[source-reviewed support](docs/experimental-blade-support.md).

## Adding a model

Admit the complete model, not a subset of its features:

1. Review every OpenBlade feature for the exact model against its Synapse
   files, BIOS, EC firmware, and MCU firmware: performance modes and Custom
   CPU/GPU levels; Automatic, fixed, curve, Maximum, and Fan Stop fan control;
   HyperBoost; charge limits, battery protection, temporary full charge, and
   Battery Saver fan behavior; Power Mode Control and local dimming; keyboard,
   logo, vapor-chamber, and per-key lighting, effects, and frames; GPU mode and
   clock offsets; CPU voltage; keyboard Driver mode, SnapTap, and the function
   row; THX audio; native brightness; and any further feature those sources
   expose.
2. Acquire and pin all four source kinds from vendor distributions: Synapse
   packages and BIOS and firmware updaters. Acquisition reads no firmware from
   a device and sends it no command. When one has no separate image for the
   model, such as EC firmware inside the BIOS capsule, review it where it
   lives and say so. When one cannot be obtained, record the gap and its effect
   in the evidence manifest and the pull request.
3. Implement every feature those sources establish in the same admission,
   through bounded typed operations with failure and recovery tests. A
   feature that runs through a rule-6 integration or another driver
   dependency, such as Fan Stop's InpOut driver, also needs that
   integration's own exact-model contract or installation recipe and an
   explicit amendment of its rule-6 entry; until then, record it under step 4.
4. Record each remaining feature with its reason and source: absent on the
   model, `ObservedOnly` under architecture rule 9, or not established by the
   reviewed sources. Put this in the evidence manifest and the model
   documentation.
5. Review every entry in the blade-driver-catalog applicability ledger against
   exact-model vendor evidence. Update its reviewed profile list and each
   artifact's Applicable or NotEstablished decision, then refresh the offline
   catalog fixtures in `OpenBlade.Tray.Tests`. The coverage tests compare the
   ledger with `RazerBladeModelCatalog.All`, so a new model cannot skip this
   review. Shared files do not establish applicability of a complete driver
   stack, and catalog applicability grants no runtime hardware admission.
6. Before admitting any model, especially a mini-LED one, follow
   [Power Mode Control and local dimming](docs/developer-guide.md#power-mode-control-and-local-dimming).

When an exact model's reviewed HyperBoost uses the same typed thermal commands
with or without a cooling pad, those commands may be offered on both
source-reviewed paths. Record padless use as source-backed extrapolation until
community validation is reviewed. Do not fabricate a pad connection or issue
extra accessory-status writes to emulate one, and keep any concrete firmware
prerequisite the exact model's source establishes.

Complete coverage widens the review, not the write authority. Every command
still needs the exact model's own reviewed source, unknown commands still need
separate exact-model review, and this policy authorizes no development-time
hardware writes, installations, or unattended sleep/resume tests.

## Hardware safety

- **Write admission.** Every write path, including direct transitions,
  reconciliation, source-reviewed backends, and driver integrations, keeps
  fresh exact-device, capability, controller, power, session, ownership, and
  applicable readback admission, plus independent readback where the exact
  command contract provides one, and durable restoration. If a failed or canceled operation may have submitted a write,
  or confirmation is ambiguous, stop further writes and reconcile read-only.
  Never replay the uncertain write, try an alternative sequence, guess, or
  widen authority.
- Treat writes outside the exact model's reviewed command contract as unsafe
  and unsupported. The upstream-derived experimental backend admits only its
  implemented typed operations and grants no additional developer or
  physical-validation write authority. Unknown commands need reviewed evidence
  and separate authorization.
- `07/8F` and `07/0F` are a shared Power Mode Control bitmask on every model
  that uses them, not a full-charge-only value. Keep the shared decoder and
  pre-write guard.
- **Validation.** Read or query first. For a new write or an authorized
  validation, save the confirmed baseline, pass fresh exact-device and
  applicable safety admission, show the exact action, apply one value, confirm
  it by readback, restore the exact saved state, and verify the restoration by
  readback. If restoration fails or cannot be confirmed, stop and report the
  unresolved state. For commands already admitted for the exact device, prefer
  one direct test through OpenBlade's typed, reversible path; vendor UI
  availability or a new evidence matrix is not a prerequisite for that test.
  Add further tests only for a concrete remaining uncertainty or required gate.
  An unreviewed command, an unrecoverable state, or an unexplained readback
  needs added evidence first.
- Explicit approval for unattended hardware validation extends only to
  reviewed, typed, reversible operations, each following the validation steps
  above.
- Never initiate or arm sleep/resume validation unattended, including while
  the user is unavailable. Keep it as the last physical-validation step and get
  fresh approval immediately beforehand from a present user who can resume the
  system and report the outcome.
- Scope physical validation to the behavior and safety conditions exercised.
  When source inspection shows that different power connectors use the same
  transition handler and state checks, one attended test may validate that
  shared path. Record the connector used and any source-specific behavior left
  untested; do not repeat a disruptive lifecycle test only to match the
  connector in the original report.
- Never commit vendor binaries, device serials, user paths, or unsanitized
  payloads. Source provenance and restoration results belong in the sanitized
  evidence record.
- Preserve untracked `.*-control-*` working directories unless their owner
  explicitly asks to remove them.

### Legacy evidence history boundary

Sanitized evidence required by production admission, tests, and documentation
lives under `evidence/legacy-captures`. `evidence/provenance.json` records the
original private repository, pinned revision, original path, and SHA-256 of
each imported file, so a normal clone, build, and test run needs no private
repository access.

Older super-repo commits used a legacy evidence submodule whose history was
rewritten; super-repo commit `568fa88` is the boundary. Commits before it
reference submodule commits absent from the remote, so historical recursive
checkouts, bisects across the boundary, and CI re-runs can fail by design.
Investigate those commits without recursing submodules.

## Direct transitions

Apply the requested destination through the shortest supported typed command
sequence across performance, fans, HyperBoost, power-source changes, lifecycle
cleanup, battery, lighting, and display controls. Do not reset to Balanced,
Automatic, Off, or another default as a blanket entry requirement.

- Every prerequisite gate or intermediate hardware write needs a concrete
  reason: a firmware command contract, an observed direct-transition failure,
  or a real cleanup or restoration dependency. Document it near the gate and in
  its focused test. A recorded starting state is validation provenance, not
  proof that firmware requires that state; missing profile permutations or a
  large validation matrix do not establish a prerequisite.
- When removing a gate, trace the complete path: protocol admission, service
  transitions, desired-state normalization, profile validation, recovery, and
  UI. Remove related forced defaults, redundant writes, and user-facing
  restrictions together. Preserve saved intent and keep requested settings
  distinct from what firmware can report; an unreadable field must not become
  a guessed confirmation.
- For commands already admitted for the exact device, resolve new uncertainty
  with a short typed, reversible round trip. Validate each materially different
  command sequence or backend, not every profile, fan subtype, or connector
  combination when source inspection shows the same commands and conditions.
  Record the device and conditions exercised and any behavior left untested.
  Reuse existing evidence; require new Synapse, BIOS, EC, or MCU firmware
  review only for an unknown command or a concrete unresolved result.
- Tests assert the requested outcome, necessary ordering, and failure handling,
  not historical intermediate states. Expand validation only for a changed
  path, an observed failure, or a specific unresolved risk.
- During shutdown or confirmed low-power cleanup, reach the required firmware
  handoff directly instead of restoring user settings only to undo them; keep
  those settings saved for the next active reconciliation.

Direct transitions keep the write admission above, existing authorization, and
the attended sleep/resume requirement.

## Shared fixes and model scope

For every fix, check whether its cause and benefit apply to shared code or
other models before choosing its scope, tracing the production paths across
supported and experimental backends. Apply common correctness,
synchronization, cancellation, resource-lifetime, diagnostics, and recovery
improvements at the shared layer when the same contract applies; a report on
one model is not a reason to restrict a generally useful fix to that model.

Use a model-specific gate only for a concrete device, firmware, command, or
backend difference, and state that reason near the gate and in its focused
test. Check whether an existing gate leaves another path with the same defect,
and remove unnecessary model restrictions together with the fix. Shared
hardening keeps exact-device admission and model-specific command evidence and
authorizes no new firmware commands or capabilities. Verify materially
different paths proportionately, reuse unchanged shared-path evidence, and
report which models benefit, which already had equivalent handling, and any
remaining uncertainty.

## Architecture rules

1. The service is the sole owner of the laptop control HID handle. It exposes
   typed operations only and serializes all hardware access.
   - **Keyboard Driver mode.** On models that admit it, the service owns the
     mode continuously while the laptop is fully active, performs verified
     read-before-write maintenance, and is the only component allowed to
     change it. At a confirmed low-power boundary it may restore Normal mode
     only after the existing identity and competing-controller checks pass,
     and it must not reacquire Driver mode until Windows reports the system
     active again. The Session Agent consumes confirmed status only and must
     pass function-row keys through whenever Driver-mode status is unknown.
   - **Shutdown and fan handback.** During coordinated shutdown, the service
     uses the same guarded Normal-mode release before bounded fan cleanup, so a
     fan failure cannot skip keyboard cleanup. Whenever it hands OpenBlade-owned
     manual fan control back to firmware Automatic, it does so only after
     confirmed-state, exact-device, and competing-controller checks pass,
     without changing the saved fan intent. A first observation or matching
     desired state does not establish fan ownership; only a successful service
     fan write does.
   - **Lighting.** Physically validated lighting admission is owned by the
     approved embedded oracle and the reviewed semantic admission manifest,
     which compares the actual device identity, command contracts, report
     geometry, layout mask, supported values, and a known-answer encoded
     report; unrelated source edits do not require re-approval. Experimental
     lighting may render host frames through its own reviewed exact-model
     backend: pin the model's transport, report geometry, address bounds,
     activation, ownership, and restoration behavior. Grid effects such as Fire
     and Wheel need no physical key-name map once the addressed matrix bounds
     are established; key-triggered or per-key controls also need their exact
     input-to-light mapping. Keep RGB intent separate from firmware readback,
     and never inherit another model's frame mask, commands, or validation
     status. A machine-local exact-build validation artifact is developer
     evidence only and must never independently enable production writes.
2. The Session Agent owns current-user APIs and input observation. The visible
   tray may exit without disabling profile automation, display automation,
   interactive lighting, or configured special keys.
3. UI-only work must not rebuild, replace, or advance the installed service or
   Session Agent. Use the tray-only deployment path only when shared Contracts
   and both IPC versions are unchanged, and verify protected hashes. Any shared
   contract or IPC change requires a coordinated full install.
4. A temporary read, pipe, or enumeration failure is not proof that the laptop
   disappeared. Preserve the last confirmed presentation through bounded
   retries, but perform fresh identity and safety checks before every write.
5. Never stop competing Razer software. Strict thermal control stays advisory
   for externally changed performance and fan state. Maintain desired state may
   reconcile confirmed thermal drift only after fresh competing-controller
   absence, exact-device, power, session, durable-budget, and readback
   admission; ambiguity or possible submission pauses instead of fighting or
   replaying a command. Only the user-enabled lighting ownership policy may
   restore lighting automatically.
6. Keep queues bounded, cancellations observable, writes atomic, and native
   handles deterministically released. Do not add a kernel driver or depend on
   Synapse components except through the approved integrations below. Each
   keeps its exact model, host, device, and API admission, its durable journal
   where it installs anything, independent readback, and stop-on-ambiguity
   behavior. None grants development-time downloads, Windows Update scans,
   installations, service changes, or hardware actions. THX, SnapTap, and
   native-brightness driver updates follow
   [API-based driver compatibility](#api-based-driver-compatibility); other
   integrations keep their own reviewed pins.
   - **CPU temperature.** Bundle the pinned, unmodified official PawnIO
     installer and the reviewed LibreHardwareMonitor CPU-only source subset,
     with corresponding source and third-party notices. Setup verifies
     acquisition and installed driver trust, preserves compatible shared
     installations, reports restart-required outcomes, and never removes shared
     PawnIO on uninstall. Acquisition runs in a bounded, job-owned helper;
     failed, incomplete, or stale readings stay unavailable and must not delay
     Stop's Auto restoration. This admits CPU reads only, not laptop control
     commands, live development installs, or hardware validation.
   - **Native brightness.** Optionally use each admitted model's own exact,
     signed Razer driver stack (`02E0` for RZ09-0581, `02C6` for RZ09-0528)
     when it is already installed or separately provisioned. Keep the WMI
     fallback, never mix one model's stack with another's, and never generalize
     a stack to an unadmitted model or API contract. Developer export tooling
     does not authorize installer bundling or publication without the
     redistribution authorization, notice, hashes, and signature validation.
   - **SnapTap and function row** ([SnapTap](docs/snap-tap.md)):
     - Use the already installed, trusted model-specific keyboard driver
       profiles reviewed in [SnapTap](docs/snap-tap.md) through the shared
       typed keyboard backend. Users choose
       Windows-hook or Razer-driver handling separately for SnapTap and the
       function row. The Windows SnapTap helper is fixed to A/D with global
       keyboard scope. One supervised driver helper owns the complete selected
       A/D and F1-F12 hook set; stop its subscription and verify owned-hook
       restoration before changing that set. Function-row driver handling is
       source-backed experimental and requires the existing exact-model Fn
       semantics. Newly reviewed models stay source-backed experimental until
       their own physical SnapTap validation.
     - Keep exact host, driver, keyboard-collection, and container admission,
       supervised subscription lifetime, owned-hook restoration, and
       uncertain-output recovery. The runtime must not load the Synapse mapping
       engine, acquire the service's HID handle, or install or bundle drivers.
       Backend failures stay visible; never automatically select another
       backend or bypass an uncertain ownership or output recovery gate,
       except through the supervisor recovery in the next bullet.
     - Only a same-boot journal whose own identified supervisor was terminated
       before cleanup may be released automatically, through that owner's
       worker evidence and the verified cleanup and released-input checks. A
       live supervisor may rearm after any other exit of its own worker than
       the clean pause, once it has proved the worker exited, cleared and read
       back exactly that worker's evidenced hooks, waited out a backoff, and
       Windows reports an active console session with no key or button down,
       within the bounded recovery budget. A failed launch takes the same
       budget and backoff. On a stop it may close its journal under the same
       proof without the console or budget checks. Changed hook ownership,
       unconfirmed cleanup, a worker that does not exit, an exhausted budget
       after an uncertain exit, and a stop after an uncertain exit with a key
       down or off this desktop still latch.
     - A separate, explicitly user-initiated elevated helper may install each
       of the seven reviewed models' separately pinned complete stack after
       exact host, topology, package hash, and Windows catalog verification.
       Original Razer carriers are data-only: extract only fixed reviewed
       blocks after whole-file hash and signer verification, and never execute
       the carrier. The generic common package needs separate applicability
       evidence; do not substitute another model's filter. Select only
       catalog-covered INFs and their complete source-file closure. RZ09-0328
       uses the separately reviewed complete Microsoft Catalog .66 pair and its
       current-Windows signed U INFs, never the Razer .71 legacy catalogs that
       fail current OS policy.
     - That helper may search Windows Update first for all seven models,
       including optional driver offers, using the configured source and
       policy. Match only the reviewed INF hardware IDs and provider, admit
       every actual matching devnode in the exact model, container, and
       ancestry, retain the searched update identities, and journal intent
       before each fresh per-submission check. Never change update policy,
       disable the orchestrator or services, install unrelated updates, or
       select by display title. Existing bound partial packages keep their
       trust checks; compatible installed updates are not pinned to artifact
       hashes. A successful initial no-offer search before any WU installation
       may use the pinned packages. Failed, partial, canceled, or uncertain WU
       operations stop without alternate installation. A successful dependency
       pass may continue only after independent progress exposes a reviewed
       child while preserving prior targets; bound the passes and never replay
       an update identity.
     - The selected model recipe binds acquisition, each native operation, and
       independent readback; require independent complete installed-package
       readback before claiming success. Setup failures keep their exact
       component, stage, and observed state in persistent exported
       diagnostics. Never install from the input worker. Setup on the six
       additional models stays source-backed experimental until each model's
       own physical setup validation, and any further model needs a separately
       reviewed complete installation recipe.
   - **Legacy THX** ([legacy THX](docs/thx-legacy-interface.md)). The COM
     backend, originally reviewed in 2.6.5.0, may offer manual spatial audio
     control on exact RZ09-0482 (`029D`), RZ09-0483 (`029F`), and RZ09-0484
     (`02A0`) when their trusted, model-bound service/APO stack is already
     installed. Keep its exact host, codec, and output ancestry and form-factor
     checks, guarded COM registrations, isolated synchronous helper lifetime,
     and explicit readback; discovery never activates COM. EQ, presets,
     automation, and fresh legacy provisioning are not admitted: SCU embeds
     exact-model acoustic tuning, the catalog-authenticated THX extension
     supplies exact-codec child-component declarations, and the complete
     endpoint FX binding and installation contract remain unresolved. Do not
     invent SWC nodes, change signed INF directives, or write guessed endpoint
     APO registrations. The integration stays experimental until exact-model
     physical validation.
   - **THX audio** ([THX audio](docs/thx-audio.md)):
     - The optional experimental integration is off by default and uses the
       already installed, trusted `rznb12` API stack on exact RZ09-0581
       (`02E0`) and the trusted `rznb11` stack on exact RZ09-0528 (`02C6`) and RZ09-0530
       (`02C5`), through current-user typed Audio IPC and an isolated native
       helper. It admits no other laptop or API contract family, and Synapse
       must not be a prerequisite.
     - Runtime admission uses the installed API contract and coherent bound
       packages, without a build allowlist. Require a successful typed read
       tied to the freshly verified runtime identity before mutations; an
       update invalidates cached registrations and reads. Each modern V4
       runtime identity needs a complete first read of both endpoints,
       retaining the recovered 1621 pairing check without a build selector.
       After an ambiguous submission, stop mutations until a successful
       explicit read. Component discovery and shutdown must not change audio
       settings.
     - Automatic changes, including startup reconciliation, require the
       per-user integration preference, the active profile's explicit audio
       automation opt-in, a known foreground executable, and the exact
       recognized active Realtek output.
     - An explicit elevated setup action may provision the pinned rznb11 stack
       on exact RZ09-0528/RZ09-0530 or the separately pinned cached rznb12
       4.2.37.1621 stack on exact RZ09-0581, with matching codec, AC power, no
       competing controller, and no existing THX stack. Before THX, it may
       provision Realtek 6.0.9906.1 on exact RZ09-0528/RZ09-0530 or Intel SST
       20.43.12634.0 on exact RZ09-0581 from the pinned official Microsoft
       CABs. Require exact root identity, all root-INF matching targets, actual
       bound package and catalog evidence, and fresh ancestry. Keep existing
       recognized base drivers, and preserve or refuse unknown builds rather
       than force a downgrade. Verify Windows inbox SDCA audio roles through
       Windows servicing catalogs without bundling them or inventing a Windows
       version floor. Import only the reviewed root and its declared CopyINF
       closure; never use wildcard installation, forced replacement, guessed
       child creation, or an automatic alternate sequence. Require independent
       base binding readback and keep numeric journal meanings with a
       versioned ordered recipe.
     - The owner-confirmed Razer redistribution permission covers the original
       signed THX installer as a catalog release asset; keep its notices and
       exact source, size, hash, and signer pins. Verify the carrier,
       statically extract the pinned complete inner Burn, verify its
       independent signature, and run only that inner installer from protected
       staging, never the wrapper that extracts into a user-writable directory.
       Keep durable per-process intents bound to the whole recipe and
       independently verify the installed catalogs, config, and service. Never
       retry an uncertain submission or replace an existing admitted stack.
       Keep each catalog version as an exact installation recipe.
     - An explicit user action may download only the pinned native client from
       its reviewed Razer HTTPS URL into OpenBlade's per-user component
       directory, after exact size, SHA-256, Windows Authenticode trust, and
       signer verification, and publish it atomically. Acquisition must not
       load native code or change audio settings. Keep the verified
       Synapse-installed client usable, and keep full model-specific API
       admission and locked verification of the OpenBlade-owned client before
       loading it. Its artifact hash does not whitelist driver builds. Do not
       bundle or redistribute the DLL.
     - RZ09-0528 and RZ09-0530, the recovered 1621 runtime, and the pristine
       installation stay experimental until physically validated. Keep
       standalone native and audio validation separate from simulated tests.
   - **Parked GPU** ([parking the NVIDIA GPU](docs/gpu-park.md)). On exact
     RZ09-0581 (`02E0`), an explicit, elevated user action may replace the
     driver of the one NVIDIA GPU and its card's other functions with the
     user-mode driver in `native/gpu-park-driver`, so that Windows can switch off
     the power resource of the GPU's slot. The driver sends no laptop command.
     - Blocking apps stays the default method, parking stays experimental, and
       parking needs a trial that passed on this GPU with this BIOS version.
       Never park on a schedule, on a power change, or from the service.
     - `OpenBlade.GpuPark.exe` is the only writer. It keeps a protected journal
       and an independent restore task from before the first change until the
       original driver, the driver store, the certificate, and its settings are
       verified. Any restart brings the original driver back. After a driver
       call that does not return, make no other one before a restart.
     - Ship the driver package unsigned. The helper signs its catalog on the PC
       with a key that exists only in memory, and removes the certificate right
       after the driver change. Never sign with a stored or shared key, turn on
       test signing, or change Smart App Control or Secure Boot.
     - Hold the locks of GPU Valet and BladeEco during every driver change. Only
       bringing the GPU back may go on without one, after a minute, and only if
       administrators do not own it.
     - The committed package must match its source through its provenance file.
       Only the driver workflow builds it, and only a throw-away hosted runner
       may install it during development. Another model needs its own reviewed
       firmware tables.
   - **CPU Voltage Optimizer** ([CPU undervolting](docs/cpu-undervolting.md)).
     Live-only, through each exact model's reviewed, signed, already installed
     AMD stack: V31 on RZ09-0528 and V22 on RZ09-0508 (8945HS) and RZ09-0482
     (7940HS). Keep each closed contract's own CPU, topology, measured getter,
     PM peer layout, and fresh range admission. RZ09-0530 stays observed-only
     until its own ten-core contract is reviewed. Existing schema 3 voltage
     journals keep their original V31 meaning; new model journals use explicit
     schema 4 contract identity. Availability checks and reads must not
     provision or start a driver. New saved-setting requests are retired; keep
     saved observations and exact-original journal recovery for compatibility.
     Firmware shadows must never substitute for measured running offsets.
7. Prefer one shared implementation or presentation primitive over
   page-specific fixes. When a bug can affect every picker, card, or firmware
   field, fix the shared layer and add a regression test there.
8. Do not add abstraction layers, background loops, or broad test matrices
   without a concrete current requirement. Favor the smallest design that
   fully implements the requested behavior and remains understandable.
9. Never silently drop a feature discovered on a different model. Represent it
   in the shared capability contract, diagnostics, model documentation, and
   gated UI even when the only honest access state is `ObservedOnly`. A missing
   backend or readback blocks mutation; it does not justify hiding the model
   difference or substituting another model's assumptions.

### API-based driver compatibility

Runtime access through an admitted Windows or vendor driver API must accept
compatible installed driver updates without an OpenBlade release. Do not use
exact file hashes, package builds, minor versions, or certificate thumbprints
as runtime allowlists. Keep the exact model, device, topology, service,
endpoint, and typed API/ABI contract admission of each backend.

- Verify the actual installed package and service binding, current Windows
  signature and catalog trust, the required publisher, and catalog membership
  of the files used. Bind publisher identity to the signer from successful
  trust-provider state.
- Check the API or interface, and validate bounded typed responses where the
  contract provides a read-only probe. Do not invent probing writes. Reject an
  untrusted, misbound, or incompatible API with its concrete failure; a changed
  binary alone is not evidence of incompatibility or a missing dependency.
- Observed content fingerprints may identify a runtime instance, invalidate
  caches, or detect replacement; they must not become a release-maintained
  whitelist. Revalidate the binding and identity before mutations, keep
  verified files stable where they are loaded, and keep ownership, explicit
  readback, uncertain-submission recovery, and stop-on-ambiguity behavior. A
  compatible update may establish a fresh trusted runtime but must not
  silently inherit stale reads or registrations.
- Keep exact source, size, hash, and signature verification for downloaded or
  exported artifacts, catalog release assets, installer inputs, transactional
  recovery, and OpenBlade-owned executable components. Catalog hashes identify
  those artifacts; they do not define which independently installed driver
  builds may expose a compatible API. An actual API, ABI, or capability change
  needs contract review, not another binary hash in an allowlist.

This policy covers the THX, SnapTap, and native-brightness driver
integrations. It claims no physical validation of future builds, admits no
other model, new firmware command, or unknown API, and does not weaken raw
HID/firmware semantic admission or authorize development-time hardware writes,
installations, service changes, or attended lifecycle tests.

### Tray async context

`OpenBlade.Tray.Core` deliberately uses two async-context modes. Command paths
resume on the WinUI context: the bare `await Task.Yield()` in
`AsyncRelayCommand.RunAsync` is the mechanism, and `SetPerformanceAsync`,
`SetCustomPerformanceAsync`, `ApplyFanControlAsync`, `SetLightingAsync`,
`SetChargeLimitAsync`, `ToggleBatteryProtectionAsync`, and
`ToggleFullChargeAsync` mutate bound state in a `finally` after an await.
These also resume on the UI context:

- `UpdateCheckViewModel.RunAutomaticCheckAsync`, `CheckCoreAsync`, and
  `InstallCoreAsync`, which mutate bound update status after awaiting the
  release client or update installer;
- `FirmwareUpdateAssistantViewModel.RunAutomaticCheckAsync` and `CheckAsync`,
  for the same reason after awaiting the Razer firmware client;
- `TrayCompleteShutdownCoordinator.ShutdownAsync`, whose Session Agent
  signaling and tray-exit callbacks are UI-affine;
- `App.RunElevatedServiceControlHelperAsync`, after off-dispatcher service
  work, because `Exit()` must run on the WinUI thread.

Background pumps, loops, queues, and `ServiceClient` use
`ConfigureAwait(false)`. xunit runs without a `SynchronizationContext`, so
tests cannot distinguish these modes or detect a wrong annotation in a
UI-affine path. Do not enable CA2007 or bulk-add `ConfigureAwait(false)` in
Tray.Core.

## Codebase map

- `src/OpenBlade.Contracts`: shared service IPC, profiles, capabilities, and
  typed device state. Keep it platform-light and backward-aware.
- `src/OpenBlade.Protocol`: 90-byte Razer report encoding, validated command
  fixtures, checksums, transaction matching, and transports.
- `src/OpenBlade.Service`: LocalSystem device ownership, automation, conflict
  handling, telemetry, configuration, and named-pipe server.
- `src/OpenBlade.Tray.Core`: UI-independent presentation logic, service client,
  per-user preferences, and reusable bounded pumps.
- `src/OpenBlade.Tray`: WinUI 3 window, tray icon, Mica shell, controls, and
  current-user integrations.
- `src/OpenBlade.Session`: contracts for current-user Session Agent IPC.
- `src/OpenBlade.SessionAgent`: always-running current-user display, input, and
  host-rendered lighting work that cannot run correctly as LocalSystem.
- `src/OpenBlade.Display`: Windows display enumeration and mutation.
- `src/OpenBlade.Capture`: developer-only, typed protocol inspection and
  reversible validation commands. It is never part of the installed product.
- `src/OpenBlade.FirmwareSmoke`: developer-only installed-product validation
  before and after laptop firmware updates. It uses typed service IPC, requires
  a read-only green gate before reversible writes, and always restores state.
- `src/OpenBlade.Setup`: transactional install, repair, shutdown, and uninstall.
- `tests/*`: project-aligned tests plus `Build.Tests` release-payload checks.
- `evidence`: core-owned immutable sanitized legacy evidence, source-review
  manifests, and the provenance map.
  New evidence comes from Synapse files and BIOS, EC, and MCU firmware images.
- `build`: publish, package, and deployment scripts.

## UI presentation

### Settings cells

Use the Custom performance CPU/GPU subcells in `MainWindow.xaml` as the
reference for new settings subcells, and reuse the shared presentation rather
than inventing a page-specific appearance:

- Ordinary subcells use `SettingsNeutralSubcardStyle` or its last-row variant:
  transparent at rest, with the shared pointer-over background only on hover.
  Forms and multi-control editors use the hover-free `SettingsEditorSubcardStyle`
  variants. Permanent shading is not a nesting indicator; use an emphasized
  style only for an explicitly required visual role.
- Single-line rows reuse `DashboardSingleLineRowPadding` (16,4),
  `DashboardSingleLineRowContentMinHeight` (40), `CardTitleStyle`, centered label
  alignment, and 20-DIP label/control spacing. Keep the shared wrapped-title
  padding adjustment and do not fix row heights. Multi-line descriptions and
  editors keep the standard shared padding.
- Let shared styles own backgrounds, separators, corners, margins, and hover
  behavior; do not override them locally or copy their values into new styles.
  Nested card expanders have zero content padding because their child rows
  already own padding. Collapse empty optional children so stack spacing does
  not leave a phantom row.
- Extend semantic shared-style tests, not just style-use counts. For a new row,
  compare its presentation with the reference and inspect a disconnected render
  in the relevant empty, populated, wrapped-label, and hover states, reusing
  unchanged evidence and inspecting only states the change affects. A deliberate exception needs a concrete design reason in
  the PR and its focused test.

### Typography

Use the application typography roles in `Themes/Typography.xaml`. They inherit
the native WinUI type ramp, so the system font, language fallback, text
scaling, and high-contrast behavior stay authoritative. See
[UI typography](docs/ui-typography.md) for the semantic scale and table use.

- `AppPageTitleTextStyle` for page titles and `AppSectionTitleTextStyle` for
  major sections.
- `AppBodyTextStyle` for ordinary text and table cells, and
  `AppBodyStrongTextStyle` for card titles and table column headers.
- `AppCaptionTextStyle` for units, timestamps, chart axes, and supporting
  metadata. It uses the theme's secondary text brush.
- `AppDataTextStyle` for numeric readings and table values: regular body text
  with tabular numerals. Keep all table body cells regular; reserve strong text
  for headers.
- `AppCommandButtonStyle` for full-size string page commands. Its shared
  `AppCommandTextTemplate` wraps and centers localized body text while the
  button keeps native focus behavior, a 40-DIP minimum height, and shared
  padding. `AppCustomCommandButtonStyle` shares native sizing and padding for
  icon or composed content without the string-only text template. Other
  specialized controls keep their component style.
- `AppToolbarButtonStyle` and `AppToolbarToggleButtonStyle` for flat desktop
  tools with 32-DIP minimum targets and native interaction states. Use
  `AppToolbarIconStyle` for their shared 16-DIP decorative glyphs and keep
  accessible names on the controls. Body text retains the native type ramp.
- `AppInlineCommandStyle` for native text actions beside captions, such as
  Full range. Its 24-DIP minimum height can grow with text scaling.

Keep local layout styles as aliases based on these roles. Do not copy a native
role's current `FontSize`, set a fixed line height, or introduce a new font
family; let translated and scaled text wrap instead of fixing row heights.
Runtime-created text uses `AppTypography.Apply`; runtime-created buttons
resolve the command style through `AppTypography.RequireStyle`. The existing
tray quick-controls popup may keep its compact 12-DIP and 11-DIP text until
that surface is migrated and rendered independently. A new raw font size needs
a concrete constrained-surface reason and focused visual evidence.

## Change workflow

Work that may modify repository files must use a dedicated Git worktree for
the task, created from `main` unless the user asks for another base. Do not
implement changes, run change-producing builds or tests, stage, or commit from
the primary landing checkout, even when it is clean; read-only inspection may
use it. Preserve all unrelated worktrees and checkout changes.

1. Inspect `git status`, the affected contracts, and existing tests before
   editing. User changes and unrelated dirty files are not cleanup targets.
2. Apply the relevant repository labels to every issue you create.
3. Before implementing a fix, link it to existing tracking when an issue
   already covers the problem,
   and keep related diagnostics and follow-ups in that parent issue and its
   draft pull request. Create a new issue only for a distinct unresolved
   problem, and deliver fixes through a pull request. When consolidating
   duplicates, keep useful evidence and acceptance criteria in the parent,
   leave a link explaining each closure, and use the duplicate or not-planned
   closure reason. Keep unresolved hardware failures visible: passing source
   checks or preparing a package does not prove physical recovery.
4. Update the smallest authoritative layer. Do not duplicate state between the
   service, Session Agent, and tray.
5. Add focused tests for parsing, normalization, failure handling, and shared
   UI contracts. Run the affected project tests before the full solution.
6. For WinUI changes, build `OpenBlade.Tray` and inspect the rendered app when
   interactive access is available. XAML contract tests do not prove visual
   quality.
7. For hardware changes, establish exact-model source evidence and software
   failure and recovery coverage before claiming source-reviewed support, and
   claim physical validation only after the relevant on-device checks under
   Hardware safety. Keep the two statuses separate.
8. Update `CHANGELOG.md` under `Unreleased` for user-visible changes.
   - Every new or materially changed bullet must link its implementing pull
     request as
     `([#123](https://github.com/OpenBladeProject/openblade-core/pull/123))`.
     Link pull requests, not tracking issues, and each implementing PR when a
     bullet combines changes. If the number is not yet known, open the draft
     PR first and add the verified reference before marking it ready or
     merging. Preserve existing references and published release snapshots;
     reference-only corrections to `Unreleased` link the original PR.
   - Write bullets for laptop owners under the language rules below: what
     changed and on which laptops, in one to three short sentences; for a fix,
     name the problem that is gone. State once any step the reader must take,
     such as closing Synapse first, and any limit that changes what they can
     do. Say "experimental" where it applies. Leave admission checks,
     readback, recovery sequences, internal names, validation history, and
     edge cases to the pull request and the relevant guide. Do not write
     bullets as disclaimers: no stacked "never" or "only" clauses, defensive
     caveats, or reassurances. Rewording a published release section keeps
     its heading, categories, bullets, links, and credits.
   - Credit outside contributors in every bullet that includes their code.
     An outside contributor is a pull request author or commit co-author who
     is not an owner, member, or collaborator of the repository; check the
     GitHub author association, not the name. Put
     `Thanks to [@login](https://github.com/login).` before the pull request
     link, listing each contributor. This covers code only, not issue reports,
     logs, or testing, and the credit stays when a maintainer finishes or
     rewrites an outside contribution.
   - The Nightly workflow treats each published tag as a release boundary,
     attaches an exact-source changelog snapshot, and opens or updates a draft
     pull request that moves included entries into dated
     `## [X.Y.Z-nightly.N] - YYYY-MM-DD` sections, keeping post-build entries
     under `Unreleased`. Review that generated diff; do not hand-edit the
     workflow-owned branch or bypass its exact-tag and force-with-lease guards.
     Keep entries as `- ` bullets under `### ` categories; continuation
     paragraphs, nested lists, and fenced blocks belong to the preceding
     bullet. Editing a bullet already in a published nightly creates a new
     entry at the next boundary while the earlier section keeps its exact
     published wording.
   - Nightly preparation leaves a draft: review and merge the generated
     changelog PR before dispatching `finalize-nightly.yml` on `main` with its
     exact tag. Hosted and local publication must both use
     `build/Complete-NightlyRelease.ps1`, which validates live release history
     and the source snapshot against current `main` before making the draft
     public. A draft PR alone does not complete the changelog.
   - Publishing a release by hand skips the Nightly workflow's changelog job,
     so record the published
     section in the same change: regenerate it with
     `Write-OpenBladeNightlyChangelogSnapshot` from `build/NightlyChangelog.ps1`
     and confirm with `build/Validate-ChangelogReleases.ps1`, which fails when a
     published release has no dated section or no comparison link.
9. Commit and push coherent slices. Do not bundle evidence records, product
   code, history maintenance, and unrelated formatting in one commit.
10. Preserve the line endings declared by `.editorconfig` and `.gitattributes`.
    Patch application can insert LF-only lines into an existing CRLF file, and
    `git diff --check` does not detect that mixed state. Before committing,
    inspect every touched text file for mixed endings and normalize the whole
    file to its declared convention. Treat Git's `LF will be replaced by CRLF`
    warning as unfinished work.
11. Prefer the authenticated GitHub CLI (`gh`) over application connectors for
    GitHub reads and writes; use a connector only when `gh` cannot perform the
    operation. If `gh` is available but genuinely unauthenticated, ask the user
    before falling back to a connector. On managed hosts, a sandboxed
    `gh auth status` failure that includes config or keyring access-denied
    warnings is not proof of expired credentials: retry the exact read with
    approved host access, and ask for reauthentication only if that also
    fails.
12. Every pull request gets an independent review of its final product diff
    before it merges, from a model other than the one that wrote the change.
    Auto-merge does not replace that review: enable it only after the review
    and any resulting fixes are done, and turn it off while a review is
    pending. Verify each finding against the code before acting on it. A fix
    for a confirmed medium or higher production-logic finding gets a review of
    that delta; refreshing from `main`, version bumps, and changelog-only
    edits need no further review.
13. Branch cleanup is part of finishing every task that creates or uses a task
    branch, including local-only work and merged or closed pull requests.
    - Before handing back, verify the task's final state, the exact local and
      remote tips, and all linked worktrees. For landed work, prove the tips
      are reachable from the refreshed `origin/main`. For closed or abandoned
      work with unique commits, delete only after the user explicitly
      authorizes discarding them or the commits are preserved in an agreed
      location.
    - Preserve dirty files, untracked artifacts, and worktrees used by other
      tasks. Remove the clean, dedicated worktree through its owning tool, then
      delete the retired local branch and any matching remote branch. Never
      force-remove a worktree or branch to get past a failed check. Verify the
      refs are gone and report any cleanup blocker.
    - After any successful branch merge, update the primary checkout (the one
      that is not a linked worktree) with `git pull --ff-only origin main`;
      this is the one exception to the landing-checkout rule above. Confirm
      first that the pull preserves local changes. If local modifications or
      divergence prevent a safe fast-forward, report the blocker rather than
      stashing, resetting, or discarding work.

## README, documentation, and UI language

The concise [README](README.md), approved in
[PR #558](https://github.com/OpenBladeProject/openblade-core/pull/558), is the
writing reference for user-facing documentation and app UI text: labels,
helper text, tooltips, status messages, notifications, and confirmation
dialogs in the tray, graphical installer, and native setup, including their
translations.

- Write for laptop owners in plain, direct English, preferring familiar words,
  concrete actions, and short sentences over implementation jargon.
- Keep the README a brief introduction: purpose, supported laptops and Windows
  requirements, main features, installation, and links to detailed guides. The
  approved version is about 440 words; treat that as a guide to brevity, not a
  hard limit, and put substantial new detail in a linked guide.
- Avoid lawyer-like disclaimers, defensive caveats, repeated warnings,
  promotional claims, and absolute promises about support or reliability.
  Delete redundant disclaimers outright rather than replacing them with
  another warning or reassurance.
- State a limitation once, near the relevant feature or step, when it changes
  what the reader can do, needs to check, or should expect. Keep admission
  rules, compatibility checks, failure handling, and validation history in the
  relevant technical guide.
- State actions positively and concretely, for example "Start HyperBoost
  manually." or "Start it normally; setup asks for administrator permission
  when needed." Avoid stacking statements about what a feature never does.
  Routine entry and restoration behavior belongs in usage or technical detail,
  not as a caveat on every feature description.
- Prefer compact feature bullets to many small sections. Avoid repetitive
  bold-label lists, filler, and redundant explanations of what the app does
  not do.
- Preserve meaning while shortening: safety gates, model and firmware limits,
  process exclusions, and benchmark sampling conditions stay accurate, without
  weakening a requirement or overstating support. Distinguish tested firmware
  provenance from actual production admission restrictions. Keep English,
  Russian, and Chinese versions aligned.
- In UI text, state the current condition, consequence, and next action when
  needed. Keep data-loss warnings, uncertain-write and recovery instructions,
  and required safety or compatibility limits explicit; remove internal detail
  that does not help the user decide or act.
- Review documentation and UI text edits for factual accuracy, length,
  repetition, and tone, and verify changed behavior claims against the
  implementation. Detailed engineering guides keep the precision their readers
  need.
- Follow [the localization workflow](docs/localization.md) when changing UI
  text: update source fallbacks and matching translations, preserve
  placeholders and access keys, and regenerate the authoritative catalogs and
  pseudo locale. Review translations as a complete feature using its glossary,
  behavior, and rendered screens, and give changed wording a separate language
  review; mechanical resource checks do not establish natural phrasing. Record
  uncertain terms in the PR and keep button labels consistent with
  instructions that name them.

## Versioning and commits

Follow [VERSIONING.md](VERSIONING.md). In short:

- Name branches for the work, not the agent or vendor, with purpose prefixes
  such as `feat/`, `fix/`, `docs/`, `chore/`, or `refactor/`; never `codex/` or
  `claude/`.
- `Directory.Build.props` is the product-version source of truth.
- Every pull request must complete the `Version impact`, exact `Version change`,
  and `Reason` fields defined in `VERSIONING.md`. Apply any required bump to
  `OpenBladeVersion` in the same pull request, then refresh from `main` and
  recalculate before marking it ready or merging.
- Profile/config schema and IPC protocol versions are independent integers
  with explicit compatibility rules and migrations.
- Use Conventional Commits, `type(optional-scope): imperative summary`, for
  example `feat(tray): add special-key bindings`,
  `fix(service): retain device state during reconnect`, or
  `chore(evidence): record restored fan validation`. Do not capitalize the
  first word after the colon or end with a period; keep the subject at or
  below 72 characters when practical.

## Verification baseline

For a normal product change:

```powershell
dotnet build OpenBlade.slnx -p:NuGetAudit=false --no-restore
dotnet test OpenBlade.slnx -p:NuGetAudit=false --no-build --no-restore
```

- **Managed hosts.** Run the full solution test command with approved host
  access from the outset. The sandbox consistently denies the loopback client
  in
  `NamedPipeControlServerTests.ServeOnceAsync_ReadsRequestBeforeResolvingWindowsClientContext`
  with `UnauthorizedAccessException`; that is a sandbox permission failure, not
  a regression. Focused test projects that do not exercise Windows named-pipe
  client identity may still run in the sandbox. NuGet restore and publish
  commonly fail there with `NU1900` because
  `https://api.nuget.org/v3/index.json` is unreachable: retry the exact command
  with approved host network access before diagnosing a package or project
  failure, and do not change package sources or suppress restore errors.
- **Execution policy.** Where local policy blocks repository `.ps1` files, run
  them in a child process with
  `powershell.exe -NoProfile -ExecutionPolicy Bypass -File <script>`. This
  bypass is process-scoped; never replace it with a machine policy change.
  When running several scripts, check and propagate each child exit code: a
  parent pipeline can return success after printing script-load errors, which
  is not a valid test result.
- **Release and setup changes.** Use `build/Publish.ps1` and the payload
  validation tests. Do not run production publishing from a OneDrive-linked
  worktree, where the deep WiX upgrade-probe extraction path repeatedly fails
  during validated cleanup even after binaries and installers build. Create a
  short, detached exact-commit worktree under `C:\tmp` and run the unchanged
  `build/Publish.ps1` there. Never install artifacts left in `.staging` by the
  failed OneDrive-path run.
- **Unattended installation.** An explicitly approved unattended installation
  may use only the enrolled fixed-operation local-development deployment
  broker, and only when the approved operation completes without displaying or
  requiring an interactive UAC prompt. While the user is unavailable, never
  initiate or wait for UAC, invoke generic elevation, use the broker for
  generic command execution, bypass its fixed-operation authorization, or fall
  back to another installation path.
- **Installer launch integrity.** The graphical installer success page
  launches the installed Tray from the WiX bootstrapper's current user context,
  and the Tray starts the Session Agent. The ordinary double-click flow keeps
  both at normal integrity; an explicitly elevated bootstrapper makes them
  inherit elevation, so interactive validation starts the bundle normally, not
  with **Run as administrator**. Quiet installs deliberately suppress that UI
  and launch: a quiet-install validation must relaunch the installed Tray from
  its original normal-integrity parent and must not report success until exactly
  one Tray and one Session Agent are running. This caller-controlled relaunch
  does not solve the Partner Center-owned Store invocation tracked in issue
  #25.

## Live tray patching

For UI-only changes on a machine with OpenBlade installed, use the tray-only
path only when shared Contracts and both IPC versions are unchanged; otherwise
do a coordinated full install. Follow
[live tray patching](docs/live-tray-patching.md) step by step: it stages and
hash-verifies the complete payload, copies it from one short-lived elevated
child that launches nothing, relaunches the Session Agent and then the tray
from the normal-integrity parent, and lists the known failure signatures. Do
not repeatedly retry a failed Program Files copy: sandbox escalation is not
Windows administrator elevation.
