//! Withdraw the Mapping selected by an original logical recovery attempt.
use crate::basis::nest::{Error, MappingId, RecoveryAttempt, RecoveryDecision};
impl crate::basis::nest::Nest {
    pub fn retract_recovery(
        &self,
        attempt: RecoveryAttempt,
        mapping: MappingId,
    ) -> Result<(), Error> {
        self.state.acquire(|state| {
            let r = state.request(attempt)?;
            if r.terms.context.nest() != mapping.nest()
                || !matches!(r.decision,RecoveryDecision::Published{projection,..} if projection.mapping()==mapping)
            {
                return Err(Error::Scope);
            }
            match state.address.mappings.close(mapping) {
                Err(Error::Gone) => Ok(()),
                result => result,
            }
        })?
    }
}
