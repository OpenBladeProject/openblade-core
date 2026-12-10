---
title: "RZ09-0370 Fn primary: PID0270 driver sources and report-geometry gap"
author: Jack
date: 2026-12-10
branch: claude/serene-rhodes-9efefb
cost: { minutes: 4, tokens: 153377 }
---

## Decided
For #1038 (RZ09-0370, 1532:0270) the Microsoft Update Catalog has a Microsoft-signed PID 0270 package: the Keyboard, Mouse and two HIDClass entries dated 2021-01-17 all point to one CAB (43,971 bytes, SHA-256 a35b40a05eb114fae2f32eabd94369dc25393b7b594f3cc3d10f86bc579f3cf9, signed by Microsoft Windows Hardware Compatibility Publisher). Its plain-text CFFILE table lists RzDevU_0270_{Dkm,Kbd,Mou,VCon}.inf, RzDev_0270.sys and four catalogs, and no RzCommon. Prefer it to the Razer PID0270Drv_v0.1.2.0 NSIS carrier, as RZ09-0328 did: that carrier is the same 0.1.2.0 vintage as 0255's, whose .71 legacy catalogs fail current-OS policy.

## Tried and ruled out
Function-row driver admission needs more than a RazerSnapTapDriverProfile. FunctionRowDriverContext maps each ProductId to a RazerBladeInputDeviceKind with an exact Fn decoder (WindowsReactiveKeyboardSource.ProcessHid accepts 16-byte reports for 0484 and 3-byte for the Blade 16s), and SnapTapDriverSupervisor.AdmitFeatures gates on 02E0/02C6/02A0. The 2026-11-13 MCU review found no keyboard MCU firmware for 0370, so no vendor source yet establishes the report geometry.

## Watch out
Extraction needs explicit user approval of the extractor; this host has no 7-Zip. Candidates are the in-repo LZMA SDK 26.05 decoder for the carrier and Windows' expand.exe for the CAB. Before admitting anything, check whether RzDev_0270.sys (the DKM lower filter on USB MI_01, and the VCon virtual collection descriptor) shows the report-4 layout.
