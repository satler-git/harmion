use super::transaction::WorkerTransaction;
use harmion_domain::NodeId;
use harmion_node::{
    Error,
    sync_status::{Failure, Observation},
};

impl WorkerTransaction<'_> {
    pub(super) fn sync_observation(
        &mut self,
        _node: NodeId,
    ) -> Result<Option<Observation>, Error> {
        Ok(None)
    }

    pub(super) fn sync_failure(&mut self, _node: NodeId) -> Result<Option<Failure>, Error> {
        Ok(None)
    }
}
