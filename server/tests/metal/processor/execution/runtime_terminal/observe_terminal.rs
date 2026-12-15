//! Observe the terminal diagnostic and guest shutdown over QMP stdio.
use kernel_verification::{process, qmp};
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

pub(super) fn run_fault(
    command: &mut Command,
    directory: &Path,
    trace_instructions: bool,
) -> qmp::Shutdown {
    // Keep the full stdout transcript. On this QEMU/OpenSBI combination
    // firmware semihosting may share stdout with QMP despite its own chardev.
    let requests = directory.join("qmp.commands");
    let mut setup = String::from("{\"execute\":\"qmp_capabilities\",\"id\":\"capabilities\"}\n");
    if trace_instructions {
        // Record exact vector, capture and park PCs on both harts, even
        // when an instruction falls inside a translation block.
        setup.push_str(concat!(
            r#"{"execute":"human-monitor-command","arguments":{"command-line":"one-insn-per-tb on"},"id":"trace"}"#,
            "\n"
        ));
    }
    setup.push_str("{\"execute\":\"cont\",\"id\":\"start\"}\n");
    fs::write(&requests, setup).unwrap();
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
            if record.starts_with("OBS runtime-terminal ")
                || record.starts_with("EXPECT Limen ")
                || record.starts_with("FAIL ")
            {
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
    if trace_instructions {
        let (traced, reply) = unique("id", "trace");
        assert!(capability < traced && traced < started);
        assert_eq!(reply["return"], "");
    }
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
