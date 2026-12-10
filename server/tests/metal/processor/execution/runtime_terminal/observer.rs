//! Assert the terminal outcome externally; the fault must not run a guest assertion.
use kernel_verification::{cargo, evidence, machine, native, platform, process, qmp};
use object::{Object, ObjectSection, ObjectSymbol};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

const TEST: &str = "runtime-terminal";
const NORMAL: &str = "PASS runtime-terminal ordinary: actual capture, restored vector and scratch";
const DIRECT: &str =
    "OBS runtime-terminal direct: installed vector, original normal stack available";
const NESTED: &str = "OBS runtime-terminal nested: original software capture, scratch busy";
const LOCAL: &str = "OBS runtime-terminal local: installed supervisor Panic material";

fn linked_guest(root: &Path, evidence: &Path, test: &str) -> PathBuf {
    let mut command = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    let target = env::var_os("CARGO_TARGET_DIR").map_or_else(
        || root.join("server/verify/target"),
        |target| root.join(target),
    );
    command.env("CARGO_TARGET_DIR", target.join("observed"));
    command.current_dir(root).args([
        "-Z",
        "panic-abort-tests",
        "test",
        "--locked",
        "--manifest-path",
        "server/verify/Cargo.toml",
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

fn run_fault(command: &mut Command, directory: &Path) -> qmp::Shutdown {
    // Keep the full stdout transcript. On this QEMU/OpenSBI combination
    // firmware semihosting may share stdout with QMP despite its own chardev.
    let requests = directory.join("qmp.commands");
    fs::write(
        &requests,
        concat!(
            "{\"execute\":\"qmp_capabilities\",\"id\":\"capabilities\"}\n",
            "{\"execute\":\"cont\",\"id\":\"start\"}\n"
        ),
    )
    .unwrap();
    let transcript = directory.join("qemu.stdout");
    let result = process::run_with_stdio(
        command.args(["-S", "-qmp", "stdio"]),
        directory,
        Duration::from_secs(25),
        Stdio::from(fs::File::open(requests).unwrap()),
        Stdio::from(fs::File::create(&transcript).unwrap()),
    )
    .unwrap();
    assert!(result.success(), "{result:?}");
    let log = fs::read_to_string(transcript).unwrap();
    assert!(log.ends_with('\n'), "truncated QMP transcript");
    let mut protocol = String::new();
    let mut console = String::new();
    let mut events = Vec::<(usize, Value)>::new();
    let mut witness_lines = Vec::new();
    for (position, record) in log.split_inclusive('\n').enumerate() {
        if record.starts_with('{') {
            let event: Value = serde_json::from_str(record).unwrap();
            assert!(event.is_object());
            events.push((position, event));
            protocol.push_str(record);
        } else {
            if record.starts_with("OBS runtime-terminal ") || record.starts_with("FAIL ") {
                witness_lines.push(position);
            }
            console.push_str(record);
        }
    }
    fs::write(directory.join("qmp.jsonl"), protocol).unwrap();
    fs::write(directory.join("console.log"), console).unwrap();
    assert!(events.first().unwrap().1["QMP"].is_object());
    assert!(events.iter().all(|(_, event)| event.get("error").is_none()));
    let unique = |key: &str, value: &str| {
        let mut positions = events.iter().filter(|(_, event)| event[key] == value);
        let first = positions.next().expect("expected QMP observation");
        assert!(positions.next().is_none(), "duplicate QMP observation");
        first
    };
    let (capability, accepted) = unique("id", "capabilities");
    let (started, running) = unique("id", "start");
    assert!(accepted["return"].is_object());
    assert!(running["return"].is_object());
    let (ended, event) = unique("event", "SHUTDOWN");
    assert!(capability < started && started < ended);
    assert!(
        witness_lines
            .iter()
            .all(|line| started < line && line < ended)
    );
    serde_json::from_value(event["data"].clone()).unwrap()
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

fn observe(test: &str, normal_marker: &str, cases: &[(&str, &str, bool)]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let profile = env::var("LIMEN_TEST_PROFILE").unwrap();
    let evidence = root.join(".integration").join(test).join(profile);
    evidence::fresh(&evidence).unwrap();
    let image = linked_guest(&root, &evidence, test);
    let hash = evidence::digest(&image).unwrap();
    let (pc, panic) = linked_positions(&image);
    let normal = native::run(
        &image,
        platform::Purpose::Test,
        false,
        Some(&evidence.join("ordinary")),
    )
    .unwrap();
    assert!(
        fs::read_to_string(normal.join("serial.log"))
            .unwrap()
            .contains(normal_marker)
    );
    for &(name, marker, local) in cases {
        let fault = evidence.join(name);
        evidence::fresh(&fault).unwrap();
        let mut command = machine::prepare(&image, platform::Purpose::Test, &fault, true).unwrap();
        command.args(["-append", &format!("limen.{test}={name}")]);
        let shutdown = run_fault(&mut command, &fault);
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
