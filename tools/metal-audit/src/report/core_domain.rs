use super::{classify::core_role, *};

const DOMAINS: &[&str] = &["model", "module", "pci"];

pub(super) fn build(
    records: &[Record<'_>],
    inventory: &Value,
    references: &References,
    revision: &str,
    tree: &str,
) -> Result<Report> {
    let rows: Vec<_> = records
        .iter()
        .filter(|row| DOMAINS.contains(&row.domain()))
        .collect();
    let reexports = edges(inventory, DOMAINS)?;
    let mut tsv = String::new();
    tsv_row(
        &mut tsv,
        [
            "id",
            "family",
            "kind",
            "definition",
            "source",
            "targets",
            "public_paths",
            "reference_roles",
            "reference_count",
            "reference_examples",
            "evidence_limit",
        ],
    );
    let mut by_target = Counts::new();
    for row in &rows {
        let external: Vec<_> = references
            .get(row.id)
            .into_iter()
            .flatten()
            .filter(|item| core_role(&item.file) != "MetalInternal")
            .collect();
        let mut examples = Vec::new();
        for item in &external {
            let example = format!("{}:{}:{}", item.file, item.line, item.kind);
            if !examples.contains(&example) {
                examples.push(example);
            }
            if examples.len() == 4 {
                break;
            }
        }
        for target in &row.targets {
            increment(&mut by_target, target);
        }
        let roles: BTreeSet<_> = external.iter().map(|item| core_role(&item.file)).collect();
        let definition = if row.definition == "<anonymous>" || row.definition == row.name {
            row.name
        } else {
            row.definition
        };
        tsv_row(
            &mut tsv,
            vec![
                row.id.into(),
                row.domain().into(),
                row.kind.into(),
                definition.into(),
                format!("{}:{}", row.file, row.begin),
                row.targets.join(","),
                row.paths.join(";"),
                roles.into_iter().collect::<Vec<_>>().join(","),
                external.len().to_string(),
                examples.join(";"),
                if external.is_empty() {
                    "no resolved external reference; not unused proof".into()
                } else {
                    "syntactic reference; not receiver dispatch".into()
                },
            ],
        );
    }
    let mut edges_by_target = Counts::new();
    for edge in &reexports {
        for target in strings(&edge["targets"])? {
            increment(&mut edges_by_target, target);
        }
    }
    let metadata = json!({
        "schema": 1, "source_revision": revision, "source_tree": tree, "definition_rows": rows.len(),
        "inputs": inventory["inputs"], "recorded_compiler_views": inventory["coverage"],
        "definitions_by_target": by_target, "reexports_by_target": edges_by_target,
        "reexport_edges": reexports.len(), "reexports": reexports,
    });
    Ok(Report {
        name: "core",
        tsv,
        metadata,
    })
}
