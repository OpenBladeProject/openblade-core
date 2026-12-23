---
title: Removing the generic battery validation commands from OpenBlade.Capture
author: Jack
date: 2026-12-23
branch: refactor/remove-battery-validation-commands
touches:
  - src/OpenBlade.Capture/Program.cs
  - src/OpenBlade.Protocol/BatteryValidationRunFactory.cs
---

## Decided
validate-battery, validate-protection-off and validate-temporary-full-charge are gone. The RZ09-0528 commands validate-rz09-0528-02c6-battery and validate-rz09-0528-02c6-temporary-full-charge still use BatteryValidationSession and TemporaryFullChargeValidationSession, so those stay. query-battery used the staged write-and-restore run only to read once; it now uses the plain factory the RZ09-0528 commands already used, renamed BatteryValidationRunFactory. Bounded actor cleanup is BoundedValidationActorDisposal.

## Tried and ruled out
Deleting everything named BatteryValidation*. BatteryValidationFactory, the probe, the protocol and the setting enum serve production.

## Watch out
PublicApiBaseline.txt and PublicProtocolSurfaceTests both pin the public factory methods.
