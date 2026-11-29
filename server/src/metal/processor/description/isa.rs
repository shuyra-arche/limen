//! Shared storage of already interpreted architectural capability facts.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Extensions {
    known: u16,
    present: u16,
}

impl Extensions {
    pub(super) const fn new(known: u16, present: u16) -> Self {
        Self {
            known,
            present: present & known,
        }
    }

    pub(super) const fn record(&mut self, extension: u16, support: Option<bool>) {
        if let Some(present) = support {
            self.known |= extension;
            if present {
                self.present |= extension;
            } else {
                self.present &= !extension;
            }
        } else {
            self.known &= !extension;
            self.present &= !extension;
        }
    }

    pub(super) const fn supports(self, extension: u16) -> Option<bool> {
        if self.known & extension == extension {
            Some(self.present & extension == extension)
        } else {
            None
        }
    }
}
