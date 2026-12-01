//! One generation namespace and one pair of endpoint links per retained view.
use super::{Error, MappingId, Projection, ProjectionId};
use crate::{
    basis::{
        nest::{ContextId, Nest, NestId, State},
        pend::{Registration, UseTarget},
    },
    metal::identity::treaty::{Entry, GenerationTable, Key, ReserveError, Slot},
};

pub(super) struct ViewRecord {
    pub(super) id: ProjectionId,
    pub(super) projection: Projection,
    span: Option<Registration>,
    previous: Option<ProjectionId>,
    pub(super) next: Option<ProjectionId>,
    context_previous: Option<ProjectionId>,
    context_next: Option<ProjectionId>,
}

pub struct ProjectionStorage<const N: usize>(pub(super) [Entry<ViewRecord>; N]);
impl<const N: usize> ProjectionStorage<N> {
    pub const fn new() -> Self {
        Self([const { Entry::EMPTY }; N])
    }
}
impl<const N: usize> Default for ProjectionStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

type Bank = GenerationTable<'static, usize, ViewRecord>;

pub(in crate::basis::nest) struct Views {
    base: Bank,
    extension: Option<Bank>,
}

impl Views {
    pub(in crate::basis::nest) fn new<const N: usize>(
        storage: &'static mut ProjectionStorage<N>,
    ) -> Result<Self, Error> {
        Ok(Self {
            base: GenerationTable::new(0, &mut storage.0).map_err(|_| Error::Capacity)?,
            extension: None,
        })
    }

    fn bank_key(&self, key: Key<()>) -> Key<usize> {
        let index = key.slot().index();
        let extension = index >= self.base.capacity();
        let offset = if extension {
            index - self.base.capacity()
        } else {
            index
        };
        Key::new(
            extension as usize,
            Slot::new(offset).expect("original position"),
            key.generation(),
        )
    }
    fn bank(&self, scope: usize) -> Option<&Bank> {
        if scope == 0 {
            Some(&self.base)
        } else {
            self.extension.as_ref()
        }
    }
    fn bank_mut(&mut self, scope: usize) -> Option<&mut Bank> {
        if scope == 0 {
            Some(&mut self.base)
        } else {
            self.extension.as_mut()
        }
    }
    pub(super) fn prepare(&self) -> Result<Key<()>, Error> {
        let mut exhausted = true;
        for bank in [Some(&self.base), self.extension.as_ref()]
            .into_iter()
            .flatten()
        {
            match bank.next_key() {
                Ok(key) => {
                    let offset = if key.scope() == 0 {
                        0
                    } else {
                        self.base.capacity()
                    };
                    return Ok(Key::new(
                        (),
                        Slot::new(offset + key.slot().index()).ok_or(Error::Capacity)?,
                        key.generation(),
                    ));
                }
                Err(ReserveError::IdentityExhausted) => (),
                Err(_) => exhausted = false,
            }
        }
        Err(if exhausted {
            Error::Exhausted
        } else {
            Error::Capacity
        })
    }
    fn by_key(&self, key: Key<()>) -> Option<&ViewRecord> {
        let key = self.bank_key(key);
        self.bank(key.scope())?.get(key)
    }
    pub(super) fn original(&self, id: ProjectionId) -> Result<&ViewRecord, Error> {
        self.by_key(id.position)
            .filter(|r| r.id == id)
            .ok_or(Error::Gone)
    }
    pub(super) fn original_mut(&mut self, id: ProjectionId) -> Result<&mut ViewRecord, Error> {
        let key = self.bank_key(id.position);
        self.bank_mut(key.scope())
            .and_then(|bank| bank.get_mut(key))
            .filter(|r| r.id == id)
            .ok_or(Error::Gone)
    }
    fn publish(&mut self, record: ViewRecord) {
        let key = self.bank_key(record.id.position);
        let bank = self.bank_mut(key.scope()).expect("funded view");
        let position = bank.reserve().expect("preflighted view");
        assert_eq!(key, position.key());
        assert!(bank.publish(position, record).is_ok());
    }
    fn reclaim(&mut self, id: ProjectionId) {
        let key = self.bank_key(id.position);
        let bank = self.bank_mut(key.scope()).expect("retained view");
        bank.detach(key).expect("original settled view");
        let (duty, _) = bank.reclaim(key).expect("detached view");
        bank.release(duty).expect("original position");
    }
}

impl Nest {
    pub fn track_projections<const N: usize>(
        &mut self,
        storage: &'static mut ProjectionStorage<N>,
    ) -> Result<(), Error> {
        if N == 0 {
            return Err(Error::Capacity);
        }
        let state = self.state.get_mut();
        if state.generation.is_some() || state.views.extension.is_some() {
            return Err(Error::State);
        }
        if state
            .views
            .base
            .capacity()
            .checked_add(N - 1)
            .and_then(Slot::new)
            .is_none()
        {
            return Err(Error::Capacity);
        }
        state.views.extension =
            Some(GenerationTable::new(1, &mut storage.0).map_err(|_| Error::Capacity)?);
        Ok(())
    }
}

impl State {
    pub(super) fn projection_grants(
        &mut self,
        id: ProjectionId,
    ) -> Result<[Option<Registration>; 2], Error> {
        let record = self.views.original(id)?;
        Ok([record.projection.authorization, record.span])
    }
    pub(in crate::basis::nest) fn projection_target(
        &self,
        nest: NestId,
        target: UseTarget,
    ) -> Option<ProjectionId> {
        let key = nest.use_identity::<ProjectionId>(target)?;
        let id = self
            .views
            .by_key(Key::new((), key.slot(), key.generation()))?
            .id;
        (id.mapping().nest() == nest).then_some(id)
    }
    pub(in crate::basis::nest) fn at_endpoints(
        &mut self,
        mapping: MappingId,
        context: ContextId,
    ) -> Result<Option<ProjectionId>, Error> {
        let mut cursor = self.mappings.original(mapping)?.first_view;
        while let Some(id) = cursor {
            if id.context() == context {
                return Ok(Some(id));
            }
            cursor = self.views.original(id)?.next;
        }
        Ok(None)
    }
    pub(super) fn publish_view(
        &mut self,
        id: ProjectionId,
        projection: Projection,
        span: Option<Registration>,
    ) {
        let mapping = self
            .mappings
            .original(id.mapping())
            .expect("retained address");
        // Preserve historical enumeration order for the first view of a Mapping.
        let previous = mapping
            .first_view
            .filter(|head| *head == mapping.id.projection());
        let next = if let Some(previous) = previous {
            self.views.original(previous).expect("original head").next
        } else {
            mapping.first_view
        };
        if previous.is_none() {
            mapping.first_view = Some(id);
        }
        mapping.not_removing += 1;
        mapping.retained += 1;
        let context_next = self.context_head(id.context()).replace(id);
        *self.view_count(id.context()).expect("original Context") += 1;
        self.views.publish(ViewRecord {
            id,
            projection,
            span,
            previous,
            next,
            context_previous: None,
            context_next,
        });
        if let Some(previous) = previous {
            self.views.original_mut(previous).expect("predecessor").next = Some(id);
        }
        if let Some(next) = next {
            self.views.original_mut(next).expect("successor").previous = Some(id);
        }
        if let Some(next) = context_next {
            self.views
                .original_mut(next)
                .expect("Context successor")
                .context_previous = Some(id);
        }
    }
    pub(super) fn unlink_view(&mut self, id: ProjectionId) {
        let record = self.views.original(id).expect("settled view");
        let (previous, next, context_previous, context_next) = (
            record.previous,
            record.next,
            record.context_previous,
            record.context_next,
        );
        let mapping = self
            .mappings
            .original(id.mapping())
            .expect("retained address");
        mapping.retained -= 1;
        if mapping.first_view == Some(id) {
            mapping.first_view = next;
        }
        if let Some(previous) = previous {
            self.views.original_mut(previous).expect("predecessor").next = next;
        }
        if let Some(next) = next {
            self.views.original_mut(next).expect("successor").previous = previous;
        }
        if let Some(previous) = context_previous {
            self.views
                .original_mut(previous)
                .expect("Context predecessor")
                .context_next = context_next;
        }
        if let Some(next) = context_next {
            self.views
                .original_mut(next)
                .expect("Context successor")
                .context_previous = context_previous;
        }
        let head = self.context_head(id.context());
        if *head == Some(id) {
            *head = context_next;
        }
        *self.view_count(id.context()).expect("original Context") -= 1;
        self.views.reclaim(id);
    }
    pub(in crate::basis::nest) fn next_context_view(
        &self,
        id: ProjectionId,
    ) -> Result<Option<ProjectionId>, Error> {
        Ok(self.views.original(id)?.context_next)
    }
}
