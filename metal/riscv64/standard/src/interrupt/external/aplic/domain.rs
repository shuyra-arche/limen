//! The one physical domain's shared configuration, sources and lifecycle.

use metal::model::{Alignment, ByteLength};

use super::{
    Description, DomainDescription, Mode, Route, Source,
    direct::{self, Context, Receiver, encoding::Target},
    encoding::{DomainConfiguration, SourceConfiguration},
    registers::{Registers, Words},
    source::Sources,
};
use metal::interrupt::treaty::reception::Barrier;
use metal::{
    interrupt::treaty::reception::supervisor::Reception as LocalReception,
    memory::access::treaty::register::RegisterWindow,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Context,
    Scope,
    Range,
    Busy,
    Unconfirmed,
    Exhausted,
}

/// A partial shut cannot be reopened.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Prepared,
    Opening,
    Open,
    Shutting,
    Shut,
    Uncertain(Effect),
}

/// The exact operation whose hardware effect was not confirmed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    Opening,
    Configure(u32),
    Enable(u32),
    Receive,
    Mask(u32),
    ShutDelivery,
    Retire(u32),
}

// The public observation names the outstanding effect. Internally a mask
// also needs its origin: only a live domain can restore the local line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Prepared,
    Opening,
    Open,
    Uncertain(Effect),
    Shutting(Option<Effect>),
    Shut,
}

impl Phase {
    fn state(self) -> State {
        match self {
            Self::Prepared => State::Prepared,
            Self::Opening => State::Opening,
            Self::Open => State::Open,
            Self::Shutting(None) => State::Shutting,
            Self::Shut => State::Shut,
            Self::Uncertain(effect) | Self::Shutting(Some(effect)) => State::Uncertain(effect),
        }
    }

    fn hold(&mut self, effect: Effect) {
        *self = match *self {
            // A failed gate recheck cannot replace a source already owed.
            Self::Shutting(Some(_)) => return,
            Self::Shutting(None) => Self::Shutting(Some(effect)),
            _ => Self::Uncertain(effect),
        };
    }

    // Compute the permitted successor before observing the exact source.
    // Publish it only once the mask and any local restoration are confirmed.
    fn after_mask(self, source: u32) -> Result<Self, Failure> {
        match self {
            Self::Uncertain(Effect::Mask(id)) if id == source => Ok(Self::Open),
            Self::Shutting(Some(Effect::Mask(id))) if id == source => Ok(Self::Shutting(None)),
            _ => Err(Failure::Busy),
        }
    }
}

/// Exclusive authority over the common registers and sources of one APLIC domain.
#[must_use]
pub struct Domain<'description, 'resources> {
    description: DomainDescription<'description>,
    registers: Registers<'resources>,
    sources: Sources<'resources>,
    phase: Phase,
}

impl<'description, 'resources> Domain<'description, 'resources> {
    /// Take over a stopped direct-delivery domain and its one actual IDC.
    ///
    /// # Safety
    /// The caller exclusively owns the mapped supervisor domain and the original
    /// Hart's external reception. All prior source programming, delivery and
    /// device effects are settled. Keep the actual mapping and both owners alive
    /// until delivery and retirement are confirmed. Dropping either owner does
    /// not stop the hardware. The supplied storage covers the exact source
    /// count and starts vacant. No unsupported machine parent or extra IDC is
    /// accessed.
    pub unsafe fn admit(
        description: Description<'description>,
        mapping: &'resources mut RegisterWindow<'_>,
        storage: &'resources mut [Source],
        local: &'resources mut LocalReception,
        barrier: Barrier,
    ) -> Result<(Self, Context<'resources>), Failure> {
        let destination = description.destination();
        destination.verify_single()?;
        let description = description.domain();
        if mapping.physical() != description.registers()
            || !mapping.is_aligned(Alignment::new(4096).expect("APLIC page alignment"))
        {
            return Err(Failure::Scope);
        }
        let sources = Sources::admit(storage, description.sources())?;
        let (shared, tail) = mapping
            .reborrow()
            .split(ByteLength::new(direct::BASE as u64))
            .map_err(|_| Failure::Range)?;
        let length = ByteLength::new(direct::BYTES as u64);
        let idc = if tail.physical().length() == length {
            tail
        } else {
            tail.split(length).map_err(|_| Failure::Range)?.0
        };
        let mut context = Context::admit(
            description.registers(),
            destination,
            Words::new(idc, barrier),
            local,
        )?;
        let mut domain = Self {
            description,
            registers: Registers(Words::new(shared, barrier)),
            sources,
            phase: Phase::Prepared,
        };
        if !domain.registers.confirms(DomainConfiguration::shut()) || !context.pristine() {
            return Err(Failure::Busy);
        }
        for source in 1..=description.sources() {
            if !SourceConfiguration::Inactive.confirms(domain.registers.source(source))
                || domain.registers.enabled(source)
                || domain.registers.pending(source)
            {
                return Err(Failure::Busy);
            }
        }
        Ok((domain, context))
    }

    pub fn state(&self) -> State {
        self.phase.state()
    }

    pub fn source(&self, source: u32) -> Result<Source, Failure> {
        self.sources.get(source)
    }

    /// Pair the exact original IDC with shared source control for one access.
    pub fn receiver<'access>(
        &'access mut self,
        context: &'access mut Context<'resources>,
    ) -> Result<Receiver<'access, 'description, 'resources>, Failure> {
        self.check(context)?;
        Ok(Receiver::new(self, context))
    }

    pub(super) fn check(&self, context: &Context<'_>) -> Result<(), Failure> {
        if context.domain() != self.description.registers() {
            return Err(Failure::Scope);
        }
        context.check()
    }

    fn quiet(&self, context: &Context<'_>) -> Result<(), Failure> {
        self.check(context)?;
        context.quiet()
    }

    pub(super) fn unconfirmed(&mut self, context: &mut Context<'_>, effect: Effect) -> Failure {
        self.phase.hold(effect);
        // Shutdown has already issued the local disable. Its retries only
        // observe that gate and never restore reception.
        if !matches!(self.phase, Phase::Shutting(_)) {
            context.set_enabled(false);
        }
        Failure::Unconfirmed
    }

    /// Configure a device source to deliver through this original IDC.
    ///
    /// # Safety
    /// The exact device source has stopped, its previous effects are settled,
    /// and this is its sole programming owner. No pending input is discarded.
    pub unsafe fn configure(
        &mut self,
        context: &mut Context<'_>,
        route: Route<'description>,
    ) -> Result<(), Failure> {
        self.quiet(context)?;
        if !matches!(self.phase, Phase::Prepared | Phase::Open) {
            return Err(Failure::Busy);
        }
        if route.domain() != self.description.source() {
            return Err(Failure::Scope);
        }
        let source = route.id();
        if self.source(source)? != Source::Vacant
            || self.registers.enabled(source)
            || self.registers.pending(source)
        {
            return Err(Failure::Busy);
        }
        let mode = route.mode();
        let target = Target::new(context.destination().index()).ok_or(Failure::Range)?;
        let configuration = SourceConfiguration::Active(mode);
        self.sources.set(source, Source::Configuring(mode));
        self.registers.set_source(source, configuration);
        self.registers.set_target(source, target.bits());
        if !configuration.confirms(self.registers.source(source))
            || !target.confirms(self.registers.target(source))
        {
            return Err(self.unconfirmed(context, Effect::Configure(source)));
        }
        self.sources.set(source, Source::Masked(mode));
        Ok(())
    }

    /// Enable the prepared source without dropping pending device effects.
    pub fn enable(&mut self, context: &mut Context<'_>, source: u32) -> Result<(), Failure> {
        self.quiet(context)?;
        if self.phase != Phase::Open {
            return Err(Failure::Busy);
        }
        context.has_round()?;
        let Source::Masked(mode) = self.source(source)? else {
            return Err(Failure::Busy);
        };
        self.sources.set(source, Source::Enabling(mode));
        self.registers.set_enabled(source, true);
        if !self.registers.enabled(source) {
            return Err(self.unconfirmed(context, Effect::Enable(source)));
        }
        self.sources.set(source, Source::Enabled(mode));
        Ok(())
    }

    /// Mask future deliveries on the original source without discarding a
    /// pending input. The operator can resume the same binding to drain it.
    pub fn mask_source(&mut self, context: &mut Context<'_>, source: u32) -> Result<(), Failure> {
        self.quiet(context)?;
        match (self.phase, self.source(source)?) {
            (Phase::Open, Source::Enabled(mode)) => self.mask(context, source, mode),
            (Phase::Open | Phase::Prepared, Source::Masked(_)) => Ok(()),
            (Phase::Uncertain(Effect::Mask(original)), Source::Masking(_))
                if original == source =>
            {
                self.confirm_mask(context, source)
            }
            _ => Err(Failure::Busy),
        }
    }

    /// Retire one source while its original IDC remains available to the
    /// other sources. A pending event retains the original configuration.
    ///
    /// # Safety
    /// The caller owns the bound device, has stopped new effects from its
    /// original use, and has excluded earlier effects still in transit to
    /// this controller. Preserve that exclusion and any outstanding software
    /// association until retirement succeeds. An already recorded claim or
    /// pending input still needs its own original delivery path.
    pub unsafe fn retire_source(
        &mut self,
        context: &mut Context<'_>,
        source: u32,
    ) -> Result<(), Failure> {
        self.quiet(context)?;
        if !matches!(self.phase, Phase::Prepared | Phase::Open) {
            return Err(Failure::Busy);
        }
        match self.source(source)? {
            Source::Masked(mode) if self.source_quiet(source, mode) => self.retire(source, mode),
            Source::Retiring(_) => self.confirm_retirement(source),
            _ => Err(Failure::Busy),
        }
    }

    fn retire(&mut self, source: u32, mode: Mode) -> Result<(), Failure> {
        self.sources.set(source, Source::Retiring(mode));
        self.registers
            .set_source(source, SourceConfiguration::Inactive);
        self.confirm_retirement(source)
    }

    fn confirm_retirement(&mut self, source: u32) -> Result<(), Failure> {
        if !SourceConfiguration::Inactive.confirms(self.registers.source(source)) {
            if matches!(self.phase, Phase::Shutting(_)) {
                self.phase.hold(Effect::Retire(source));
            }
            return Err(Failure::Unconfirmed);
        }
        self.sources.set(source, Source::Vacant);
        Ok(())
    }

    fn source_quiet(&mut self, source: u32, mode: Mode) -> bool {
        !self.registers.enabled(source)
            && !self.registers.pending(source)
            && (!matches!(mode, Mode::LevelHigh | Mode::LevelLow) || !self.registers.input(source))
    }

    /// Keep the original mode even if masking is unconfirmed.
    pub(super) fn mask(
        &mut self,
        context: &mut Context<'_>,
        source: u32,
        mode: Mode,
    ) -> Result<(), Failure> {
        self.sources.set(source, Source::Masking(mode));
        self.registers.set_enabled(source, false);
        if self.registers.enabled(source) {
            return Err(self.unconfirmed(context, Effect::Mask(source)));
        }
        self.sources.set(source, Source::Masked(mode));
        Ok(())
    }

    /// Reconcile the original source mask from native enable readback.
    pub(super) fn confirm_mask(
        &mut self,
        context: &mut Context<'_>,
        source: u32,
    ) -> Result<(), Failure> {
        self.check(context)?;
        let next = self.phase.after_mask(source)?;
        let Source::Masking(mode) = self.source(source)? else {
            return Err(Failure::Busy);
        };
        if self.registers.enabled(source) {
            return Err(Failure::Unconfirmed);
        }
        // Undo only the local safety hold imposed while the mask was unknown.
        if next == Phase::Open && !context.enabled() {
            context.set_enabled(true);
            if !context.enabled() {
                return Err(Failure::Unconfirmed);
            }
        }
        self.sources.set(source, Source::Masked(mode));
        self.phase = next;
        Ok(())
    }

    /// # Safety
    /// Before enabling global SIE, install a trusted reception path with
    /// capacity for the original exclusive claim slot.
    pub unsafe fn open(&mut self, context: &mut Context<'_>) -> Result<(), Failure> {
        self.quiet(context)?;
        if self.phase != Phase::Prepared {
            return Err(Failure::Busy);
        }
        self.phase = Phase::Opening;
        context.open();
        let configuration = DomainConfiguration::open();
        self.registers.configure(configuration);
        if !self.registers.confirms(configuration)
            || !context.delivery(true)
            || context.threshold() != 0
        {
            return Err(self.unconfirmed(context, Effect::Opening));
        }
        context.set_enabled(true);
        if !context.enabled() {
            return Err(self.unconfirmed(context, Effect::Opening));
        }
        self.phase = Phase::Open;
        Ok(())
    }

    /// Observe the source associated with an exact outstanding IDC claim.
    /// Direct delivery has no Complete write. Preserve later edge pending.
    pub(super) fn settle_source(
        &mut self,
        context: &mut Context<'_>,
        source: u32,
    ) -> Result<(), Failure> {
        let Source::Masked(mode) = self.source(source)? else {
            return Err(Failure::Busy);
        };
        if self.registers.enabled(source) {
            self.sources.set(source, Source::Masking(mode));
            return Err(self.unconfirmed(context, Effect::Mask(source)));
        }
        if matches!(mode, Mode::LevelHigh | Mode::LevelLow)
            && (self.registers.input(source) || self.registers.pending(source))
        {
            return Err(Failure::Busy);
        }
        Ok(())
    }

    /// # Safety
    /// All original devices have stopped their old events and the caller
    /// excludes hardware effects that could still reach this domain or IDC.
    /// Retain that exclusion, the original context and source storage on
    /// failure. Retry shutdown on this same pair to observe a pending write.
    pub unsafe fn shut(&mut self, context: &mut Context<'_>) -> Result<(), Failure> {
        self.quiet(context)?;
        match self.phase {
            Phase::Shut => return Ok(()),
            Phase::Prepared | Phase::Open => {
                self.phase = Phase::Shutting(None);
                context.set_enabled(false);
                self.registers.configure(DomainConfiguration::shut());
                context.shut();
            }
            Phase::Shutting(_) => {}
            _ => return Err(Failure::Busy),
        }
        self.confirm_shutdown(context)?;

        // Mask every source before pending evidence can suspend retirement.
        for source in 1..=self.description.sources() {
            if let Source::Enabled(mode) = self.source(source)? {
                self.mask(context, source, mode)?;
            }
        }
        for source in 1..=self.description.sources() {
            match self.source(source)? {
                Source::Masked(mode) => {
                    if self.registers.enabled(source) {
                        self.sources.set(source, Source::Masking(mode));
                        return Err(self.unconfirmed(context, Effect::Mask(source)));
                    }
                    if self.registers.pending(source)
                        || (matches!(mode, Mode::LevelHigh | Mode::LevelLow)
                            && self.registers.input(source))
                    {
                        return Err(Failure::Busy);
                    }
                }
                // An earlier individual retirement may still own its write.
                Source::Retiring(_) => self.confirm_retirement(source)?,
                Source::Vacant => {}
                _ => return Err(Failure::Busy),
            }
        }
        for source in 1..=self.description.sources() {
            if let Source::Masked(mode) = self.source(source)? {
                self.retire(source, mode)?;
            }
        }
        self.phase = Phase::Shut;
        Ok(())
    }

    // Delivery must stay disabled across every retry. A source operation
    // already issued before a failed recheck still belongs to this domain.
    fn confirm_shutdown(&mut self, context: &mut Context<'_>) -> Result<(), Failure> {
        if context.enabled()
            || !self.registers.confirms(DomainConfiguration::shut())
            || !context.delivery(false)
        {
            self.phase.hold(Effect::ShutDelivery);
            return Err(Failure::Unconfirmed);
        }
        match self.phase {
            Phase::Shutting(None | Some(Effect::ShutDelivery)) => {}
            Phase::Shutting(Some(Effect::Mask(source))) => {
                return self.confirm_mask(context, source);
            }
            Phase::Shutting(Some(Effect::Retire(source))) => self.confirm_retirement(source)?,
            _ => return Err(Failure::Busy),
        }
        self.phase = Phase::Shutting(None);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../../tests/interrupt/aplic/domain.rs"]
mod tests;
