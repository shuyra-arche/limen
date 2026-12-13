//! virt with PLIC delivery and the supervisor Sstc comparator.

use super::{ExternalInterrupt, InterruptWiring};

pub const INTERRUPTS: InterruptWiring = InterruptWiring {
    external: ExternalInterrupt::Plic,
    aclint: false,
    sstc: true,
};
