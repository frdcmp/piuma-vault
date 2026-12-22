//! What each tenant keeps in this process, apart from every other's: the live-update buses (a
//! device hears only its own vault's changes), the turns in flight, the live recordings, the
//! sprite drafts, Pigeon's state and its bus.

use std::sync::Arc;

use super::{Tenant, TenantLocal};
use crate::apps::agents::control::TurnControl;
use crate::apps::notes::events::NotesEventBus;
use crate::apps::pigeon::events::Bus as PigeonBus;
use crate::apps::realtime::{Resource, ResourceEventBus};
use crate::apps::recorder::session::SessionRegistry;
use crate::apps::sprites::generate::GenerationStore;

impl<R: Resource + Send + Sync> TenantLocal for ResourceEventBus<R> {
    fn make(_: &Arc<Tenant>) -> Self {
        ResourceEventBus::new()
    }
}

impl TenantLocal for NotesEventBus {
    fn make(_: &Arc<Tenant>) -> Self {
        NotesEventBus::new()
    }
}

impl TenantLocal for TurnControl {
    fn make(_: &Arc<Tenant>) -> Self {
        TurnControl::new()
    }
}

impl TenantLocal for SessionRegistry {
    fn make(_: &Arc<Tenant>) -> Self {
        SessionRegistry::new()
    }
}

impl TenantLocal for GenerationStore {
    fn make(_: &Arc<Tenant>) -> Self {
        GenerationStore::new()
    }
}

/// Listens on the tenant's database for as long as the process runs.
impl TenantLocal for PigeonBus {
    fn make(t: &Arc<Tenant>) -> Self {
        PigeonBus::start(t.pool.clone())
    }
}
