//! Native User execution as observed by the trusted dispatcher.
//! No selector is interpreted and no scheduling authority is stored here.

/// Addresses of one immutable program, supplied by the original root owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Image {
    pub entry: usize,
    pub stack: usize,
    pub arguments: usize,
    pub argument_count: usize,
    pub executable: (usize, usize),
    pub writable_stack: (usize, usize),
    pub readonly: (usize, usize),
}

impl Image {
    pub(crate) fn valid(self) -> bool {
        let (code, code_end) = self.executable;
        let (stack, stack_end) = self.writable_stack;
        let (data, data_end) = self.readonly;
        let disjoint = |a: (usize, usize), b: (usize, usize)| a.1 <= b.0 || b.1 <= a.0;
        code != 0
            && code <= self.entry
            && self.entry.is_multiple_of(2)
            && self.entry.checked_add(4).is_some_and(|end| end <= code_end)
            && self.stack.is_multiple_of(16)
            && self.stack <= stack_end
            && stack != 0
            && self.stack.checked_sub(16).is_some_and(|low| low >= stack)
            && data != 0
            && data < data_end
            && disjoint(self.executable, self.writable_stack)
            && disjoint(self.executable, self.readonly)
            && disjoint(self.writable_stack, self.readonly)
            && match self.argument_count {
                0 => self.arguments == 0,
                count => {
                    self.arguments >= data
                        && self.arguments.is_multiple_of(8)
                        && count
                            .checked_mul(8)
                            .and_then(|bytes| self.arguments.checked_add(bytes))
                            .is_some_and(|end| end <= data_end)
                }
            }
    }
}

pub(crate) const fn supported() -> bool {
    cfg!(all(limen_target, target_arch = "riscv64"))
}

#[cfg(limen_target)]
mod live {
    use super::Image;
    use crate::metal::memory::mmu::treaty::Context;

    #[cfg(target_arch = "riscv64")]
    use crate::metal::{
        memory::mmu::internal::riscv64::context::Context as NativeContext,
        processor::execution::runtime::{
            NativeUserStep, RuntimeTrap, UserCapture, UserContinuation, UserMemory, UserStart,
        },
    };

    /// Neither this object nor a captured call is an admission grant.
    pub(crate) struct Ready {
        #[cfg(target_arch = "riscv64")]
        native: UserContinuation,
        #[cfg(not(target_arch = "riscv64"))]
        unavailable: core::convert::Infallible,
    }

    pub(crate) struct Capture {
        #[cfg(target_arch = "riscv64")]
        native: UserCapture,
        #[cfg(not(target_arch = "riscv64"))]
        unavailable: core::convert::Infallible,
    }

    #[cfg_attr(
        not(target_arch = "riscv64"),
        expect(
            dead_code,
            reason = "the unsupported backend cannot produce a User step"
        )
    )]
    pub(crate) enum Step {
        Trap(Capture),
        #[cfg_attr(
            all(target_arch = "riscv64", not(limen_firmware = "sbi")),
            expect(
                dead_code,
                reason = "only a current SBI receiver returns this unentered frame"
            )
        )]
        Recheck(Ready),
        Interrupted {
            next: Option<Ready>,
            pc: u64,
        },
    }

    pub(crate) fn context_supported(context: Context) -> bool {
        #[cfg(target_arch = "riscv64")]
        {
            context.is_current()
                && RuntimeTrap::current().is_some()
                && NativeContext::current().and_then(NativeContext::mode)
                    == Some(crate::metal::memory::mmu::internal::riscv64::format::Format::Sv39)
        }
        #[cfg(not(target_arch = "riscv64"))]
        {
            let _ = context;
            false
        }
    }

    /// # Safety
    /// The original continuing owner holds the validated User image and
    /// its original address ranges through every native use.
    pub(crate) unsafe fn prepare(image: Image, context: Context) -> Option<Ready> {
        #[cfg(target_arch = "riscv64")]
        {
            if !context.is_current() {
                return None;
            }
            let root = NativeContext::current()?;
            let runtime = RuntimeTrap::current()?;
            let native = unsafe {
                runtime.prepare_user(
                    UserMemory {
                        root,
                        executable: image.executable.0..image.executable.1,
                        stack: image.writable_stack.0..image.writable_stack.1,
                    },
                    UserStart {
                        entry: image.entry,
                        stack: image.stack,
                        arguments: [image.arguments, image.argument_count],
                    },
                )
            }
            .ok()?;
            Some(Ready { native })
        }
        #[cfg(not(target_arch = "riscv64"))]
        {
            let _ = (image, context);
            None
        }
    }

    impl Ready {
        /// # Safety
        /// Caller revalidated the exact running execution and actual image
        /// authorization. Its trusted storage survives the native step.
        pub(crate) unsafe fn enter(self) -> Option<Step> {
            #[cfg(target_arch = "riscv64")]
            {
                let runtime = RuntimeTrap::current()?;
                Some(match unsafe { runtime.step_published_user(self.native) }? {
                    NativeUserStep::Trap(native) => Step::Trap(Capture { native }),
                    #[cfg(limen_firmware = "sbi")]
                    NativeUserStep::Recheck(native) => Step::Recheck(Ready { native }),
                    NativeUserStep::Interrupted { next, pc } => Step::Interrupted {
                        next: next.map(|native| Ready { native }),
                        pc: pc as u64,
                    },
                })
            }
            #[cfg(not(target_arch = "riscv64"))]
            match self.unavailable {}
        }
    }

    impl Capture {
        pub(crate) fn call(&self) -> Option<(u64, [u64; 6])> {
            #[cfg(target_arch = "riscv64")]
            {
                self.native.call()
            }
            #[cfg(not(target_arch = "riscv64"))]
            match self.unavailable {}
        }

        pub(crate) fn page_fault(
            &self,
        ) -> Option<crate::metal::processor::treaty::PageFaultReport> {
            #[cfg(target_arch = "riscv64")]
            {
                self.native.page_fault()
            }
            #[cfg(not(target_arch = "riscv64"))]
            match self.unavailable {}
        }

        /// Leave through the exact dispatcher. A retained fault returns to
        /// this stack only after the original recovery owners admit a retry.
        ///
        /// # Safety
        /// The caller owns this exact occupied supervisor continuation and
        /// its native context. No guard may cross the cooperative switch.
        pub(crate) unsafe fn depart_page_fault<Occupancy: Copy + Eq>(
            self,
            local: &crate::metal::processor::treaty::LocalExecution<'_, Occupancy>,
            occupancy: Occupancy,
            continuation: &crate::metal::processor::treaty::Continuation,
            retained: bool,
        ) -> Option<Ready> {
            #[cfg(target_arch = "riscv64")]
            {
                let report = self.native.page_fault()?;
                if !unsafe {
                    local.depart_user_page_fault(occupancy, continuation, report, retained)
                } {
                    return None;
                }
                assert!(retained, "terminal User fault resumed");
                Some(Ready {
                    native: self.native.retry().ok()?,
                })
            }
            #[cfg(not(target_arch = "riscv64"))]
            {
                let _ = (local, occupancy, continuation, retained);
                match self.unavailable {}
            }
        }

        pub(crate) fn pc(&self) -> u64 {
            #[cfg(target_arch = "riscv64")]
            {
                self.native.report().pc as u64
            }
            #[cfg(not(target_arch = "riscv64"))]
            match self.unavailable {}
        }

        pub(crate) fn reply(self, words: [u64; 3]) -> Option<Ready> {
            #[cfg(target_arch = "riscv64")]
            {
                Some(Ready {
                    native: self.native.reply(words).ok()?,
                })
            }
            #[cfg(not(target_arch = "riscv64"))]
            {
                let _ = words;
                match self.unavailable {}
            }
        }
    }
}

#[cfg(limen_target)]
pub(crate) use live::{Step, context_supported, prepare};
