use super::confirm;
use crate::basis::mapping::Error::Switch;
use metal::memory::mmu::treaty::SwitchError::{Context, Current, Scope, Unconfirmed};

#[test]
fn acknowledgement_releases_the_original_result_once() {
    let mut calls = 0;
    let token = 17;
    let returned = confirm(&token, || {
        calls += 1;
        Ok(())
    })
    .unwrap();
    assert!(core::ptr::eq(returned, &token));
    assert_eq!(calls, 1);
}
#[test]
fn retry_retains_the_exact_occupation_and_does_not_rerun_entry() {
    let mut calls = 0;
    let mut position = 23;
    let expected = &raw mut position;
    let result = confirm(&mut position, || {
        calls += 1;
        if calls == 1 {
            Err(Switch(Unconfirmed))
        } else {
            Ok(())
        }
    })
    .unwrap();
    assert!(core::ptr::eq(result, expected));
    assert_eq!(calls, 2);
}
#[test]
fn refusal_or_unsettled_readback_never_returns_to_dispatch() {
    for fault in [Current, Context, Scope, Unconfirmed] {
        let mut calls = 0;
        let token = 29;
        let (held, error) = confirm(&token, || {
            calls += 1;
            Err(Switch(fault))
        })
        .unwrap_err();
        assert_eq!(calls, if fault == Unconfirmed { 2 } else { 1 });
        assert!(core::ptr::eq(held, &token));
        assert_eq!(error, Switch(fault));
    }
    let mut steps = [Unconfirmed, Scope].into_iter();
    assert_eq!(
        confirm((), || Err(Switch(steps.next().unwrap()))),
        Err(((), Switch(Scope)))
    );
}
