//! One generation namespace and one pair of endpoint links per retained view.
use super::{Error, MappingId, Projection, ProjectionId};
use crate::{
    basis::{
        nest::{ContextId, NestId, State},
        pend::{Registration, UseTarget},
    },
    metal::identity::treaty::{Entry, GenerationTable, Key, ReserveError},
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

type Bank = GenerationTable<'static, (), ViewRecord>;

pub(in crate::basis::nest) struct Views {
    records: Bank,
}

impl Views {
    pub(in crate::basis::nest) fn new<const N: usize>(
        storage: &'static mut ProjectionStorage<N>,
    ) -> Result<Self, Error> {
        Ok(Self {
            records: GenerationTable::new((), &mut storage.0).map_err(|_| Error::Capacity)?,
        })
    }

    pub(super) fn prepare(&self) -> Result<Key<()>, Error> {
        self.records.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })
    }

    fn by_key(&self, key: Key<()>) -> Option<&ViewRecord> {
        self.records.get(key)
    }
    pub(super) fn original(&self, id: ProjectionId) -> Result<&ViewRecord, Error> {
        self.by_key(id.position)
            .filter(|r| r.id == id)
            .ok_or(Error::Gone)
    }
    pub(super) fn original_mut(&mut self, id: ProjectionId) -> Result<&mut ViewRecord, Error> {
        self.records
            .get_mut(id.position)
            .filter(|r| r.id == id)
            .ok_or(Error::Gone)
    }
    fn publish(&mut self, record: ViewRecord) {
        let key = record.id.position;
        let bank = &mut self.records;
        let position = bank.reserve().expect("preflighted view");
        assert_eq!(key, position.key());
        assert!(bank.publish(position, record).is_ok());
    }
    fn reclaim(&mut self, id: ProjectionId) {
        let key = id.position;
        let bank = &mut self.records;
        bank.detach(key).expect("original settled view");
        let (duty, _) = bank.reclaim(key).expect("detached view");
        bank.release(duty).expect("original position");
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
        let previous = mapping.first_view;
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
