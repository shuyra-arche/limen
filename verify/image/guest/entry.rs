//! The standard guest image boundary. Behavior determines the harness.
#[macro_export]
macro_rules! entry {
    (
        platform: $platform:expr,
        $(prepare: $prepare:expr,)?
        major: ($stack:expr, $nodes:expr),
        server: $machine:ty,
    ) => {
        $crate::entry! {
            @emit [
                platform: $platform,
                $(prepare: $prepare,)?
                major: ($stack, $nodes),
                server: $machine,
            ] []
            $crate::Purpose::Test, $crate::scenario, ()
        }
    };
    (
        platform: $platform:expr,
        $(prepare: $prepare:expr,)?
        $(major: ($stack:expr, $nodes:expr),)?
        $(before: $before:expr,)?
        test: collected $(=> $after:expr)?,
    ) => {
        $crate::entry! {
            @test [
                platform: $platform,
                $(prepare: $prepare,)?
                $(major: ($stack, $nodes),)?
                $(before: $before,)?
            ]
            collected $(=> $after)?;
        }
    };
    (
        platform: $platform:expr,
        $(prepare: $prepare:expr,)?
        $(major: ($stack:expr, $nodes:expr),)?
        $(riscv_providers: $providers:tt,)?
        test: $test:expr,
    ) => {
        $crate::entry! {
            @test [
                platform: $platform,
                $(prepare: $prepare,)?
                $(major: ($stack, $nodes),)?
                $(riscv_providers: $providers,)?
            ]
            $test;
        }
    };
    (
        platform: $platform:expr,
        $(prepare: $prepare:expr,)?
        $(major: ($stack:expr, $nodes:expr),)?
        bench: $bench:expr,
    ) => {
        $crate::entry! {
            @emit [
                platform: $platform,
                $(prepare: $prepare,)?
                $(major: ($stack, $nodes),)?
            ]
            []
            $crate::Purpose::Bench, $crate::scenario, $bench
        }
    };
    (
        @test [$($setup:tt)*]
        collected $(=> $after:expr)?; $($item:item)*
    ) => {
        $crate::entry! {
            @emit [$($setup)*] [$($item)*]
            $crate::Purpose::Test, $crate::run, $crate::entry!(@callback $($after)?)
        }
    };
    (
        @test [$($setup:tt)*]
        $test:expr; $($item:item)*
    ) => {
        $crate::entry! {
            @emit [$($setup)*] [$($item)*]
            $crate::Purpose::Test, $crate::scenario, $test
        }
    };
    (@callback) => { |_: $crate::Boot<'_>| {} };
    (@callback $callback:expr) => { $callback };
    (
        @emit [
            platform: $platform:expr,
            $(prepare: $prepare:expr,)?
            $(major: ($stack:expr, $nodes:expr),)?
            $(before: $before:expr,)?
            $(server: $machine:ty,)?
            $(riscv_providers: $providers:tt,)?
        ]
        [$($item:item)*]
        $purpose:expr, $harness:path, $operation:expr
    ) => {
        // Each Cargo target declares its own behavior and collected cases.
        $($item)*
        $crate::declare!($platform, $purpose);

        #[cfg(limen_handoff = "sbi")]
        $crate::entry!(@major $($stack, $nodes)? $(; $providers)?);

        #[cfg(limen_handoff = "uefi")]
        $crate::bind_machine!();

        #[cfg(limen_handoff = "uefi")]
        #[uefi::entry]
        fn main() -> uefi::Status {
            $crate::entry!(@load [$($stack, $nodes)?] $($prepare)?)
        }

        fn harness(cases: &[&dyn Fn()]) {
            $harness(cases);
        }

        fn receive(admission: metal::boot::treaty::Admission<'_>) -> ! {
            $crate::entry!(@receive admission, [$($machine)?], [$($before)?], $operation)
        }

        #[panic_handler]
        fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
            $crate::reject(info)
        }
    };
    (@receive $admission:ident, [$machine:ty], [], $unused:expr) => {{
        collected();
        limen_server::entry::boot::major::<$machine,_>($admission, <$machine>::enter)
    }};
    (@receive $admission:ident, [], [$($before:expr)?], $operation:expr) => {{
        let boot = $crate::Boot::from_major($admission);
        $(($before)(&boot);)?
        collected();
        let operation: fn($crate::Boot<'_>) = $operation;
        operation(boot);
        $crate::finish()
    }};
    (@major $(; $providers:tt)?) => {
        $crate::entry!(@major 32 * 1024, 5 $(; $providers)?);
    };
    (@major $stack:expr, $nodes:expr $(; $providers:tt)?) => {
        $crate::entry!(@bind_riscv $($providers)?);
        $crate::rv64_sbi_entry!();
        $crate::limen_riscv_material!(
            stack: $stack,
            supply: limen_server::utils::sync::treaty::Supply<{$nodes}>,
            protection: $crate::ProcessorMasking,
            firmware: $crate::SbiTransport,
            receive: receive,
        );
    };
    (@bind_riscv) => {
        $crate::bind_machine!();
    };
    (@bind_riscv {$($providers:tt)*}) => {
        $crate::bind_machine!($($providers)*);
    };
    (@bind_riscv ($translation:ty, $lines:ty)) => {
        $crate::bind_machine!(translation: $translation, interrupt: $lines);
    };
    (@load [] $($prepare:expr)?) => {
        $crate::entry!(@load [64 * 1024, 5] $($prepare)?)
    };
    (@load [$stack:expr, $nodes:expr]) => {
        $crate::load_major!(|| Ok(()), $stack, $nodes, receive)
    };
    (@load [$stack:expr, $nodes:expr] $prepare:expr) => {
        $crate::load_major!($prepare, $stack, $nodes, receive)
    };
}
