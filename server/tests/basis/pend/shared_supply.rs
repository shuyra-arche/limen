use super::*;
use crate::basis::pend::{BranchRevoker, HeldPend, HoldingAccess, HoldingSlot};

impl<Permit: Copy + Send + Sync> PendPool<Permit> {
    pub(in crate::basis::pend) fn test_issue(
        &'static self,
        receiver: &'static HoldingSlot<Permit>,
        permit: Permit,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        self.plan_publication(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(TurnMode::Slow, |held| {
            let receiver = receiver.prepare(held)?;
            let (_, reference) = self.publish_record(held, &permit, Ancestry::Private)?;
            let original = reference.locator();
            Ok((
                receiver.install(held, HeldPend(reference)),
                BranchRevoker::issued(original),
            ))
        })?
    }

    pub(in crate::basis::pend) fn test_record(
        &'static self,
        id: PendId,
    ) -> Result<PooledRecord<Permit>, Error> {
        let mut cursor = RecordCursor::default();
        for _ in 0..64 {
            match self.discover(&mut cursor, 64, |_, _| true)? {
                RecordDiscovery::Found(record) if record.pend_id() == id => return Ok(record),
                RecordDiscovery::Found(_) | RecordDiscovery::More => {}
                RecordDiscovery::End => return Err(Error::Receiver),
            }
        }
        Err(Error::Capacity)
    }
}
