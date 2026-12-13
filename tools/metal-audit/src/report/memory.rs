use super::{classify::*, *};

const DOMAINS: &[&str] = &["memory", "description", "firmware", "boot"];
const TARGETS: &[(&str, &str)] = &[
    ("x86_64-unknown-linux-gnu", "H"),
    ("riscv64gc-unknown-none-elf", "R"),
    ("aarch64-unknown-uefi", "A"),
    ("x86_64-unknown-uefi", "X"),
];
const ROLE_CODES: &[(&str, &str)] = &[
    ("server", "S"),
    ("backend", "B"),
    ("platform", "P"),
    ("test", "T"),
    ("bench", "b"),
    ("verification-image", "I"),
    ("independent-guest", "G"),
    ("common-metal", "M"),
    ("other", "O"),
];
const EVIDENCE_CODES: &[(&str, &str)] = &[
    ("qualified_path", "Q"),
    ("qualified_prefix", "N"),
    ("import", "U"),
    ("reexport", "R"),
    ("trait_implementation", "I"),
    ("trait_member_implementation", "M"),
    ("manual_typed_receiver_or_field", "T"),
];

#[derive(Default)]
struct FamilyStats {
    definitions: usize,
    derived: usize,
    roles: BTreeSet<&'static str>,
    witnesses: Vec<Value>,
}

pub(super) fn build(
    root: &Path,
    records: &[Record<'_>],
    inventory: &Value,
    references: &References,
    owners: &Value,
    revision: &str,
    tree: &str,
) -> Result<Report> {
    let rows: Vec<_> = records
        .iter()
        .filter(|row| DOMAINS.contains(&row.domain()))
        .collect();
    let mut manual = References::new();
    let mut manual_witnesses = Vec::new();
    let mut manual_count = 0;
    for rule in array(&owners["manual_witnesses"])? {
        let path = string(&rule["path"])?;
        let file = string(&rule["file"])?;
        let (line, _) = locate(root, file, string(&rule["needle"])?)?;
        let support: Vec<_> = strings(&rule["support"])?
            .into_iter()
            .map(|needle| locate(root, file, needle).map(|value| value.0))
            .collect::<Result<_>>()?;
        let matching: Vec<_> = rows
            .iter()
            .filter(|row| row.paths.contains(&path))
            .collect();
        if matching.is_empty() {
            return Err(format!("missing canonical typed witness {path}"));
        }
        for row in matching {
            manual.entry(row.id.into()).or_default().push(Evidence {
                file: file.into(),
                line,
                column: 1,
                kind: "manual_typed_receiver_or_field".into(),
                path: path.into(),
            });
            manual_count += 1;
        }
        manual_witnesses.push(json!({"path": path, "file": file, "line": line, "support_lines": support, "reason": rule["reason"]}));
    }
    let mut tsv = String::new();
    tsv_row(
        &mut tsv,
        [
            "id",
            "kind",
            "member_kind",
            "definition",
            "source",
            "family",
            "targets",
            "derived",
            "public_path_count",
            "reference_class",
            "caller_roles",
            "references",
            "namespace_references",
            "witness_indices",
        ],
    );
    let mut families: BTreeMap<&str, FamilyStats> = BTreeMap::new();
    let mut statuses = Counts::new();
    let mut kinds = Counts::new();
    let mut witnesses = Vec::new();
    let mut witness_keys = BTreeMap::new();
    let mut derived = 0;
    for row in &rows {
        let family = memory_family(row);
        let found = observed(references, &manual, row.id);
        let direct: Vec<_> = found
            .iter()
            .copied()
            .filter(|item| item.kind != "qualified_prefix")
            .collect();
        let roles: BTreeSet<_> = direct.iter().map(|item| memory_role(&item.file)).collect();
        let status = if roles
            .iter()
            .any(|role| matches!(*role, "server" | "backend" | "platform"))
        {
            "P"
        } else if roles.iter().any(|role| {
            matches!(
                *role,
                "test" | "bench" | "independent-guest" | "verification-image"
            )
        }) {
            "T"
        } else if !roles.is_empty() {
            "C"
        } else if !found.is_empty() {
            "N"
        } else {
            "U"
        };
        increment(&mut statuses, status);
        increment(&mut kinds, row.kind);
        let mut candidates = if direct.is_empty() {
            found.clone()
        } else {
            direct.clone()
        };
        candidates.sort_by_key(|item| (priority(&item.kind), &item.file, item.line, item.column));
        let mut seen = BTreeSet::new();
        let mut evidence = BTreeSet::new();
        for item in candidates {
            let role = memory_role(&item.file);
            let first_role = seen.insert(role);
            if !first_role && item.kind != "manual_typed_receiver_or_field" {
                continue;
            }
            let code = code(EVIDENCE_CODES, &item.kind)?;
            let key = (item.file.clone(), item.line, item.column, code);
            let index = *witness_keys.entry(key).or_insert_with(|| {
                let index = witnesses.len();
                witnesses.push(json!([item.file, item.line, item.column, code]));
                index
            });
            evidence.insert(index);
        }
        let display = if !row.context("trait").is_empty() {
            let owner = format!("<{} as {}>", row.context("for_type"), row.context("trait"));
            if row.kind == "impl" {
                owner
            } else {
                format!("{owner}::{}", row.name)
            }
        } else if !row.context("owner").is_empty() {
            format!("{}::{}", row.context("owner"), row.name)
        } else {
            row.definition.into()
        };
        let role_codes = roles
            .iter()
            .map(|role| code(ROLE_CODES, role))
            .collect::<Result<Vec<_>>>()?
            .join("");
        let evidence = evidence
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",");
        tsv_row(
            &mut tsv,
            vec![
                row.id.into(),
                row.kind.into(),
                row.context("member_kind").into(),
                display.strip_prefix("metal::").unwrap_or(&display).into(),
                format!(
                    "{}:{}",
                    row.file.strip_prefix("metal/src/").unwrap_or(row.file),
                    row.begin
                ),
                family.into(),
                targets(&row.targets)?,
                usize::from(row.derived()).to_string(),
                row.paths.len().to_string(),
                status.into(),
                role_codes,
                direct.len().to_string(),
                (found.len() - direct.len()).to_string(),
                if evidence.is_empty() {
                    "-".into()
                } else {
                    evidence
                },
            ],
        );
        derived += usize::from(row.derived());
        let stats = families.entry(family).or_default();
        stats.definitions += 1;
        stats.derived += usize::from(row.derived());
        stats.roles.extend(roles);
        for item in direct {
            if matches!(memory_role(&item.file), "server" | "backend" | "platform") {
                let value = json!([item.file, item.line, item.kind, item.path]);
                if stats.witnesses.len() < 5 && !stats.witnesses.contains(&value) {
                    stats.witnesses.push(value);
                }
            }
        }
    }
    let aliases: Vec<_> = rows
        .iter()
        .filter(|row| row.context.is_empty())
        .map(|row| {
            json!({
                "id": row.id, "definition": row.definition, "paths": row.paths,
                "doc_hidden": row.raw.get("doc_hidden").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect();
    let families: Map<String, Value> = families
        .into_iter()
        .map(|(key, stats)| {
            let mut family = object(&owners["families"][key])?.clone();
            family.insert("definitions".into(), json!(stats.definitions));
            family.insert("explicit".into(), json!(stats.definitions - stats.derived));
            family.insert("derived".into(), json!(stats.derived));
            family.insert("caller_roles_observed".into(), json!(stats.roles));
            family.insert("witnesses".into(), json!(stats.witnesses));
            Ok((key.into(), Value::Object(family)))
        })
        .collect::<Result<_>>()?;
    let reexports = edges(inventory, DOMAINS)?;
    let compact_edges: Vec<_> = reexports.iter().map(|edge| {
        Ok(json!({"parent": edge["export_parent"], "name": edge["name"], "source_path": edge["source"],
            "target": edge["target_definition"], "glob": edge["glob"],
            "source": [edge["span"]["filename"], edge["span"]["begin"][0]],
            "targets": targets(&strings(&edge["targets"])?)?,
            "doc_hidden": edge.get("doc_hidden").and_then(Value::as_bool).unwrap_or(false)}))
    }).collect::<Result<_>>()?;
    let by_target: BTreeMap<_, _> = TARGETS
        .iter()
        .map(|(target, _)| {
            (
                *target,
                rows.iter()
                    .filter(|row| row.targets.contains(target))
                    .count(),
            )
        })
        .collect();
    let unresolved = array(&inventory["coverage"])?
        .iter()
        .map(|view| array(&view["unresolved"]).map(Vec::len))
        .sum::<Result<usize>>()?;
    let metadata = json!({
        "schema": 2, "revision": revision, "tree": tree, "scope": DOMAINS,
        "target_legend": TARGETS.iter().copied().collect::<BTreeMap<_, _>>(),
        "rustdoc_inputs": inventory["inputs"],
        "coverage": {"definitions_and_members": rows.len(), "by_kind": kinds, "by_target": by_target,
            "reexport_edges": reexports.len(), "manual_typed_witnesses": manual_count, "derived_rows": derived,
            "reference_statuses": statuses, "unresolved_rustdoc_ids": unresolved},
        "index": {
            "file": "memory-domains.tsv", "definition_prefix": "metal:: unless already qualified in angle brackets",
            "source_prefix": "metal/src/", "reference_classes": {
                "P": "Server / Backend / Platform reference or implementation observed",
                "T": "test / bench / verification Image / independent Guest reference observed; no P role resolved",
                "C": "only common Metal reference observed", "N": "namespace-prefix navigation reference only",
                "U": "no resolved reference; receiver dispatch and external caller closure pending"},
            "caller_roles": ROLE_CODES.iter().map(|(role, code)| (*code, *role)).collect::<BTreeMap<_, _>>(),
            "witness_kinds": EVIDENCE_CODES.iter().map(|(kind, code)| (*code, *kind)).collect::<BTreeMap<_, _>>(),
            "witness_columns": ["file", "line", "column", "kind"], "empty_witness_indices": "-",
            "witness_policy": "one strongest source per observed role plus all manual typed witnesses; not all references",
            "alias_policy": "canonical item aliases below; inherited member paths regenerated by metal-interface-audit extract; bounds may restrict availability"},
        "families": families, "aliases": aliases, "reexports": compact_edges,
        "manual_typed_witnesses": manual_witnesses, "witnesses": witnesses,
    });
    Ok(Report {
        name: "memory-domains",
        tsv,
        metadata,
    })
}

fn code<'a>(codes: &[(&str, &'a str)], key: &str) -> Result<&'a str> {
    codes
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, code)| *code)
        .ok_or_else(|| format!("unrecognized report code {key}"))
}

fn targets(values: &[&str]) -> Result<String> {
    let mut values = values.to_vec();
    values.sort();
    values
        .into_iter()
        .map(|value| code(TARGETS, value))
        .collect::<Result<Vec<_>>>()
        .map(|values| values.join(""))
}

fn priority(kind: &str) -> u8 {
    match kind {
        "manual_typed_receiver_or_field" => 0,
        "trait_implementation" | "trait_member_implementation" => 1,
        "qualified_path" => 2,
        "import" | "reexport" => 3,
        _ => 4,
    }
}
