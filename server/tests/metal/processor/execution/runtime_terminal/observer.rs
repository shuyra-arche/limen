//! Assert the terminal outcome externally; the fault must not run a guest assertion.
use kernel_verification::{cargo, evidence, machine, native, platform};
use object::{Object, ObjectSection, ObjectSymbol};
use std::{
    env, fs,
    ops::Range,
    path::{Path, PathBuf},
    process::Command,
};

#[path = "observe_terminal.rs"]
mod terminal_observation;
use terminal_observation::run_fault;

const TEST: &str = "runtime-terminal";
const NORMAL: &str = "PASS runtime-terminal ordinary: actual capture, restored vector and scratch";
const DIRECT: &str =
    "OBS runtime-terminal direct: installed vector, original normal stack available";
const NESTED: &str = "OBS runtime-terminal nested: original software capture, scratch busy";
const LOCAL: &str = "OBS runtime-terminal local: installed supervisor Panic material";
const OWNERSHIP: &str = "runtime-panic-ownership";
const SECONDARY: &str = "runtime-secondary";
const RACE: &str = "OBS runtime-terminal Emergency contention: both Runtime vectors installed";
const ROUND_TRIP: &str =
    "PASS runtime-panic-ownership: real duplicate refused; both independent runtimes returned";

fn linked_guest(root: &Path, evidence: &Path, test: &str) -> PathBuf {
    let mut command = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    let target = env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| root.join("verify/target"), |target| root.join(target));
    command.env("CARGO_TARGET_DIR", target.join("observed"));
    command.current_dir(root).args([
        "-Z",
        "panic-abort-tests",
        "test",
        "--locked",
        "--manifest-path",
        "verify/Cargo.toml",
        "-p",
        "riscv64-guest",
        "--test",
        test,
        "--target",
        "riscv64gc-unknown-none-elf",
        "--no-run",
        "--message-format=json",
    ]);
    match env::var("LIMEN_TEST_PROFILE").unwrap().as_str() {
        "debug" => {}
        "release" => {
            command.arg("--release");
        }
        _ => panic!("unsupported guest profile"),
    }
    let output = command.output().unwrap();
    fs::write(evidence.join("cargo.stdout"), &output.stdout).unwrap();
    fs::write(evidence.join("cargo.stderr"), &output.stderr).unwrap();
    assert!(output.status.success(), "{test} guest build failed");
    let artifacts = cargo::images(&String::from_utf8(output.stdout).unwrap()).unwrap();
    assert_eq!(artifacts.len(), 1);
    let artifact = &artifacts[0];
    assert_eq!(artifact.kind, cargo::Kind::Test);
    assert_eq!(artifact.target, test);
    artifact.image.canonicalize().unwrap()
}

fn linked_positions(image: &Path) -> (u64, std::ops::Range<u64>) {
    let data = fs::read(image).unwrap();
    let file = object::File::parse(data.as_slice()).unwrap();
    assert_eq!(file.architecture(), object::Architecture::Riscv64);
    let symbol = |name: &str| {
        let mut matching = file
            .symbols()
            .filter(|symbol| symbol.name().ok() == Some(name) && !symbol.is_undefined());
        let found = matching.next().unwrap();
        assert!(matching.next().is_none());
        found
    };
    let pc = symbol("limen_runtime_terminal_fault_pc");
    let pc_section = file.section_by_index(pc.section_index().unwrap()).unwrap();
    assert_eq!(pc_section.kind(), object::SectionKind::Text);
    let panic = symbol("limen_runtime_terminal_panic");
    assert!(panic.address().is_multiple_of(16));
    assert!(panic.size() >= 16 * 1024);
    (pc.address(), panic.address()..panic.address() + 16 * 1024)
}

// Require ordinary completion on the exact ELF used for the fault runs.
fn ordinary(image: &Path, directory: &Path, normal_marker: &str) -> String {
    let hash = evidence::digest(image).unwrap();
    let ordinary = native::run(
        image,
        platform::Purpose::Test,
        false,
        Some(&directory.join("ordinary")),
    )
    .unwrap();
    assert!(
        fs::read_to_string(ordinary.join("serial.log"))
            .unwrap()
            .contains(normal_marker)
    );
    assert_eq!(evidence::digest(image).unwrap(), hash);
    hash
}

fn verify_fault(
    directory: &Path,
    marker: &str,
    pc: u64,
    panic: Option<&std::ops::Range<u64>>,
    normal_marker: &str,
) {
    let logs = ["serial.log", "semihost.log", "console.log"]
        .map(|name| fs::read_to_string(directory.join(name)).unwrap());
    let kind = if panic.is_some() {
        "local panic"
    } else {
        "boot trap"
    };
    let expected = format!("FAIL Limen {kind}: cause=0x2 pc={pc:#x} value=0x0 stack=0x0 status=");
    let hexadecimal =
        |value: &str| u64::from_str_radix(value.strip_prefix("0x").unwrap(), 16).unwrap();
    let mut diagnostics = Vec::new();
    let mut markers = Vec::new();
    for (index, log) in logs.iter().enumerate() {
        assert!(!log.contains(normal_marker), "unexpected normal return");
        for (line, record) in log.split_inclusive('\n').enumerate() {
            let trimmed = record.trim_end_matches(['\r', '\n']);
            if trimmed.starts_with("OBS runtime-terminal ") {
                assert_eq!(trimmed, marker);
                markers.push((index, line));
            }
            if trimmed.starts_with("FAIL ") {
                let properties = trimmed.strip_prefix(&expected).unwrap();
                let status = if let Some(range) = panic {
                    let (status, sp) = properties.split_once(" panic-sp=").unwrap();
                    assert!(
                        range.contains(&hexadecimal(sp)),
                        "diagnostic SP is outside the Panic stack"
                    );
                    hexadecimal(status)
                } else {
                    hexadecimal(properties)
                };
                assert_ne!(status & (1 << 8), 0, "original supervisor fault");
                assert_eq!(status & 2, 0, "the machine masked SIE at entry");
                assert!(record.ends_with('\n'), "truncated terminal diagnostic");
                diagnostics.push((index, line));
            }
        }
    }
    assert_eq!(markers.len(), 1, "{logs:?}");
    assert_eq!(diagnostics.len(), 1, "{logs:?}");
    assert_eq!(markers[0].0, diagnostics[0].0);
    assert!(markers[0].1 < diagnostics[0].1);
}

#[test]
fn installed_runtime_uses_independent_terminal_path_for_invalid_stack() {
    observe(
        TEST,
        NORMAL,
        &[
            ("direct", DIRECT, false),
            ("nested", NESTED, false),
            ("local", LOCAL, true),
            ("local-nested", NESTED, false),
        ],
    );
}

#[test]
fn owned_sv39_selects_panic_only_on_installation_root() {
    observe(
        "root-round-trip",
        "PASS owned root round-trip: resident stack, exact predecessor, distinct leaves and both refunds",
        &[
            (
                "same",
                "OBS runtime-terminal owned: installation root",
                true,
            ),
            (
                "other",
                "OBS runtime-terminal owned: distinct target root",
                false,
            ),
        ],
    );
}

#[derive(Clone, Copy)]
enum SharedStack {
    Emergency,
    Secondary,
}

struct Contention {
    sites: [u64; 2],
    vector: Range<u64>,
    capture: Range<u64>,
    park: u64,
    boot: Range<u64>,
    peer: Range<u64>,
    dispatcher: Option<Range<u64>>,
    dispatcher_panic: Option<Range<u64>>,
}

impl Contention {
    fn linked(image: &Path, stack: SharedStack) -> Self {
        let data = fs::read(image).unwrap();
        let file = object::File::parse(data.as_slice()).unwrap();
        assert_eq!(file.architecture(), object::Architecture::Riscv64);
        let named = |name: &str| {
            let mut matching = file
                .symbols()
                .filter(|symbol| !symbol.is_undefined() && symbol.name() == Ok(name));
            let found = matching.next().unwrap_or_else(|| panic!("missing {name}"));
            assert!(matching.next().is_none(), "ambiguous {name}");
            found
        };
        let text = |address| {
            let mut symbols = file.symbols().filter(|s| {
                s.address() == address && s.kind() == object::SymbolKind::Text && s.size() > 0
            });
            let function = symbols.next().expect("missing linked function");
            assert!(symbols.next().is_none(), "ambiguous linked function");
            let section = file
                .section_by_index(function.section_index().unwrap())
                .unwrap();
            assert_eq!(section.kind(), object::SectionKind::Text);
            (function, section)
        };
        let pointer = |name| {
            let symbol = named(name);
            let section = file
                .section_by_index(symbol.section_index().unwrap())
                .unwrap();
            let bytes = section
                .data_range(symbol.address(), symbol.size())
                .unwrap()
                .unwrap();
            u64::from_le_bytes(bytes.try_into().unwrap())
        };
        let sites = ["limen_emergency_hart0_fault", "limen_emergency_hart1_fault"].map(|name| {
            let site = named(name);
            assert_eq!(
                file.section_by_index(site.section_index().unwrap())
                    .unwrap()
                    .kind(),
                object::SectionKind::Text
            );
            site.address()
        });
        assert_ne!(sites[0], sites[1]);
        let boot = named("_major_stack_start").address()..named("_major_stack_end").address();
        let storage = |name, bytes| {
            let symbol = named(name);
            assert_eq!(symbol.size(), bytes, "{name}");
            assert!(symbol.address().is_multiple_of(16));
            symbol.address()..symbol.address() + bytes
        };
        let disjoint = |a: &Range<u64>, b: &Range<u64>| a.end <= b.start || b.end <= a.start;
        let peer_bytes = match stack {
            SharedStack::Emergency => 32 * 1024,
            SharedStack::Secondary => 64 * 1024,
        };
        let peer = storage("LIMEN_TEST_PEER_STACK", peer_bytes);
        assert!(boot.start.is_multiple_of(16));
        assert!(disjoint(&peer, &boot));
        let (vector, capture, dispatcher, dispatcher_panic) = match stack {
            SharedStack::Emergency => {
                assert_eq!(boot.end - boot.start, 32 * 1024);
                for name in [
                    "LIMEN_TEST_DISPATCHER_STACK",
                    "LIMEN_TEST_DISPATCHER_PANIC",
                    "LIMEN_TEST_RUNTIME_VECTOR",
                    "LIMEN_TEST_PANIC_CAPTURE",
                ] {
                    assert!(
                        !file.symbols().any(|s| s.name() == Ok(name)),
                        "unexpected {name}"
                    );
                }
                (
                    named("limen_rv64_terminal_vector").address(),
                    named("limen_rv64_terminal_capture").address(),
                    None,
                    None,
                )
            }
            SharedStack::Secondary => {
                assert_eq!(boot.end - boot.start, 128 * 1024);
                let resident = storage("LIMEN_TEST_DISPATCHER_STACK", 64 * 1024);
                assert!(disjoint(&resident, &boot) && disjoint(&resident, &peer));
                let panic = storage("LIMEN_TEST_DISPATCHER_PANIC", 2 * 16 * 1024);
                for stack in [&boot, &resident, &peer] {
                    assert!(disjoint(&panic, stack));
                }
                (
                    pointer("LIMEN_TEST_RUNTIME_VECTOR"),
                    pointer("LIMEN_TEST_PANIC_CAPTURE"),
                    Some(resident),
                    Some(panic),
                )
            }
        };
        let (vector, section) = text(vector);
        let (capture, _) = text(capture);
        let instructions = section
            .data_range(vector.address(), vector.size())
            .unwrap()
            .unwrap();
        let mut wait = instructions
            .windows(4)
            .enumerate()
            .filter(|(offset, bytes)| offset % 2 == 0 && *bytes == 0x1050_0073u32.to_le_bytes());
        let park = vector.address() + wait.next().expect("terminal WFI").0 as u64;
        assert!(wait.next().is_none(), "ambiguous terminal WFI");
        Self {
            sites,
            vector: vector.address()..vector.address() + vector.size(),
            capture: capture.address()..capture.address() + capture.size(),
            park,
            boot,
            peer,
            dispatcher,
            dispatcher_panic,
        }
    }

    fn observe(&self, path: &Path) -> usize {
        let trace = fs::read_to_string(path).unwrap();
        let mut winner = None;
        let mut parked = [false; 2];
        for (hart, site) in self.sites.into_iter().enumerate() {
            // Ordinary interrupts already visited the runtime vector. Only
            // count this hart's execution after its own linked nested fault.
            let fault = format!(
                "riscv_cpu_do_interrupt: hart:{hart}, async:0, cause:0000000000000002, epc:0x{site:x}, tval:0x0000000000000000, desc=illegal_instruction"
            );
            let mut lines = trace.lines();
            assert!(
                lines.any(|line| line == fault),
                "missing nested fault for hart {hart}"
            );
            let prefix = format!("Trace {hart}: ");
            let mut entered = false;
            for line in lines {
                assert_ne!(line, fault, "repeated nested fault on hart {hart}");
                let Some(record) = line.strip_prefix(&prefix) else {
                    continue;
                };
                let (_, block) = record.split_once('[').unwrap();
                let pc = u64::from_str_radix(block.split('/').nth(1).unwrap(), 16).unwrap();
                if pc == self.vector.start {
                    entered = true;
                } else if pc == self.capture.start {
                    assert!(entered);
                    assert!(winner.replace(hart).is_none(), "duplicate terminal capture");
                } else if pc == self.park {
                    assert!(entered);
                    parked[hart] = true;
                }
            }
            assert!(entered, "missing terminal vector for hart {hart}");
        }
        let winner = winner.expect("missing terminal capture");
        let loser = 1 - winner;
        assert!(parked[loser]);
        assert!(!parked[winner]);
        winner
    }
}

#[test]
fn two_native_faults_take_one_emergency_stack_and_park_the_other_hart() {
    contend(SharedStack::Emergency);
}

#[test]
fn only_one_hart_can_claim_the_original_boot_stack_after_handoff() {
    contend(SharedStack::Secondary);
}

fn contend(stack: SharedStack) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let profile = env::var("LIMEN_TEST_PROFILE").unwrap();
    let (owner, normal_marker, marker, name, vector) = match stack {
        SharedStack::Emergency => (OWNERSHIP, ROUND_TRIP, RACE, "emergency", "emergency_vector"),
        SharedStack::Secondary => (
            SECONDARY,
            "PASS runtime-secondary: both dispatchers resident, original boot stack armed once",
            "OBS runtime-terminal Secondary contention: both dispatchers resident, original boot stack armed",
            "secondary",
            "runtime_vector",
        ),
    };
    let directory = root.join(".integration").join(owner).join(profile);
    evidence::fresh(&directory).unwrap();
    let image = linked_guest(&root, &directory, owner);
    let expected = Contention::linked(&image, stack);
    let hash = ordinary(&image, &directory, normal_marker);
    let trace = directory.join(format!("{name}.trace"));
    let filter = format!(
        "{:#x}..{:#x},{:#x}..{:#x}",
        expected.vector.start,
        expected.vector.end - 1,
        expected.capture.start,
        expected.capture.end - 1,
    );
    let mut command = machine::prepare(&image, platform::Purpose::Test, &directory, true).unwrap();
    command
        .args(["-append", &format!("limen.{owner}=race")])
        .args(["-d", "int,exec,nochain", "-dfilter", &filter, "-D"])
        .arg(&trace);
    let shutdown = run_fault(&mut command, &directory, true);
    assert!(shutdown.guest);
    assert_eq!(shutdown.reason, "guest-shutdown");
    let winner = expected.observe(&trace);
    verify_fault(
        &directory,
        marker,
        expected.sites[winner],
        matches!(stack, SharedStack::Secondary).then_some(&expected.boot),
        normal_marker,
    );
    assert_eq!(evidence::digest(&image).unwrap(), hash);
    evidence::json(
        &directory.join("observation.json"),
        &serde_json::json!({
            "image_sha256": hash, "fault_pcs": expected.sites, "interrupted_sp": 0,
            (vector): expected.vector.start, "capture_hart": winner,
            "image": owner, "stack": name, "boot_stack": expected.boot,
            "peer_stack": expected.peer, "dispatcher_stack": expected.dispatcher,
            "dispatcher_panic_storage": expected.dispatcher_panic,
            "park_hart": 1 - winner, "park_pc": expected.park, "shutdown": shutdown
        }),
    )
    .unwrap();
}

fn observe(test: &str, normal_marker: &str, cases: &[(&str, &str, bool)]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let profile = env::var("LIMEN_TEST_PROFILE").unwrap();
    let evidence = root.join(".integration").join(test).join(profile);
    evidence::fresh(&evidence).unwrap();
    let image = linked_guest(&root, &evidence, test);
    let (pc, panic) = linked_positions(&image);
    let hash = ordinary(&image, &evidence, normal_marker);
    for &(name, marker, local) in cases {
        let fault = evidence.join(name);
        evidence::fresh(&fault).unwrap();
        let mut command = machine::prepare(&image, platform::Purpose::Test, &fault, true).unwrap();
        command.args(["-append", &format!("limen.{test}={name}")]);
        let shutdown = run_fault(&mut command, &fault, false);
        assert!(shutdown.guest);
        assert_eq!(shutdown.reason, "guest-shutdown");
        verify_fault(&fault, marker, pc, local.then_some(&panic), normal_marker);
        assert_eq!(evidence::digest(&image).unwrap(), hash);
        evidence::json(
            &fault.join("observation.json"),
            &serde_json::json!({"image_sha256": hash, "mode": name, "pc": pc, "interrupted_sp": 0, "shutdown": shutdown}),
        ).unwrap();
    }
}
