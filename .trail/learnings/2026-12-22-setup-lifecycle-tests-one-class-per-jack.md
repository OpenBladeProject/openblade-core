---
title: "Setup lifecycle tests: one class per file, and a test platform that never reaches the real Windows"
author: Jack
date: 2026-12-22
branch: fix/setup-native-predecessor
---

## Decided
- Each Setup test file with `#if OPENBLADE_NATIVE_PACKAGE_TESTS` declares its own class with the file's name. The lifecycle script builds its filter from the file names, and AffectedCiRunner.Tests.ps1 compares that filter with the declared classes.
- WindowsSetupPlatformTestFactory gives private paths and throws for every part of Windows a test did not script. Do not set its defaults back to the product's.
- RunsFromStore keeps searching the whole command line. The Tray relies on it to start no Agent for a command that names the store in an argument.

## Tried and ruled out
- Partial classes to share helpers between files: a filter term by file name then selects nothing, and vstest only fails when no term matches at all.

## Watch out
- A managed release build trusts no native signature, so its Service does not start after a local-development native version, even a removed one.
