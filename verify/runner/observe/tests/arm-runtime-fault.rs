//! Observe the real AArch64 EL1 fault and firmware-issued shutdown.
#![cfg(limen_guest = "aarch64")]

use kernel_verification::{cargo, evidence, machine, platform};
use std::{env, fs, path::Path, process::Command};

#[path = "../../../../server/tests/metal/processor/execution/runtime_terminal/observe_terminal.rs"]
mod terminal_observation;

#[test]
fn early_el1_vector_reports_a_fault_with_no_interrupted_stack() {
    observe("early-el1", 4);
}

#[test]
fn installed_el1h_vector_reports_a_fault_with_no_interrupted_stack() {
    observe("sp-el1", 4);
}

#[test]
fn installed_el1t_vector_reports_a_fault_with_no_interrupted_stack() {
    observe("sp-el0", 0);
}

fn observe(stack: &str, slot: usize) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let profile = env::var("LIMEN_TEST_PROFILE").unwrap();
    let directory = root
        .join(".integration/arm-terminal")
        .join(&profile)
        .join(stack);
    evidence::fresh(&directory).unwrap();
    let mut build = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    build
        .current_dir(&root)
        .env("CARGO_TARGET_DIR", root.join("verify/target/observed"))
        .args([
            "-Z",
            "panic-abort-tests",
            "test",
            "--locked",
            "--manifest-path",
            "verify/Cargo.toml",
            "-p",
            "aarch64-guest",
            "--test",
            "gic",
            "--target",
            "aarch64-unknown-uefi",
            "--no-run",
            "--message-format=json",
        ]);
    match profile.as_str() {
        "debug" => {}
        "release" => {
            build.arg("--release");
        }
        _ => panic!("unsupported guest profile"),
    }
    let output = build.output().unwrap();
    fs::write(directory.join("cargo.stdout"), &output.stdout).unwrap();
    fs::write(directory.join("cargo.stderr"), &output.stderr).unwrap();
    assert!(output.status.success(), "terminal guest build failed");
    let images = cargo::images(&String::from_utf8(output.stdout).unwrap()).unwrap();
    let [image] = images.as_slice() else {
        panic!("expected one terminal observation image");
    };
    assert_eq!(image.kind, cargo::Kind::Test);
    assert_eq!(image.target, "gic");

    let mut command = machine::prepare_with_input(
        &image.image,
        platform::Purpose::Test,
        &directory,
        true,
        Some(stack),
    )
    .unwrap();
    let shutdown = terminal_observation::run_fault(&mut command, &directory, false);
    assert!(shutdown.guest);
    assert_eq!(shutdown.reason, "guest-shutdown");

    let output = ["serial.log", "semihost.log", "console.log"]
        .map(|name| fs::read_to_string(directory.join(name)).unwrap())
        .join("\n");
    let record = |prefix: &str| {
        let mut matching = output.lines().filter_map(|line| line.strip_prefix(prefix));
        let first = matching
            .next()
            .unwrap_or_else(|| panic!("missing record {prefix}: {output}"));
        assert!(matching.next().is_none(), "duplicate {prefix}: {output}");
        first.trim()
    };
    let expected = record("EXPECT Limen EL1 terminal: ");
    let fault = record("FAIL Limen boot trap: ");
    let (at, syndrome) = fault.split_once(" status=").unwrap();
    let (address, stack) = expected.split_once(" stack=").unwrap();
    assert_eq!(stack, "0x0");
    assert_eq!(at, format!("cause={slot:#x} {address} value=0x0 stack=0x0"));
    assert_eq!(syndrome, "0x2000000");
}
