use kernel_verification::{platform, utilities};
use platform::{Declaration, Platform, Purpose};

fn declaration(platform: Platform) -> Declaration {
    Declaration::new(platform, Purpose::Test)
}

#[cfg(unix)]
#[test]
fn symbolizer_preserves_literal_return_addresses() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("kernel-symbolize-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir(&root).unwrap();
    let tool = root.join("addr2line");
    let serial = root.join("serial.log");
    std::fs::write(
        &tool,
        "#!/bin/sh\nprintf '%s\\n' \"$5\" >> \"$4.addresses\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(&serial, b"unrelated pc=0x50\nFAIL Limen boot trap: cause=0x2 pc=0x80200040 value=0x0 stack=0x80208000 status=0x100\n").unwrap();
    utilities::symbolize(&root.join("kernel.elf"), &serial, tool.to_str().unwrap()).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("kernel.elf.addresses")).unwrap(),
        "0x80200040\n"
    );
    assert!(utilities::symbolize(&root.join("kernel.elf"), &serial, "/bin/false").is_err());
    std::fs::remove_dir_all(root).unwrap();
}

mod execution;

#[test]
fn platform_record_is_bounded_and_rejects_unsupported_combinations() {
    use object::{Architecture, BinaryFormat};
    use platform::{Board, Firmware, Interrupt, Iommu, Machine, Platform, Serial, Setting};

    let original = Platform {
        board: Board::Virt,
        firmware: Firmware::OpenSbi,
        interrupt: Interrupt::Aplic,
        processors: 1,
        aclint: true,
        sstc: Setting::Off,
        floating: platform::Floating::Default,
        vector: platform::Vector::Default,
        iommu: Iommu::None,
        serial: Serial::Default,
        devices: [None; 4],
    };
    let bytes = declaration(original).encode();
    assert_eq!(Declaration::decode(&bytes), Some(declaration(original)));
    let benchmark = Declaration::new(original, Purpose::Bench);
    assert_eq!(Declaration::decode(&benchmark.encode()), Some(benchmark));
    assert_eq!(benchmark.platform, original);
    assert!(Declaration::decode(&bytes[..15]).is_none());
    for (index, value) in [
        (0, 0),
        (8, 3),
        (9, 0),
        (10, 0),
        (11, 0),
        (13, 2),
        (14, 3),
        (15, 5),
        (16, 3),
        (17, 0),
        (18, 0xff),
        (19, 2),
        (20, 2),
    ] {
        let mut invalid = bytes;
        invalid[index] = value;
        assert!(Declaration::decode(&invalid).is_none());
    }

    let machine = Machine::admit(Architecture::Riscv64, BinaryFormat::Elf, original).unwrap();
    assert_eq!(machine.board, "virt,aia=aplic,aclint=on");
    assert_eq!(machine.cpu.as_deref(), Some("rv64,sstc=false"));
    assert_eq!(machine.platform.processors, 1);
    for (vector, expected) in [
        (platform::Vector::V128, "rv64,sstc=false,v=true,vlen=128"),
        (platform::Vector::V256, "rv64,sstc=false,v=true,vlen=256"),
    ] {
        let vector_platform = Platform { vector, ..original };
        assert_eq!(
            Declaration::decode(&declaration(vector_platform).encode()),
            Some(declaration(vector_platform))
        );
        assert_eq!(
            Machine::admit(Architecture::Riscv64, BinaryFormat::Elf, vector_platform)
                .unwrap()
                .cpu
                .as_deref(),
            Some(expected)
        );
    }
    let single = Platform {
        floating: platform::Floating::Single,
        ..original
    };
    assert_eq!(
        Declaration::decode(&declaration(single).encode()),
        Some(declaration(single))
    );
    assert_eq!(
        Machine::admit(Architecture::Riscv64, BinaryFormat::Elf, single)
            .unwrap()
            .cpu
            .as_deref(),
        Some("rv64,sstc=false,d=false")
    );
    for invalid in [
        Platform {
            vector: platform::Vector::V128,
            ..single
        },
        Platform {
            processors: 0,
            ..original
        },
        Platform {
            processors: 65,
            ..original
        },
        Platform {
            firmware: Firmware::Aavmf,
            ..original
        },
        Platform {
            interrupt: Interrupt::GicV3,
            ..original
        },
        Platform {
            board: Board::Q35,
            ..original
        },
    ] {
        assert!(Machine::admit(Architecture::Riscv64, BinaryFormat::Elf, invalid).is_err());
    }
    assert!(Machine::admit(Architecture::Riscv64, BinaryFormat::Pe, original).is_err());
    assert!(Machine::admit(Architecture::X86_64, BinaryFormat::Elf, original).is_err());
}

#[test]
fn riscv64_cpu_options_preserve_parameters_and_rejections() {
    use object::{Architecture, BinaryFormat};
    use platform::{Board, Firmware, Floating, Interrupt, Iommu, Machine, Serial, Setting, Vector};

    let original = Platform {
        board: Board::Virt,
        firmware: Firmware::OpenSbi,
        interrupt: Interrupt::Plic,
        processors: 4,
        aclint: false,
        sstc: Setting::Default,
        floating: Floating::Default,
        vector: Vector::Default,
        iommu: Iommu::None,
        serial: Serial::Default,
        devices: [None; 4],
    };
    let settings = [Setting::Default, Setting::On, Setting::Off];
    for (floating, vector, expected) in [
        (
            Floating::Default,
            Vector::Default,
            ["rv64", "rv64,sstc=true", "rv64,sstc=false"],
        ),
        (
            Floating::Default,
            Vector::V128,
            [
                "rv64,v=true,vlen=128",
                "rv64,sstc=true,v=true,vlen=128",
                "rv64,sstc=false,v=true,vlen=128",
            ],
        ),
        (
            Floating::Default,
            Vector::V256,
            [
                "rv64,v=true,vlen=256",
                "rv64,sstc=true,v=true,vlen=256",
                "rv64,sstc=false,v=true,vlen=256",
            ],
        ),
        (
            Floating::Single,
            Vector::Default,
            [
                "rv64,d=false",
                "rv64,sstc=true,d=false",
                "rv64,sstc=false,d=false",
            ],
        ),
    ] {
        for (sstc, expected) in settings.into_iter().zip(expected) {
            let selected = Platform {
                sstc,
                floating,
                vector,
                ..original
            };
            let machine =
                Machine::admit(Architecture::Riscv64, BinaryFormat::Elf, selected).unwrap();
            assert_eq!(
                machine.cpu.as_deref(),
                Some(expected),
                "{sstc:?}, {floating:?}, {vector:?}",
            );
        }
    }
    for (floating, vector, expected) in [
        (Floating::Single, Vector::V128, "full V requires D"),
        (Floating::Single, Vector::V256, "full V requires D"),
        (Floating::Single, Vector::Avx, "full V requires D"),
        (Floating::Single, Vector::Sve128, "full V requires D"),
        (Floating::Single, Vector::Sme128, "full V requires D"),
        (
            Floating::Default,
            Vector::Avx,
            "unsupported vector profile for RV64",
        ),
        (
            Floating::Default,
            Vector::Sve128,
            "unsupported vector profile for RV64",
        ),
        (
            Floating::Default,
            Vector::Sme128,
            "unsupported vector profile for RV64",
        ),
    ] {
        for sstc in settings {
            let selected = Platform {
                sstc,
                floating,
                vector,
                ..original
            };
            let error =
                Machine::admit(Architecture::Riscv64, BinaryFormat::Elf, selected).unwrap_err();
            assert_eq!(
                error.to_string(),
                expected,
                "{sstc:?}, {floating:?}, {vector:?}",
            );
        }
    }
}

#[test]
fn uefi_cpu_options_preserve_defaults_and_extensions() {
    use object::{Architecture, BinaryFormat};
    use platform::{Board, Firmware, Floating, Interrupt, Iommu, Machine, Serial, Setting, Vector};

    let arm = Platform {
        board: Board::Virt,
        firmware: Firmware::Aavmf,
        interrupt: Interrupt::GicV3,
        processors: 4,
        aclint: false,
        sstc: Setting::Default,
        floating: Floating::Default,
        vector: Vector::Default,
        iommu: Iommu::None,
        serial: Serial::Default,
        devices: [None; 4],
    };
    let x86 = Platform {
        board: Board::Q35,
        firmware: Firmware::Ovmf,
        interrupt: Interrupt::Apic,
        ..arm
    };
    for (architecture, original, vector, expected) in [
        (
            Architecture::Aarch64,
            arm,
            Vector::Default,
            Some("cortex-a57"),
        ),
        (
            Architecture::Aarch64,
            arm,
            Vector::Sve128,
            Some("max,sme=off,sve-max-vq=2"),
        ),
        (
            Architecture::Aarch64,
            arm,
            Vector::Sme128,
            Some("max,sme=on,sme_fa64=on,sme128=on,sve-max-vq=2"),
        ),
        (Architecture::X86_64, x86, Vector::Default, None),
        (Architecture::X86_64, x86, Vector::Avx, Some("max")),
    ] {
        let selected = Platform { vector, ..original };
        let machine = Machine::admit(architecture, BinaryFormat::Pe, selected).unwrap();
        assert_eq!(
            machine.cpu.as_deref(),
            expected,
            "{architecture:?}, {vector:?}"
        );
    }
}

#[test]
fn platform_device_topology_is_composed_without_test_identity() {
    use object::{Architecture, BinaryFormat};
    use platform::{
        Board, Device, DmaMask, Firmware, Interrupt, Iommu, Machine, Platform, Serial, Setting,
    };

    let device = |slot| Device::Edu {
        slot,
        function: 0,
        dma_mask: DmaMask::Full32,
    };
    let original = Platform {
        board: Board::Virt,
        firmware: Firmware::OpenSbi,
        interrupt: Interrupt::Plic,
        processors: 1,
        aclint: false,
        sstc: Setting::Default,
        floating: platform::Floating::Default,
        vector: platform::Vector::Default,
        iommu: Iommu::Riscv,
        serial: Serial::Default,
        devices: [None; 4],
    }
    .device(device(6))
    .device(device(7));
    assert_eq!(
        Declaration::decode(&declaration(original).encode()),
        Some(declaration(original))
    );
    let machine = Machine::admit(Architecture::Riscv64, BinaryFormat::Elf, original).unwrap();
    assert_eq!(machine.board, "virt,aia=none,aclint=off,iommu-sys=on");
    assert_eq!(
        machine.devices,
        [
            "edu,addr=06.0,dma_mask=0xffffffff",
            "edu,addr=07.0,dma_mask=0xffffffff",
        ]
    );
    for invalid in [
        original.device(device(6)),
        original.device(device(32)),
        Platform {
            iommu: Iommu::Vtd,
            ..original
        },
        Platform {
            serial: Serial::Second,
            ..original
        },
    ] {
        assert!(Machine::admit(Architecture::Riscv64, BinaryFormat::Elf, invalid).is_err());
    }
    let mut missing = declaration(original).encode();
    missing[20..24].fill(0);
    assert!(Declaration::decode(&missing).is_none());

    let arm = Platform {
        firmware: Firmware::Aavmf,
        interrupt: Interrupt::GicV3,
        processors: 4,
        iommu: Iommu::SmmuV3,
        serial: Serial::Second,
        ..original
    };
    let machine = Machine::admit(Architecture::Aarch64, BinaryFormat::Pe, arm).unwrap();
    assert!(machine.board.ends_with(",iommu=smmuv3"));
    assert!(machine.secondary_serial);

    let x86 = Platform {
        board: Board::Q35,
        firmware: Firmware::Ovmf,
        interrupt: Interrupt::Apic,
        processors: 4,
        iommu: Iommu::Vtd,
        serial: Serial::Isa,
        ..original
    };
    let machine = Machine::admit(Architecture::X86_64, BinaryFormat::Pe, x86).unwrap();
    assert_eq!(
        machine.devices,
        [
            "intel-iommu",
            "isa-serial,index=0",
            "edu,bus=pcie.0,addr=06.0,dma_mask=0xffffffff",
            "edu,bus=pcie.0,addr=07.0,dma_mask=0xffffffff",
        ]
    );
}

#[test]
fn strict_nx_firmware_is_selected_by_the_guest() {
    use object::{Architecture, BinaryFormat};
    use platform::{Board, Firmware, Interrupt, Iommu, Machine, Platform, Serial, Setting};

    let arm = Platform {
        board: Board::Virt,
        firmware: Firmware::AavmfStrictNx,
        interrupt: Interrupt::GicV3,
        processors: 1,
        aclint: false,
        sstc: Setting::Default,
        floating: platform::Floating::Default,
        vector: platform::Vector::Default,
        iommu: Iommu::None,
        serial: Serial::Default,
        devices: [None; 4],
    };
    assert_eq!(
        Declaration::decode(&declaration(arm).encode()),
        Some(declaration(arm))
    );
    assert!(Machine::admit(Architecture::Aarch64, BinaryFormat::Pe, arm).is_ok());
    for invalid in [
        Platform {
            vector: platform::Vector::V128,
            ..arm
        },
        Platform {
            floating: platform::Floating::Single,
            ..arm
        },
    ] {
        assert!(Machine::admit(Architecture::Aarch64, BinaryFormat::Pe, invalid).is_err());
    }
    assert!(Machine::admit(Architecture::Riscv64, BinaryFormat::Elf, arm).is_err());
    let x86 = Platform {
        board: Board::Q35,
        firmware: Firmware::OvmfStrictNx,
        interrupt: Interrupt::Apic,
        ..arm
    };
    assert_eq!(
        Declaration::decode(&declaration(x86).encode()),
        Some(declaration(x86))
    );
    let machine = Machine::admit(Architecture::X86_64, BinaryFormat::Pe, x86).unwrap();
    assert_eq!(machine.board, "q35,smm=on");
    assert!(Machine::admit(Architecture::Aarch64, BinaryFormat::Pe, x86).is_err());
}
