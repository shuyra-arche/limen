//! Direct consent fixtures exercise the original offer mechanics without
//! constructing a real service. This witness is local to submitting terms.
use crate::basis::{
    cage::consent::{Issuer, Offer},
    pend::Error,
};

impl<S: Copy + Eq + Send, P: Copy + Eq + Send + Sync, const N: usize> Issuer<S, P, N> {
    pub(in crate::basis) fn fixture_offer(
        &self,
        source: S,
        permits: [P; N],
    ) -> Result<Offer<S, P, N>, Error> {
        struct Terms;
        impl<P> super::sealed::Issue<P> for Terms {}
        self.offer(source, permits, Terms)
    }
}
