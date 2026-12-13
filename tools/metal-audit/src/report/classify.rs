use super::{Record, Result};

pub(super) fn memory_family(row: &Record<'_>) -> &'static str {
    let p = row.file;
    if p.starts_with("metal/src/boot/") {
        return "boot";
    }
    if p.starts_with("metal/src/description/") {
        return if p.contains("/acpi") {
            "acpi"
        } else if p.contains("/devicetree") {
            "dtb"
        } else {
            "description-nav"
        };
    }
    if p.starts_with("metal/src/firmware/") {
        return if p.contains("/sbi") {
            "sbi"
        } else if p.contains("/psci") {
            "psci"
        } else if p.contains("/uefi/") {
            "uefi"
        } else if p.ends_with("/treaty/map.rs") {
            "firmware-map"
        } else {
            "firmware-nav"
        };
    }
    if p.ends_with("/access/treaty/ram.rs") {
        return "ram";
    }
    if ends(p, &["/access/treaty/register.rs", "/memory/register.rs"]) {
        return "register";
    }
    if p.ends_with("/memory/cache.rs") {
        return "publication";
    }
    if p.ends_with("/access/assembly.rs") {
        return "access-assembly";
    }
    if p.ends_with("/memory/command.rs") {
        return "command";
    }
    if p.ends_with("/mmu/assembly.rs") {
        return "mmu-assembly";
    }
    if ends(
        p,
        &[
            "/mmu/arm.rs",
            "/mmu/riscv64.rs",
            "/mmu/x86_64.rs",
            "/mmu/native.rs",
        ],
    ) {
        return "mmu-native";
    }
    if ends(p, &["/mmu/format.rs", "/mmu/treaty/material.rs"]) {
        return "mmu-format";
    }
    if p.ends_with("/mmu/descriptor.rs") {
        return "mmu-descriptor";
    }
    if p.ends_with("/mmu/device.rs") {
        return "mmu-device";
    }
    if p.ends_with("/mmu/binding.rs") {
        return "mmu-binding";
    }
    if p.contains("/mmu/external/") {
        return "mmu-external";
    }
    if p.contains("/mmu/internal/layout/") {
        return "mmu-layout";
    }
    if p.ends_with("/mmu/internal/control.rs") {
        return "mmu-internal-control";
    }
    if ends(p, &["/mmu/internal/encoding.rs", "/mmu/internal/format.rs"]) {
        return "mmu-internal-format";
    }
    if ["riscv64", "aarch64", "x86_64"]
        .iter()
        .any(|isa| p.contains(&format!("/mmu/internal/{isa}/")))
    {
        return "mmu-internal-isa";
    }
    if p.contains("/mmu/internal/") {
        return "mmu-internal-runtime";
    }
    if p.contains("/mmu/table/") {
        return "mmu-tree";
    }
    if p.contains("/mmu/sv/") {
        return "mmu-sv";
    }
    if p.contains("/mmu/treaty/") || p.ends_with("/mmu/mod.rs") {
        return "mmu-treaty";
    }
    "memory-nav"
}

pub(super) fn processor_family(row: &Record<'_>) -> Result<&'static str> {
    let p = row.file;
    if matches!(row.name, "PANIC_OFFSET" | "SECONDARY") {
        return Ok("P1");
    }
    if p.starts_with("metal/src/chrono/") {
        return Ok(if p == "metal/src/chrono/mod.rs" {
            "C1"
        } else if ends(p, &["timing.rs", "receipt.rs"]) {
            "C3"
        } else {
            "C2"
        });
    }
    if p.starts_with("metal/src/interrupt/") {
        return Ok(if p.contains("/assembly") {
            "I8"
        } else if p.contains("/reception/registers") {
            "I4"
        } else if p.contains("/reception/supervisor") {
            "I5"
        } else if p.contains("/reception/ipi/") {
            "I6"
        } else if ends(p, &["/reception/controller.rs", "/reception/timer.rs"]) {
            "I7"
        } else if p.ends_with("/claim.rs") {
            "I1"
        } else if ends(p, &["/route.rs", "/ipi.rs", "/reminder.rs"]) {
            "I2"
        } else if ends(p, &["/source.rs", "/stop.rs", "/absolute.rs", "/timer.rs"]) {
            "I3"
        } else {
            "N"
        });
    }
    if p.starts_with("metal/src/processor/") {
        if p.contains("/description/") || p == "metal/src/processor/mod.rs" {
            return Ok("P8");
        }
        if p.contains("/entry/") && !p.contains("/executor/") {
            return Ok("P1");
        }
        if p.contains("/assembly/")
            || p.contains("/adapter/binding.rs")
            || ends(p, &["/adapter/mod.rs", "/adapter/terminal.rs"])
        {
            return Ok("P3");
        }
        if p.contains("/execution/terminal/") {
            return Ok("P10");
        }
        if ends(p, &["/treaty/extension.rs", "/execution/extension.rs"]) {
            return Ok("P7");
        }
        if ends(p, &["/treaty/fault.rs", "/treaty/user.rs"]) {
            return Ok("P9");
        }
        if p.contains("/adapter/runtime/") || p.contains("/execution/runtime/") {
            return Ok("P6");
        }
        if p.contains("/execution/dispatcher/")
            || ends(
                p,
                &[
                    "/execution/continuation.rs",
                    "/execution/unavailable.rs",
                    "/treaty/execution.rs",
                    "/treaty/mod.rs",
                ],
            )
        {
            return Ok("P5");
        }
        if p.contains("/executor/") || ends(p, &["/local.rs", "/protection.rs", "/treaty/stack.rs"])
        {
            return Ok("P4");
        }
        if p.contains("/execution/") {
            return Ok("P2");
        }
    }
    Err(format!("unclassified source {p}"))
}

pub(super) fn memory_role(file: &str) -> &'static str {
    if file.contains("/benches/") {
        "bench"
    } else if file.contains("/tests/") || file.starts_with("tests/") {
        "test"
    } else if file.starts_with("verify/processor/") {
        "independent-guest"
    } else if file.starts_with("verify/") {
        "verification-image"
    } else if file.starts_with("server/src/") {
        "server"
    } else if file.starts_with("metal/platform/") {
        "platform"
    } else if file.starts_with("metal/src/") {
        "common-metal"
    } else if file.starts_with("metal/") {
        "backend"
    } else {
        "other"
    }
}

pub(super) fn processor_role(file: &str) -> &'static str {
    if file.starts_with("server/src/") {
        "Server"
    } else if file.starts_with("server/tests/") {
        "Server tests"
    } else if file.starts_with("server/benches/") {
        "Server benches"
    } else if file.starts_with("metal/platform/") {
        "Platform"
    } else if file.starts_with("metal/src/") {
        "Common Metal"
    } else if file.starts_with("metal/tests/") {
        "Metal tests"
    } else if file.starts_with("metal/") {
        if file.contains("/tests/") {
            "Backend tests"
        } else {
            "Backend"
        }
    } else if file.starts_with("verify/image/") {
        if file.contains("/benches/") {
            "Image benches"
        } else if file.contains("/tests/") {
            "Image tests"
        } else {
            "Image"
        }
    } else if file.starts_with("verify/processor/") {
        "Independent Guest"
    } else if file.starts_with("verify/") {
        "Verification infrastructure"
    } else {
        "Other repository caller"
    }
}

pub(super) fn core_role(file: &str) -> &'static str {
    if file.starts_with("server/src/") {
        "Server"
    } else if file.starts_with("metal/platform/src/") {
        "Platform"
    } else if ["metal/aarch64/src/", "metal/x86_64/src/", "metal/riscv64/"]
        .iter()
        .any(|prefix| file.starts_with(prefix))
        && !file.contains("/tests/")
    {
        "Backend"
    } else if file.contains("/benches/") {
        "Bench"
    } else if file.starts_with("verify/processor/") {
        "IndependentGuest"
    } else if file.starts_with("verify/image/") {
        "Image"
    } else if file.contains("/tests/") {
        "Test"
    } else if file.starts_with("metal/src/") {
        "MetalInternal"
    } else {
        "OtherSource"
    }
}

fn ends(file: &str, endings: &[&str]) -> bool {
    endings.iter().any(|ending| file.ends_with(ending))
}
