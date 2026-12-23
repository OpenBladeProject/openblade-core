# Reviewed driver catalog snapshots

These metadata-only fixtures are copied from
[blade-driver-catalog commit 60adc8e](https://github.com/OpenBladeProject/blade-driver-catalog/tree/60adc8e510097344f34244fd113dd4be949a9d81):

- `ThxNativeComponentCatalog.json`: `components/thx-v4-native/1.1.1.0/component.json`
- `ThxRznb11StackCatalog.json`: `components/thx-rznb11/4.2.29.1159/stack.json`
- `ThxRznb12StackCatalog.json`: `components/thx-rznb12/4.2.41.2499/stack.json`
- `ThxRznb12CachedStackCatalog.json`: `components/thx-rznb12/4.2.37.1621/stack.json`
- `ThxLegacyStackCatalog.json`: `components/thx-legacy/2.6.5.0/stack.json`
- `ThxBaseAudioPrerequisitesCatalog.json`: `evidence/thx-base-audio/prerequisites.json`

When adding a model to `RazerBladeModelCatalog`, review every catalog entry
against exact-model vendor evidence and update the catalog ledger first.
Refresh the snapshots from the reviewed catalog commit and update this link.
`NotEstablished` records missing evidence, not a runtime incompatibility claim.
The legacy snapshot records Realtek OEM codec tuning, embedded model-specific
THX SCU tuning and the catalog-authenticated exact-codec child extension.
The complete endpoint FX chain and installation contract remain unverified,
so fresh installation stays blocked. The cached rznb12 snapshot pins
the published original carrier and protected inner execution recipe; it remains
an experimental whole-stack candidate with both-endpoint read admission.
The prerequisite snapshot pins the complete Intel CopyINF and Realtek base
closures and every root-INF match. Windows inbox audio files are checked on
the target machine and are not redistributed. Clean installation remains unvalidated.
The fixtures contain no vendor binaries and tests make no network requests.

`DriverCatalogApplicability.json` is copied from `catalog/applicability.json` in
[commit ddec8e2](https://github.com/OpenBladeProject/blade-driver-catalog/tree/ddec8e2d1381d22dd1dcc72913861a50d0457ab4)
for RZ09-0406 (24 models, 168 artifact decisions). The RZ09-0313 profile and its seven
NotEstablished decisions (25 models, 175 decisions) were added here for issue 1081
ahead of the matching catalog update. The fifteen profiles reviewed on 2026-12-22 and
their 105 NotEstablished decisions (40 models, 280 decisions) were added the same way.
RZ09-0238 appears twice, for USB products 0233 and 0240. Other snapshots
retain the original component pins above.
