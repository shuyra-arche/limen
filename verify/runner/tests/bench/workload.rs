use super::{Workload, dependencies};
use std::{fs, path::PathBuf};

#[test]
fn dependency_information_preserves_escaped_source_paths() {
    let record = "image.d: src/main.rs owner/with\\ space.rs \\\n owner/child.rs\n\nsrc/main.rs:\n";
    let paths = dependencies(record).unwrap();
    assert_eq!(
        paths,
        [
            PathBuf::from("src/main.rs"),
            PathBuf::from("owner/with space.rs"),
            PathBuf::from("owner/child.rs"),
        ]
    );
    assert!(dependencies("image.d:\n").is_err());
    assert!(dependencies("image.d: source.rs\\").is_err());
}

#[test]
fn unrelated_workloads_do_not_change_local_identity() {
    let root = std::env::temp_dir().join(format!("kernel-workload-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let root = {
        fs::create_dir(&root).unwrap();
        root.canonicalize().unwrap()
    };
    let entry = "verify/image/benches/sync.rs";
    let dedicated = "verify/image/benches/clock.rs";
    let test_entry = "verify/image/tests/sync.rs";
    let owner = "server/benches/metal/chrono/clock.rs";
    let unrelated = "server/benches/utils/sync/local.rs";
    for name in [entry, dedicated, test_entry, owner, unrelated] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, name).unwrap();
    }
    let info = format!("image.d: {entry} {owner}\n");
    let first = Workload::collect(&root, &root, &info).unwrap();
    let verify = root.join("verify");
    fs::create_dir_all(&verify).unwrap();
    let relative = "image.d: image/benches/sync.rs ../server/benches/metal/chrono/clock.rs\n";
    assert_eq!(first, Workload::collect(&root, &root, relative).unwrap());
    let mut historical = first.clone();
    let digest = historical.inputs.remove(entry).unwrap();
    historical.inputs.insert(format!("server/{entry}"), digest);
    assert!(historical.validate().is_ok());
    let dedicated_info = format!("image.d: {dedicated} {owner}\n");
    assert!(Workload::collect(&root, &root, &dedicated_info).is_ok());
    let test_info = format!("image.d: {test_entry} {owner}\n");
    assert!(Workload::collect(&root, &root, &test_info).is_err());
    assert!(Workload::collect(&root, &root, &format!("image.d: {dedicated}\n")).is_err());
    fs::write(root.join(unrelated), "new sync workload").unwrap();
    assert_eq!(first, Workload::collect(&root, &root, &info).unwrap());
    fs::write(root.join(owner), "new clock workload").unwrap();
    assert_ne!(first, Workload::collect(&root, &root, &info).unwrap());
    assert!(Workload::collect(&root, &root, &format!("image.d: {entry}\n")).is_err());
    fs::remove_dir_all(root).unwrap();
}
