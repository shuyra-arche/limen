//! Resolve and record the executable used by this machine's QEMU command.
use crate::{Result, evidence, require};
use std::{
    env,
    ffi::{CString, OsStr},
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
};

pub(super) struct Qemu {
    path: PathBuf,
    version: String,
    sha256: String,
}

impl Qemu {
    pub(super) fn select(architecture: &str) -> Result<Self> {
        let (variable, default) = match architecture {
            "riscv64" => ("QEMU_RISCV64", "qemu-system-riscv64"),
            "aarch64" => ("QEMU_AARCH64", "qemu-system-aarch64"),
            "x86_64" => ("QEMU_X86_64", "qemu-system-x86_64"),
            _ => return Err("unsupported QEMU architecture".into()),
        };
        let program = env::var_os(variable).unwrap_or_else(|| default.into());
        let path = resolve(&program)?;
        let output = Command::new(&path).arg("--version").output()?;
        require(
            output.status.success(),
            format!(
                "{} --version: {}",
                path.display(),
                String::from_utf8_lossy(&output.stderr)
            ),
        )?;
        let version = String::from_utf8(output.stdout)?.trim().to_owned();
        require(
            version
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(3))
                == Some(include_str!("../../qemu.version").trim()),
            "unexpected QEMU version",
        )?;
        let sha256 = evidence::digest(&path)?;
        Ok(Self {
            path,
            version,
            sha256,
        })
    }

    pub(super) fn command(&self) -> Command {
        Command::new(&self.path)
    }

    pub(super) fn record(&self, directory: &Path) -> Result<()> {
        evidence::json(
            &directory.join("tools.json"),
            &serde_json::json!({
                "qemu": self.version,
                "qemu_path": self.path,
                "qemu_sha256": self.sha256,
                "runner_sha256": evidence::digest(&env::current_exe()?)?,
            }),
        )
    }
}

fn executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: the NUL-terminated path remains alive for this permission check.
    unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0 }
}

fn resolve(program: &OsStr) -> Result<PathBuf> {
    require(!program.is_empty(), "empty QEMU executable")?;
    if program.as_encoded_bytes().contains(&b'/') {
        let path = fs::canonicalize(program)?;
        require(executable(&path), "QEMU path is not an executable file")?;
        return Ok(path);
    }
    let search = env::var_os("PATH").ok_or("PATH is unavailable for QEMU lookup")?;
    for directory in env::split_paths(&search) {
        let path = directory.join(program);
        if executable(&path) {
            return Ok(path.canonicalize()?);
        }
    }
    Err(format!("QEMU executable not found: {}", program.to_string_lossy()).into())
}

#[cfg(test)]
#[path = "../tests/machine/qemu.rs"]
mod tests;
