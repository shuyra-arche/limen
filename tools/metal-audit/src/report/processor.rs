use super::{classify::*, *};

const DOMAINS: &[&str] = &["processor", "chrono", "interrupt"];

pub(super) fn build(
    root: &Path,
    records: &[Record<'_>],
    inventory: &Value,
    references: &References,
    owners: &Value,
    revision: &str,
) -> Result<Report> {
    let rows: Vec<_> = records
        .iter()
        .filter(|row| DOMAINS.contains(&row.domain()))
        .collect();
    let mut family_witnesses = Map::new();
    for (key, family) in object(&owners["families"])? {
        let witnesses: Vec<_> = array(&family["witnesses"])?
            .iter()
            .map(|rule| witness(root, rule))
            .collect::<Result<_>>()?;
        family_witnesses.insert(key.clone(), json!(witnesses));
    }
    let mut manual = References::new();
    let mut manual_witnesses = Vec::new();
    for rule in array(&owners["manual_witnesses"])? {
        let path = string(&rule["path"])?;
        let mut proof = witness(root, rule)?;
        let matching: Vec<_> = rows
            .iter()
            .filter(|row| row.paths.contains(&path))
            .collect();
        if matching.is_empty() {
            return Err(format!("missing canonical typed witness {path}"));
        }
        for row in matching {
            manual.entry(row.id.into()).or_default().push(Evidence {
                file: string(&proof["file"])?.into(),
                line: number(&proof["line"])?,
                column: 1,
                kind: "manual_typed_member".into(),
                path: path.into(),
            });
        }
        proof["path"] = json!(path);
        manual_witnesses.push(proof);
    }
    let mut tsv = String::new();
    tsv_row(
        &mut tsv,
        [
            "id",
            "family",
            "kind",
            "name",
            "source",
            "owner",
            "trait",
            "member_kind",
            "derived",
            "declared_visibility",
            "doc_hidden",
            "definition_path",
            "public_paths",
            "targets",
            "exposure",
            "reference_status",
            "reference_count",
            "reference_roles",
            "reference_examples",
        ],
    );
    let mut families = Counts::new();
    let mut statuses = Counts::new();
    let mut role_counts = Counts::new();
    let mut kinds = Counts::new();
    let mut domains = Counts::new();
    for row in &rows {
        let group = processor_family(row)?;
        if !object(&owners["families"])?.contains_key(group) {
            return Err(format!("missing reviewed processor family {group}"));
        }
        increment(&mut families, group);
        increment(&mut kinds, row.kind);
        increment(&mut domains, row.domain());
        let found: Vec<_> = observed(references, &manual, row.id)
            .into_iter()
            .filter(|item| {
                !(item.file == row.file
                    && item.line == row.begin
                    && !matches!(
                        item.kind.as_str(),
                        "manual_typed_member"
                            | "trait_implementation"
                            | "trait_member_implementation"
                    ))
            })
            .collect();
        let mut roles = Counts::new();
        for item in &found {
            increment(&mut roles, processor_role(&item.file));
        }
        for role in roles.keys() {
            increment(&mut role_counts, role);
        }
        let status = if !found.is_empty() {
            if roles.keys().any(|role| role != "Common Metal") {
                "repository-reference"
            } else {
                "common-only-reference"
            }
        } else if row.derived() {
            "derived-contract;call-resolution-not-attempted"
        } else if !row.context("member_kind").is_empty() {
            "member-unresolved;external-unassessed"
        } else if row.kind == "impl" {
            "impl-relation;implicit-usage-unresolved"
        } else {
            "no-resolved-reference;external-unassessed"
        };
        increment(&mut statuses, status);
        let mut candidates = found.clone();
        candidates.sort_by_key(|item| (priority(&item.kind), &item.file, item.line));
        let mut represented = BTreeSet::new();
        let mut examples = Vec::new();
        for item in candidates {
            if !represented.insert((processor_role(&item.file), &item.kind)) {
                continue;
            }
            examples.push(format!("{}:{} [{}]", item.file, item.line, item.kind));
            if examples.len() == 5 {
                break;
            }
        }
        tsv_row(
            &mut tsv,
            vec![
                row.id.into(),
                group.into(),
                row.kind.into(),
                row.name.into(),
                format!("{}:{}", row.file, row.begin),
                row.context("owner").into(),
                row.context("trait").into(),
                row.context("member_kind").into(),
                bool_label(row.derived()).into(),
                string(&row.raw["declared_visibility"])?.into(),
                bool_label(row.raw["doc_hidden"].as_bool().unwrap_or(false)).into(),
                row.definition.into(),
                row.paths.join(" | "),
                row.targets.join(" | "),
                strings(&row.raw["exposure"])?.join(" | "),
                status.into(),
                found.len().to_string(),
                roles
                    .iter()
                    .map(|(role, count)| format!("{role}={count}"))
                    .collect::<Vec<_>>()
                    .join(" | "),
                if examples.is_empty() {
                    "(unresolved)".into()
                } else {
                    examples.join(" | ")
                },
            ],
        );
    }
    let reexports = edges(inventory, DOMAINS)?;
    let by_target: BTreeMap<_, _> = array(&inventory["inputs"])?
        .iter()
        .map(|input| {
            let target = string(&input["target"])?;
            Ok((
                target,
                rows.iter()
                    .filter(|row| row.targets.contains(&target))
                    .count(),
            ))
        })
        .collect::<Result<_>>()?;
    let metadata = json!({
        "source_revision": revision, "definition_rows": rows.len(), "reexport_edges": reexports.len(),
        "families": families, "kinds": kinds, "by_target": by_target, "reference_statuses": statuses,
        "derived_rows": rows.iter().filter(|row| row.derived()).count(),
        "reference_roles_definition_counts": role_counts, "domains": domains,
        "inputs": inventory["inputs"], "manual_member_witnesses": manual_witnesses,
        "family_witnesses": family_witnesses, "reexports": reexports,
    });
    Ok(Report {
        name: "processor-chrono-interrupt",
        tsv,
        metadata,
    })
}

fn priority(kind: &str) -> u8 {
    match kind {
        "manual_typed_member" => 0,
        "trait_member_implementation" => 1,
        "trait_implementation" => 2,
        "qualified_path" => 3,
        "import" => 4,
        "reexport" => 5,
        "qualified_prefix" => 6,
        _ => 10,
    }
}

fn bool_label(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}
