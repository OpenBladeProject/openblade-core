//! Who may be at the other end of the relay.
//!
//! The Agent accepts only a worker of the helper it launched: the client's
//! Toolhelp parent is that exact supervisor, which the Agent holds open and
//! whose start time it recorded at launch, and the client started no
//! earlier than it. The worker accepts only its supervisor's own Agent: the
//! pipe's server is its supervisor's Toolhelp parent, which started no
//! later than the supervisor. Both sides also require a running process of
//! their own session, image and user (`process::trusted_parent`). A start
//! time that cannot be read refuses, so a reused process id never passes.
use super::super::process::{Parent, trusted_parent};

/// What one side could read of a process.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Facts {
    pub(crate) id: u32,
    /// Its Toolhelp parent.
    pub(crate) parent: Option<u32>,
    /// Its creation time as a FILETIME.
    pub(crate) created: Option<u64>,
    pub(crate) running: bool,
    pub(crate) session: Option<u32>,
    pub(crate) image: Option<String>,
    pub(crate) user: Option<String>,
}

impl Parent for Facts {
    fn running(&self) -> bool {
        self.running
    }
    fn session(&self) -> Option<u32> {
        self.session
    }
    fn image(&self) -> Option<String> {
        self.image.clone()
    }
    fn user(&self) -> Option<String> {
        self.user.clone()
    }
}

/// This process's own session, image and user.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Own<'a> {
    pub(crate) session: Option<u32>,
    pub(crate) image: Option<&'a str>,
    pub(crate) user: Option<&'a str>,
}

impl Own<'_> {
    fn trusts(&self, process: &Facts) -> bool {
        trusted_parent(process, self.session, self.image, self.user)
    }
}

/// The Agent's check of a client: a worker started by `supervisor`, the
/// exact helper this relay serves.
pub(crate) fn own_worker(client: &Facts, supervisor: &Facts, own: Own<'_>) -> bool {
    own.trusts(supervisor)
        && own.trusts(client)
        && client.parent == Some(supervisor.id)
        && matches!(
            (client.created, supervisor.created),
            (Some(client), Some(supervisor)) if client >= supervisor
        )
}

/// The worker's check of the pipe's `server`: its `supervisor`'s own Agent.
pub(crate) fn own_agent(server: u32, agent: &Facts, supervisor: &Facts, own: Own<'_>) -> bool {
    server == agent.id
        && supervisor.parent == Some(agent.id)
        && own.trusts(agent)
        && matches!(
            (agent.created, supervisor.created),
            (Some(agent), Some(supervisor)) if agent <= supervisor
        )
}
