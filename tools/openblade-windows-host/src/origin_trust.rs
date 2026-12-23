//! The trust checks every admission runs over a loaded origin, written once
//! over the evidence `Origin` reads from the package, the process and SCM.
//! A test supplies that evidence and runs the same checks.
use super::lifetime::{Lifecycle, Lifetime, through_stop};
use std::io;

/// The form of the loaded origin's trust a check needs. Stop revokes live
/// trust before the owned cleanup starts, so a check of that cleanup that
/// asks for `Live` can never pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trust {
    /// Before Stop: every request, and the cleanup of a suspend or a
    /// display-off.
    Live,
    /// After the expected Stop and only then: the owned Stop's cleanup.
    OwnedStop,
    /// `Live`, or `OwnedStop` once the expected Stop has revoked it: a
    /// cleanup in flight that Stop waits for (`through_stop`).
    ThroughStop,
}
impl Trust {
    /// Whether `lifetime` holds this trust. Lost trust holds none of them.
    fn verify(self, lifetime: &Lifetime) -> io::Result<()> {
        match self {
            Self::Live => lifetime.verify(),
            Self::OwnedStop => lifetime.verify_owned_stop(),
            Self::ThroughStop => through_stop(lifetime.verify(), || lifetime.verify_owned_stop()),
        }
    }
}

/// The `service` identity's capabilities that admit a mutation, as the
/// package names them for this composition.
#[cfg(feature = "service-thermal-mutation-v1")]
pub(crate) const MUTATION_CAPABILITIES: &str = if cfg!(feature = "service-temporary-charge-v1") {
    "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1"
} else if cfg!(feature = "service-battery-policy-v1") {
    "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1"
} else if cfg!(feature = "service-fan-mutation-v2") {
    "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2"
} else {
    "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1"
};

/// A loaded origin: the evidence it is trusted by, and the checks over that
/// evidence, which no implementation replaces.
pub(crate) trait TrustedOrigin: Send + Sync {
    fn lifetime(&self) -> &Lifetime;
    fn lifecycle(&self) -> &Lifecycle;
    /// The selected package, the original process and its SCM registration,
    /// read afresh.
    fn verify_evidence(&self) -> io::Result<()>;
    /// The package's `service` artifact identity.
    fn service_identity(&self) -> io::Result<Vec<u8>>;
    fn package_committed(&self) -> io::Result<bool>;
    fn package_mapping(&self) -> io::Result<Vec<u8>>;

    /// Evidence that fails ends every trust. The lifetime is checked again
    /// after it, for a Stop or a revocation that arrived meanwhile.
    fn verify_as(&self, trust: Trust) -> io::Result<()> {
        trust.verify(self.lifetime())?;
        let evidence = self.verify_evidence();
        if evidence.is_err() {
            self.lifetime().lose_trust();
        }
        evidence.and_then(|()| trust.verify(self.lifetime()))
    }
    fn committed_as(&self, trust: Trust) -> io::Result<bool> {
        self.verify_as(trust)?;
        self.package_committed()
    }
    fn mapping_as(&self, trust: Trust) -> io::Result<Vec<u8>> {
        self.verify_as(trust)?;
        self.package_mapping()
    }
    /// The artifact ID of a `service` image whose capabilities admit a
    /// mutation in this composition.
    #[cfg(feature = "service-thermal-mutation-v1")]
    fn mutation_artifact_as(&self, trust: Trust) -> io::Result<String> {
        self.verify_as(trust)?;
        let identity = self.service_identity()?;
        let fields = crate::native_package::lines(&identity, "OpenBlade.NativeArtifact.v2", 8)?;
        if fields[7] != MUTATION_CAPABILITIES {
            return Err(super::deny());
        }
        Ok(fields[0].to_owned())
    }
}
