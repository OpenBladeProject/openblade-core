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
[commit 4908de5](https://github.com/OpenBladeProject/blade-driver-catalog/tree/4908de58125a3b4e135a9cb5baf69d5f2be325d5)
for RZ09-0369 (23 models, 161 artifact decisions). Other snapshots
retain the original component pins above.
