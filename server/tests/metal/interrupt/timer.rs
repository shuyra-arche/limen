//! The same consumer of a confirmed native timer on both hardware profiles.

use core::{fmt::Debug, time::Duration};
use metal::{
    chrono::treaty::Clock,
    interrupt::treaty::{AbsoluteTimer, TimerEffect},
};

pub fn arm<T: AbsoluteTimer>(clock: &Clock, timer: &mut T, delay: Duration)
where
    T::Failure: Debug,
{
    let start = clock.sample().unwrap();
    let target = start.after(delay).unwrap();
    timer.arm_at(target).unwrap();
    assert!(timer.pending_effect().unwrap().is_none());
    assert!(timer.confirm_effect().is_err());
    if timer.due().unwrap() {
        // The guest can be descheduled between programming and readback.
        assert!(clock.sample().unwrap().elapsed_since(start).unwrap() >= delay);
    }
}

#[cfg(target_arch = "aarch64")]
pub fn confirm_due<T: AbsoluteTimer>(timer: &T)
where
    T::Failure: Debug,
{
    assert!(timer.due().unwrap());
}

pub fn advance<T: AbsoluteTimer>(clock: &Clock, timer: &mut T, early: Duration, expired: T::Failure)
where
    T::Failure: Debug + PartialEq,
{
    let confirmed = |timer: &T| {
        assert!(timer.pending_effect().unwrap().is_none());
        clock
            .count_for(timer.confirmed_deadline().unwrap().unwrap())
            .unwrap()
    };
    assert!(!early.is_zero());
    let original = confirmed(timer);
    let later = clock
        .sample()
        .unwrap()
        .after(Duration::from_secs(30))
        .unwrap();
    assert!(timer.advance_deadline(later).is_err());
    assert!(!timer.due().unwrap());
    assert_eq!(confirmed(timer), original);

    // A past request cannot displace or start changing the live comparator.
    assert_eq!(
        timer.advance_deadline(clock.deadline(0)).unwrap_err(),
        expired
    );
    assert_eq!(confirmed(timer), original);

    // Sample after the negative checks. A guest can lose the entire short
    // interval before programming. Each proven expiry advances the clock.
    // The original comparator bounds all attempts.
    loop {
        let target = clock.sample().unwrap().after(early).unwrap();
        let count = clock.count_for(target).unwrap();
        assert!(count < original);
        match timer.advance_deadline(target) {
            Ok(()) => {
                assert_eq!(confirmed(timer), count);
                return;
            }
            Err(error) => {
                assert_eq!(error, expired);
                assert!(clock.sample().unwrap().count() >= count);
                assert_eq!(confirmed(timer), original);
            }
        }
    }
}

/// # Safety
/// The target scenario has taken responsibility for the original notification.
pub unsafe fn stop<T: AbsoluteTimer>(timer: &mut T) -> Result<(), T::Failure>
where
    T::Failure: Debug,
{
    let result = if timer.pending_effect()? == Some(TimerEffect::Clearing) {
        timer.confirm_effect()
    } else {
        unsafe { timer.stop_due() }
    };
    if result.is_ok() {
        assert!(timer.pending_effect()?.is_none());
        assert!(timer.confirm_effect().is_err());
    }
    result
}
