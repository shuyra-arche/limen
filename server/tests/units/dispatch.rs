use super::{Progress, SettlementError as Error, progress};
use crate::basis::{cage, mapping, pend, unit};
use metal::memory::mmu::treaty::SwitchError;

struct Owner<'a> {
    id: u8,
    steps: usize,
    next: Option<&'a mut Owner<'a>>,
}

#[test]
fn busy_and_waiting_leave_the_same_position_linked_and_allow_a_peer_to_finish() {
    let mut peer = Owner {
        id: 9,
        steps: 0,
        next: None,
    };
    let mut first = Owner {
        id: 7,
        steps: 0,
        next: Some(&mut peer),
    };
    let expected = &raw const first;
    let mut head = Some(&mut first);
    let mut completed = [0; 2];
    let mut count = 0;
    for pass in 0..5 {
        assert!(core::ptr::eq(head.as_deref().unwrap(), expected));
        assert_eq!(head.as_deref().unwrap().steps, pass);
        super::visit(
            &mut head,
            |owner| &mut owner.next,
            |owner| {
                owner.steps += 1;
                progress(match (owner.id, owner.steps) {
                    (7, 1) => Err(Error::Nest(mapping::Error::Busy)),
                    (7, 2) => Err(Error::Cage(cage::Error::Pending)),
                    (7, 3) => Err(Error::Ending(super::ending::Error::Busy)),
                    (7, 4) => Ok(None),
                    _ => Ok(Some(owner.id)),
                })
            },
            |owner, id| {
                assert!(owner.next.is_none());
                assert_eq!(owner.id, id);
                completed[count] = id;
                count += 1;
            },
        )
        .unwrap();
        assert_eq!(completed[0], 9);
    }
    assert!(head.is_none());
    assert_eq!(completed, [9, 7]);
}

#[test]
fn unconfirmed_owner_stays_linked_and_prevents_the_next_visit() {
    let mut peer = Owner {
        id: 9,
        steps: 0,
        next: None,
    };
    let mut first = Owner {
        id: 7,
        steps: 0,
        next: Some(&mut peer),
    };
    let mut head = Some(&mut first);
    let result = super::visit(
        &mut head,
        |owner| &mut owner.next,
        |owner| {
            owner.steps += 1;
            progress::<()>(Err(Error::Nest(mapping::Error::Switch(
                SwitchError::Unconfirmed,
            ))))
        },
        |_, _| panic!("unconfirmed return"),
    );
    assert!(matches!(
        result,
        Err(Error::Nest(mapping::Error::Switch(
            SwitchError::Unconfirmed
        )))
    ));
    let owner = head.unwrap();
    assert_eq!(owner.steps, 1);
    assert_eq!(owner.next.as_deref().unwrap().steps, 0);
}

#[test]
fn outstanding_inspection_or_grant_is_waiting_but_a_switch_is_never_schedulable() {
    for error in [
        Error::Unit(unit::Error::Inspected),
        Error::Pend(pend::Error::References),
    ] {
        assert!(matches!(progress::<()>(Err(error)), Progress::Waiting));
    }
    for fault in [
        SwitchError::Unconfirmed,
        SwitchError::Scope,
        SwitchError::Current,
        SwitchError::Context,
    ] {
        assert!(matches!(
            progress::<()>(Err(Error::Nest(mapping::Error::Switch(fault)))),
            Progress::Rejected(_)
        ));
    }
}
