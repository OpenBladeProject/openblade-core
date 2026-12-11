---
title: "Native special keys: first part and managed vectors"
author: Jack
date: 2026-12-11
branch: feat/native-agent-special-keys
touches:
  - ".github/workflows/rust.yml"
  - docs/windows-native-thermal-mutation.md
  - rust/README.md
  - rust/crates/openblade-domain/src/special_keys.rs
  - rust/crates/openblade-platform-windows/src/agent_diagnostics.rs
  - src/OpenBlade.NativeCustody/NativeArtifact.cs
  - tests/OpenBlade.Deployment.Tests/WindowsNativeEpochTests.cs
  - tools/openblade-windows-host/Cargo.toml
  - tools/openblade-windows-host/build.rs
  - tools/openblade-windows-host/src/native_package.rs
---

## Decided
- Native special keys (agent-special-keys-v1) are delivered in two parts. This part is the pure decisions in openblade-domain, the binding file reader, the admission and press queue, and the two Service requests already served (cyclePerformanceShortcut, applyOneShotLaptopControl for Gaming mode). The keyboard hook, Raw Input and Fn-layer input stage is not built.
- Managed truth comes from a C# recorder (SpecialKeyActionExecutorTests.NativeVectors) that runs the real parser, state machines and executor and writes special-keys-vectors.json; Rust only replays it. Regenerate with OPENBLADE_REGENERATE_NATIVE_SPECIAL_KEY_VECTORS set to the data directory.
- The native Service publishes specialKeyBindingsAccess null and writableSpecialKeySlots 0, so managed's own admission rule admits no key and every key passes through.

## Tried and ruled out
- Treating U+001C..U+001F as white space: .NET char.IsWhiteSpace does not, and the vectors prove it. ToUpperInvariant folds U+017F to S but leaves U+0131, and OrdinalIgnoreCase named-key lookup is ASCII-only.
- serde_json::Value for the preference file: it sorts object members, so "the later of two members differing in case wins" cannot be told. bindings/ordered.rs keeps file order.
- perl s||| with escaped pipes in the pattern: the escaped delimiter becomes alternation and silently matches the empty string; use {} delimiters or the Edit tool.

## Watch out
- The input stage must share the single keyboard Raw Input registration with reactive lighting (KEYBOARD_INPUT owner token) and needs Fn observation, which native lacks.
- Local actions (SendInput, ShellExecute, microphone mute, lighting cycle) are Unserved gaps that fail with a fixed notice; do not read that as parity.
