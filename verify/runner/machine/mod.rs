//! Prepare an admitted QEMU machine and its run-specific boot material.
use crate::platform::{self, Machine, Purpose};
use crate::{Result, evidence, require};
use std::{path::Path, process::Command};

mod boot;
mod qemu;

fn command(
    qemu: &qemu::Qemu,
    machine: &Machine,
    image: &Path,
    directory: &Path,
    observe: bool,
) -> Result<Command> {
    let architecture = machine.architecture;
    let mut command = qemu.command();
    let count = machine.platform.processors.to_string();
    let accel = if architecture == "riscv64" {
        "tcg,thread=multi"
    } else {
        "tcg"
    };
    command.args([
        "-accel",
        accel,
        "-smp",
        &count,
        "-display",
        "none",
        "-monitor",
        "none",
        "-nic",
        "none",
        "-no-reboot",
    ]);
    command.args(["-machine", &machine.board]);
    if let Some(cpu) = machine.cpu.as_deref() {
        command.args(["-cpu", cpu]);
    }
    boot::attach(&mut command, machine.platform.firmware, image, directory)?;
    transport(&mut command, machine, directory, observe);
    for device in &machine.devices {
        command.args(["-device", device]);
    }
    Ok(command)
}

fn transport(command: &mut Command, machine: &Machine, directory: &Path, observe: bool) {
    if machine.architecture == "x86_64" {
        command
            .arg("-debugcon")
            .arg(if observe {
                format!("file:{}", directory.join("debugcon.log").display())
            } else {
                "stdio".into()
            })
            .args(["-device", "isa-debug-exit,iobase=0xf4,iosize=4"]);
    } else {
        // Semihosting diagnostics must not share the QMP control stream.
        let semihost = if observe {
            command.arg("-chardev").arg(format!(
                "file,id=semihost,path={}",
                directory.join("semihost.log").display()
            ));
            "enable=on,target=native,userspace=off,chardev=semihost"
        } else {
            "enable=on,target=native,userspace=off"
        };
        command.args(["-semihosting-config", semihost]);
        command.arg("-serial").arg(if observe {
            format!("file:{}", directory.join("serial.log").display())
        } else {
            "stdio".into()
        });
        if machine.secondary_serial {
            command.args(["-serial", "null"]);
        }
    }
}

/// Construct and record the selected machine without starting it.
pub fn prepare(image: &Path, purpose: Purpose, directory: &Path, observe: bool) -> Result<Command> {
    prepare_with_input(image, purpose, directory, observe, None)
}

/// Supply a bounded test argument without changing the linked image.
pub fn prepare_with_input(
    image: &Path,
    purpose: Purpose,
    directory: &Path,
    observe: bool,
    input: Option<&str>,
) -> Result<Command> {
    if input.is_some() {
        require(
            purpose == Purpose::Test,
            "arguments are only supported for tests",
        )?;
    }
    let machine = platform::read(image, purpose)?;
    let mut record = serde_json::json!({
            "architecture": machine.architecture,
            "purpose": purpose.name(),
            "firmware": format!("{:?}", machine.platform.firmware),
            "interrupt": format!("{:?}", machine.platform.interrupt),
            "harts": machine.platform.processors,
            "machine": machine.board,
            "cpu": machine.cpu,
            "iommu": format!("{:?}", machine.platform.iommu),
            "serial": format!("{:?}", machine.platform.serial),
            "devices": machine.devices,
            "image_sha256": evidence::digest(image)?,
    });
    if let Some(value) = input {
        record["input"] = value.into();
    }
    evidence::json(&directory.join("platform.json"), &record)?;
    let qemu = qemu::Qemu::select(machine.architecture)?;
    let mut command = command(&qemu, &machine, image, directory, observe)?;
    if let Some(input) = input {
        boot::input(&mut command, machine.platform.firmware, directory, input)?;
    }
    qemu.record(directory)?;
    Ok(command)
}
