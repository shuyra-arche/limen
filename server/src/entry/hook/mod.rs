//! Trusted entry for captured calls, faults and same-level interrupts.
mod call;

/// Bind a trusted User image to the public routing ABI before founding it.
pub fn user(
    image: metal::processor::treaty::user::Image,
) -> crate::cross::continuation::UserProgram {
    crate::cross::continuation::UserProgram {
        image,
        initial: None,
        route: Some(call::routed),
    }
}

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
mod binding;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub use binding::Binding;
