use super::Qemu;
use crate::evidence;
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    os::unix::{ffi::OsStringExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

fn fixture(path: &Path, identity: &str, version: &str) {
    fs::write(
        path,
        format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then\n  printf '%s\\n' 'QEMU emulator version {version}'\nelse\n  printf '%s\\n' '{identity}'\nfi\n"
        ),
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn selected_executable_owns_version_command_and_digest() {
    // Give each case its own process environment instead of changing PATH or
    // QEMU overrides while other Rust tests may be running.
    if let Some(directory) = env::var_os("LIMEN_QEMU_TEST_DIRECTORY") {
        let architecture = env::var("LIMEN_QEMU_TEST_ARCH").unwrap();
        if env::var_os("LIMEN_QEMU_TEST_REJECT").is_some() {
            assert!(Qemu::select(&architecture).is_err());
            return;
        }
        let expected = PathBuf::from(env::var_os("LIMEN_QEMU_TEST_EXECUTABLE").unwrap())
            .canonicalize()
            .unwrap();
        let qemu = Qemu::select(&architecture).unwrap();
        let mut command = qemu.command();
        assert_eq!(command.get_program(), expected.as_os_str());
        qemu.record(Path::new(&directory)).unwrap();
        let receipt: serde_json::Value =
            serde_json::from_slice(&fs::read(Path::new(&directory).join("tools.json")).unwrap())
                .unwrap();
        assert_eq!(receipt["qemu_path"], serde_json::json!(expected));
        assert_eq!(receipt["qemu_sha256"], evidence::digest(&expected).unwrap());
        assert_eq!(
            receipt["qemu"],
            format!(
                "QEMU emulator version {}",
                include_str!("../../../qemu.version").trim()
            )
        );
        // Execution must not perform another lookup after selection.
        let output = command
            .arg("run")
            .env("PATH", "/nonexistent/limen-qemu-lookup")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            env::var("LIMEN_QEMU_TEST_IDENTITY").unwrap()
        );
        return;
    }

    let root = env::temp_dir().join(format!("limen-qemu-identity-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let restricted = root.join("owner-not-executable");
    let skipped = root.join("not-executable");
    let binaries = root.join("binary directory");
    fs::create_dir_all(&restricted).unwrap();
    fs::create_dir_all(&skipped).unwrap();
    fs::create_dir_all(&binaries).unwrap();
    let version = include_str!("../../../qemu.version").trim();
    let alternative = binaries.join("alternative-qemu");
    fixture(&alternative, "override", version);
    let alias = root.join("selected-qemu");
    std::os::unix::fs::symlink(&alternative, &alias).unwrap();
    let non_utf8 = binaries.join(OsString::from_vec(b"qemu-\xff".to_vec()));
    std::os::unix::fs::symlink(&alternative, &non_utf8).unwrap();
    let invalid_version = binaries.join("wrong-version");
    fixture(&invalid_version, "unsupported", "0.0.0");

    for (architecture, variable) in [
        ("riscv64", "QEMU_RISCV64"),
        ("aarch64", "QEMU_AARCH64"),
        ("x86_64", "QEMU_X86_64"),
    ] {
        let name = format!("qemu-system-{architecture}");
        let default = binaries.join(&name);
        fixture(&default, "default", version);
        let non_executable = skipped.join(&name);
        fs::write(&non_executable, b"not executable").unwrap();
        let owner_denied = restricted.join(&name);
        fixture(&owner_denied, "restricted", version);
        fs::set_permissions(&owner_denied, fs::Permissions::from_mode(0o601)).unwrap();
        // An execute bit for others does not let the owner execute this file.
        // Privileged runners may bypass this particular permission boundary.
        let denied = Command::new(&owner_denied)
            .arg("--version")
            .output()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied);
        let search = env::join_paths(if denied {
            vec![&restricted, &skipped, &binaries]
        } else {
            eprintln!("{architecture}: effective identity bypasses the owner permission case");
            vec![&skipped, &binaries]
        })
        .unwrap();
        let mut cases = vec![
            ("default", None, Some(&default)),
            (
                "absolute",
                Some(alternative.as_os_str()),
                Some(&alternative),
            ),
            (
                "bare",
                Some(OsStr::new("alternative-qemu")),
                Some(&alternative),
            ),
            (
                "relative",
                Some(OsStr::new("./selected-qemu")),
                Some(&alternative),
            ),
            ("non-utf8", Some(non_utf8.as_os_str()), Some(&alternative)),
            ("missing", Some(OsStr::new("missing-qemu")), None),
            ("empty", Some(OsStr::new("")), None),
            ("non-executable", Some(non_executable.as_os_str()), None),
            ("wrong-version", Some(invalid_version.as_os_str()), None),
        ];
        if denied {
            cases.push(("owner-not-executable", Some(owner_denied.as_os_str()), None));
        }
        for (case, selected, expected) in cases {
            let directory = root.join(format!("{architecture}-{case}"));
            fs::create_dir(&directory).unwrap();
            let mut child = Command::new(env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "machine::qemu::tests::selected_executable_owns_version_command_and_digest",
                    "--nocapture",
                ])
                .current_dir(&root)
                .env("PATH", &search)
                .env("LIMEN_QEMU_TEST_DIRECTORY", &directory)
                .env("LIMEN_QEMU_TEST_ARCH", architecture)
                .env_remove("LIMEN_QEMU_TEST_REJECT");
            if let Some(selected) = selected {
                child.env(variable, selected);
            } else {
                child.env_remove(variable);
            }
            if let Some(expected) = expected {
                child.env("LIMEN_QEMU_TEST_EXECUTABLE", expected).env(
                    "LIMEN_QEMU_TEST_IDENTITY",
                    if case == "default" {
                        "default"
                    } else {
                        "override"
                    },
                );
            } else {
                child.env("LIMEN_QEMU_TEST_REJECT", "1");
            }
            let output = child.output().unwrap();
            assert!(
                output.status.success(),
                "{architecture}/{case}: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
    fs::remove_dir_all(root).unwrap();
}
