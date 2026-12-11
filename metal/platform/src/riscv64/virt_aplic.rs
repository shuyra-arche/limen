//! virt with direct APLIC delivery and the ACLINT local interrupt block.

use super::{ExternalInterrupt, InterruptWiring};

pub const INTERRUPTS: InterruptWiring = InterruptWiring {
    external: ExternalInterrupt::Aplic,
    aclint: true,
    sstc: false,
};
