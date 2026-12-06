//! Prepaid, distinct original Cage and typed return position for a native Flat.

macro_rules! supply {
    ($roots:expr) => {{
        use limen_server::basis::{
            cage::{CageStorage, ObjectRoots, ObjectSlot},
            flat::FlatObject,
        };
        static HOME: CageStorage = CageStorage::new();
        static mut ROOTS: ObjectRoots<{ $roots }> = ObjectRoots::new();
        // This single static initializer transfers the whole index into POSITION.
        static POSITION: ObjectSlot<FlatObject<()>> =
            ObjectSlot::with_roots(unsafe { &mut *(&raw mut ROOTS) });
        (HOME.create().unwrap(), &POSITION)
    }};
}
pub(super) use supply;
