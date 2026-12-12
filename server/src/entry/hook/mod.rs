//! Trusted entry for captured calls, faults and same-level interrupts.
mod call;

/// Bind a trusted User image to the public routing ABI before founding it.
pub fn user(
    image: metal::processor::treaty::user::Image,
) -> crate::cross::continuation::UserProgram {
    crate::cross::continuation::UserProgram {
        image,
        #[cfg(limen_target)]
        initial: None,
        route: Some(call::routed),
    }
}

#[cfg(limen_target)]
mod binding;
#[cfg(limen_target)]
pub use binding::Binding;
