//! Optional, bounded observer input. Only opted-in fixtures read it.
//! Keep the selected index, never a borrow of firmware or loader storage.
use core::sync::atomic::{AtomicUsize, Ordering};

pub struct Cases {
    names: &'static [&'static str],
    index: AtomicUsize,
}

impl Cases {
    pub const fn new(names: &'static [&'static str]) -> Self {
        Self {
            names,
            index: AtomicUsize::new(usize::MAX),
        }
    }

    pub fn selected(&self) -> Option<&'static str> {
        self.names.get(self.index.load(Ordering::Acquire)).copied()
    }

    fn select(&self, bytes: &[u8]) -> Result<(), ()> {
        let index = self
            .names
            .iter()
            .position(|name| name.as_bytes() == bytes)
            .ok_or(())?;
        self.index
            .compare_exchange(usize::MAX, index, Ordering::Release, Ordering::Relaxed)
            .map(|_| ())
            .map_err(|_| ())
    }

    /// SBI provides the argument with the original device tree. On UEFI
    /// the input was already captured before ExitBootServices.
    pub fn before_collection(&self, _boot: &crate::Boot<'_>) {
        #[cfg(limen_handoff = "sbi")]
        {
            let tree = _boot.device_tree_description().expect("guest device tree");
            let chosen = tree.find_path(b"/chosen").unwrap().expect("chosen node");
            if let Some(args) = chosen.property(b"bootargs").unwrap()
                && let Some(value) = args.strip_prefix(b"limen.case=")
            {
                self.select(value.strip_suffix(&[0]).expect("terminated boot argument"))
                    .expect("unknown observer case");
            }
        }
    }

    #[cfg(limen_handoff = "uefi")]
    pub fn prepare(&self) -> Result<(), uefi_fixture::Status> {
        let mut buffer = [0u8; 33];
        if let Some(bytes) = uefi_fixture::observer_input(&mut buffer)? {
            self.select(bytes)
                .map_err(|_| uefi_fixture::Status::INVALID_PARAMETER)?;
        }
        Ok(())
    }
}
