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
        $(riscv_providers: ($translation:ty, $lines:ty),)?
        test: $test:expr,
    ) => {
        $crate::entry! {
            @test [
                platform: $platform,
                $(prepare: $prepare,)?
                $(major: ($stack, $nodes),)?
                $(riscv_providers: ($translation, $lines),)?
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
            $(riscv_providers: ($translation:ty, $lines:ty),)?
        ]
        [$($item:item)*]
        $purpose:expr, $harness:path, $operation:expr
    ) => {
        // Each Cargo target declares its own behavior and collected cases.
        $($item)*
        $crate::declare!($platform, $purpose);

        #[cfg(limen_handoff = "sbi")]
        $crate::entry!(@major $($stack, $nodes)? $(; $translation, $lines)?);

        #[cfg(limen_handoff = "uefi")]
        $crate::limen_processor_registers!($crate::ProcessorRegisters);
        #[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
        metal::processor::assembly::limen_arm_startup!($crate::El1Startup);
        #[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
        metal::processor::assembly::limen_arm_terminal!($crate::El1Terminal);
        #[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
        metal::processor::assembly::limen_arm_execution!($crate::El1Execution);
        #[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
        metal::processor::assembly::limen_x86_startup!($crate::LongModeStartup);
        #[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
        metal::processor::assembly::limen_x86_terminal!($crate::LongModeTerminal);
        #[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
        metal::processor::assembly::limen_x86_execution!($crate::LongModeExecution);
        #[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
        metal::memory::mmu::assembly::limen_x86_translation!($crate::MmuRegisters);
        #[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
        metal::memory::access::assembly::limen_instruction_publication!($crate::ImagePublication);
        #[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
        $crate::limen_xapic_registers!($crate::XapicRegisters);
        #[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
        metal::memory::access::assembly::limen_cache_publication!($crate::CacheMaintenance);
        #[cfg(limen_handoff = "uefi")]
        metal::memory::access::assembly::limen_device_barrier!($crate::DeviceBarrier);
        #[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
        metal::memory::mmu::assembly::limen_arm_translation!($crate::MmuRegisters);
        #[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
        $crate::limen_gic_cpu_registers!($crate::GicCpuRegisters);
        #[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
        $crate::limen_virtual_comparator!($crate::VirtualComparator);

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
    (@major $(; $translation:ty, $lines:ty)?) => {
        $crate::entry!(@major 32 * 1024, 5 $(; $translation, $lines)?);
    };
    (@major $stack:expr, $nodes:expr) => {
        $crate::entry!(@major $stack, $nodes; $crate::MmuRegisters, $crate::SupervisorRegisters);
    };
    (@major $stack:expr, $nodes:expr; $translation:ty, $lines:ty) => {
        $crate::rv64_sbi_entry!();
        metal::processor::assembly::limen_riscv_execution!($crate::SupervisorExecution);
        metal::interrupt::assembly::limen_supervisor_interrupts!($lines);
        metal::memory::access::assembly::limen_instruction_publication!($crate::ImagePublication);
        metal::memory::access::assembly::limen_device_barrier!($crate::DeviceBarrier);
        $crate::limen_riscv_major!(
            stack: $stack,
            supply: limen_server::utils::sync::treaty::Supply<{$nodes}>,
            protection: $crate::ProcessorMasking,
            firmware: $crate::SbiTransport,
            registers: $crate::ProcessorRegisters,
            mmu: $translation,
            startup: $crate::SupervisorStartup,
            terminal: $crate::SupervisorTerminal,
            receive: receive,
        );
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
