//! Exclusive prepaid places for each provider's original native material.
use super::{CellPage, ContextId, Error, QualifiedRoot, RootRetirement, Slot, device};
use crate::basis::nest::{NestLocator, mapping::DeviceEffects};

pub struct Custody<P> {
    locator: NestLocator,
    context: ContextId,
    local: Slot,
    pub(in crate::basis::nest) payload: P,
}

impl<P> Custody<P> {
    pub(in crate::basis::nest) fn context(&self) -> ContextId {
        self.context
    }

    pub(in crate::basis::nest) fn new(
        locator: NestLocator,
        context: ContextId,
        local: Slot,
        payload: P,
    ) -> Self {
        assert_eq!(locator.id(), context.nest());
        Self {
            locator,
            context,
            local,
            payload,
        }
    }
}

pub(super) enum ProcessorMaterial {
    Assigned,
    Frozen(QualifiedRoot<CellPage>),
    Retiring(RootRetirement<CellPage>),
}

pub(super) enum ProcessorTransfer {
    Offered(QualifiedRoot<CellPage>, super::association::SourceUse),
    Returned(QualifiedRoot<CellPage>),
}

impl ProcessorTransfer {
    pub(super) fn root(&self) -> &QualifiedRoot<CellPage> {
        match self {
            Self::Offered(root, _) | Self::Returned(root) => root,
        }
    }

    pub(super) fn into_root(self) -> QualifiedRoot<CellPage> {
        match self {
            Self::Offered(root, source) => {
                source.release();
                root
            }
            Self::Returned(root) => root,
        }
    }
}

pub(crate) struct DeviceMaterial {
    pub(crate) native: device::Custody<CellPage>,
    pub(crate) effects: DeviceEffects,
}

impl DeviceMaterial {
    pub(super) fn new(tree: super::DeviceRoot) -> Self {
        Self {
            native: device::Custody::new(tree),
            effects: DeviceEffects::new(),
        }
    }
}

/// Prepaid positions for independently owned roots and their retirement.
pub struct ProcessorStorage<const N: usize> {
    slots: [Option<Custody<ProcessorMaterial>>; N],
}

impl<const N: usize> ProcessorStorage<N> {
    pub const fn new() -> Self {
        Self {
            slots: [const { None }; N],
        }
    }
}

/// Original offer and return positions shared with the receiving processor.
/// This handoff still uses the original Nest Turn; idle native storage does not.
pub struct ProcessorTransfers<const N: usize>(pub(super) [Option<Custody<ProcessorTransfer>>; N]);

impl<const N: usize> ProcessorTransfers<N> {
    pub const fn new() -> Self {
        Self([const { None }; N])
    }
}

/// Prepaid positions for independent device trees, binding and one leaf per tree.
pub struct DeviceStorage<const N: usize>(pub(super) [Option<Custody<DeviceMaterial>>; N]);

impl<const N: usize> DeviceStorage<N> {
    pub const fn new() -> Self {
        Self([const { None }; N])
    }
}

/// Exclusive native material directory supplied at worker admission.
/// Empty logical Nests neither hold nor receive these material positions.
#[must_use]
pub struct Materials {
    pub(super) processors: &'static mut [Option<Custody<ProcessorMaterial>>],
    pub(super) devices: &'static mut [Option<Custody<DeviceMaterial>>],
}

impl Materials {
    pub fn new<const P: usize, const D: usize>(
        processors: &'static mut ProcessorStorage<P>,
        devices: &'static mut DeviceStorage<D>,
    ) -> Self {
        Self {
            processors: &mut processors.slots,
            devices: &mut devices.0,
        }
    }

    pub fn empty() -> Self {
        Self {
            processors: &mut [],
            devices: &mut [],
        }
    }

    pub(crate) fn processor_capacity(&self) -> usize {
        self.processors.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.processors.iter().all(Option::is_none)
            && self.devices.iter().all(Option::is_none)
    }
}

pub(super) fn vacant<P>(materials: &[Option<Custody<P>>]) -> Result<Slot, Error> {
    materials
        .iter()
        .position(Option::is_none)
        .and_then(Slot::new)
        .ok_or(Error::Capacity)
}

pub(super) fn original<P>(
    storage: &[Option<Custody<P>>],
    context: ContextId,
    position: usize,
) -> Option<&P> {
    let slot = storage.get(position)?;
    Some(&checked(slot, context, position)?.payload)
}

pub(super) fn original_mut<P>(
    storage: &mut [Option<Custody<P>>],
    context: ContextId,
    position: usize,
) -> Option<&mut Option<Custody<P>>> {
    let slot = storage.get_mut(position)?;
    checked(slot, context, position)?;
    Some(slot)
}

fn checked<P>(
    slot: &Option<Custody<P>>,
    context: ContextId,
    position: usize,
) -> Option<&Custody<P>> {
    let custody = slot.as_ref()?;
    (custody.context == context
        && custody.local.index() == position
        && custody.locator.id() == context.nest())
    .then_some(custody)
}

impl Materials {
    pub(in crate::basis::nest) fn device(
        &self,
        context: ContextId,
        position: usize,
    ) -> Option<&DeviceMaterial> {
        original(self.devices, context, position)
    }

    pub(in crate::basis::nest) fn device_mut(
        &mut self,
        context: ContextId,
        position: usize,
    ) -> Option<&mut DeviceMaterial> {
        let slot = original_mut(self.devices, context, position)?;
        Some(&mut slot.as_mut().expect("original device custody").payload)
    }
}
