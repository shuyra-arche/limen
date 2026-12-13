//! Domain indexes derived from the census and conservative reference evidence.
//! Human ownership conclusions and typed witnesses live in `owners.json`.

mod classify;
mod core_domain;
mod memory;
mod processor;

use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::Command,
};

type Result<T> = std::result::Result<T, String>;
type Counts = BTreeMap<String, usize>;
type References = BTreeMap<String, Vec<Evidence>>;

struct Record<'a> {
    raw: &'a Value,
    id: &'a str,
    name: &'a str,
    kind: &'a str,
    file: &'a str,
    begin: u64,
    definition: &'a str,
    context: &'a Map<String, Value>,
    paths: Vec<&'a str>,
    targets: Vec<&'a str>,
}

impl<'a> Record<'a> {
    fn parse(raw: &'a Value) -> Result<Self> {
        Ok(Self {
            raw,
            id: string(&raw["id"])?,
            name: string(&raw["name"])?,
            kind: string(&raw["kind"])?,
            file: string(&raw["source"]["filename"])?,
            begin: number(&raw["source"]["begin"][0])?,
            definition: string(&raw["definition_path"])?,
            context: object(&raw["context"])?,
            paths: strings(&raw["public_paths"])?,
            targets: strings(&raw["targets"])?,
        })
    }

    fn context(&self, key: &str) -> &str {
        self.context.get(key).and_then(Value::as_str).unwrap_or("")
    }

    fn derived(&self) -> bool {
        self.context
            .get("derived")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    fn domain(&self) -> &str {
        self.file
            .strip_prefix("metal/src/")
            .unwrap_or("")
            .split('/')
            .next()
            .unwrap_or("")
    }
}

struct Evidence {
    file: String,
    line: u64,
    column: u64,
    kind: String,
    path: String,
}

impl Evidence {
    fn parse(raw: &Value) -> Result<Self> {
        Ok(Self {
            file: string(&raw["file"])?.into(),
            line: number(&raw["line"])?,
            column: raw.get("column").map(number).transpose()?.unwrap_or(1),
            kind: string(&raw["kind"])?.into(),
            path: string(&raw["qualified_path"])?.into(),
        })
    }
}

struct Report {
    name: &'static str,
    tsv: String,
    metadata: Value,
}

/// Recompute all domain rows, evidence summaries, aliases and re-export edges.
/// The root must be the exact revision reviewed by the human owner rules.
pub fn write(root: &Path, inventory: &Value, references: &Value, output: &Path) -> Result<()> {
    let owners: Value = serde_json::from_str(include_str!("../../owners.json"))
        .map_err(|error| format!("owners.json: {error}"))?;
    let revision = git(root, "HEAD")?;
    let reviewed = string(&owners["reviewed_source_revision"])?;
    if revision != reviewed {
        return Err(format!(
            "owner rules were reviewed at {reviewed}, but source root is {revision}; review and update owners.json before reporting another source revision"
        ));
    }
    let clean = Command::new("git")
        .args(["diff", "--quiet", "HEAD", "--"])
        .current_dir(root)
        .status()
        .map_err(|error| format!("git diff: {error}"))?;
    if !clean.success() {
        return Err("source root has tracked changes or git diff failed; use a clean checkout of the reviewed revision".into());
    }
    let tree = git(root, "HEAD^{tree}")?;
    let rows: Vec<_> = array(&inventory["definitions"])?
        .iter()
        .map(Record::parse)
        .collect::<Result<_>>()?;
    let ids: BTreeSet<_> = rows.iter().map(|row| row.id).collect();
    if ids.len() != rows.len() {
        return Err("inventory contains duplicate canonical definition IDs".into());
    }
    let references: References = object(&references["references"])?
        .iter()
        .map(|(id, values)| {
            let evidence = array(values)?
                .iter()
                .map(Evidence::parse)
                .collect::<Result<_>>()?;
            Ok((id.clone(), evidence))
        })
        .collect::<Result<_>>()?;
    // Validate and compute every report before replacing any output file.
    let reports = [
        memory::build(
            root,
            &rows,
            inventory,
            &references,
            &owners["memory"],
            &revision,
            &tree,
        )?,
        processor::build(
            root,
            &rows,
            inventory,
            &references,
            &owners["processor"],
            &revision,
        )?,
        core_domain::build(&rows, inventory, &references, &revision, &tree)?,
    ];
    fs::create_dir_all(output).map_err(|error| format!("{}: {error}", output.display()))?;
    for report in reports {
        save(&output.join(format!("{}.tsv", report.name)), &report.tsv)?;
        let metadata = if report.name == "memory-domains" {
            compact_manifest(&report.metadata)?
        } else {
            serde_json::to_string_pretty(&report.metadata).map_err(|error| error.to_string())?
                + "\n"
        };
        save(&output.join(format!("{}.json", report.name)), &metadata)?;
    }
    Ok(())
}

fn git(root: &Path, revision: &str) -> Result<String> {
    let result = Command::new("git")
        .args(["rev-parse", revision])
        .current_dir(root)
        .output()
        .map_err(|error| format!("git rev-parse {revision}: {error}"))?;
    if !result.status.success() {
        return Err(format!(
            "git rev-parse {revision}: {}",
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    String::from_utf8(result.stdout)
        .map(|value| value.trim().to_owned())
        .map_err(|error| error.to_string())
}

fn save(path: &Path, contents: &str) -> Result<()> {
    fs::write(path, contents).map_err(|error| format!("{}: {error}", path.display()))
}

fn string(value: &Value) -> Result<&str> {
    value
        .as_str()
        .ok_or_else(|| format!("expected string, got {value}"))
}

fn number(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .ok_or_else(|| format!("expected nonnegative integer, got {value}"))
}

fn array(value: &Value) -> Result<&Vec<Value>> {
    value.as_array().ok_or_else(|| "expected JSON array".into())
}

fn object(value: &Value) -> Result<&Map<String, Value>> {
    value
        .as_object()
        .ok_or_else(|| "expected JSON object".into())
}

fn strings(value: &Value) -> Result<Vec<&str>> {
    array(value)?.iter().map(string).collect()
}

fn increment(counts: &mut Counts, key: &str) {
    *counts.entry(key.into()).or_default() += 1;
}

fn edges<'a>(inventory: &'a Value, domains: &[&str]) -> Result<Vec<&'a Value>> {
    array(&inventory["reexports"])?
        .iter()
        .filter_map(|edge| match string(&edge["span"]["filename"]) {
            Ok(file)
                if domains
                    .iter()
                    .any(|domain| file.starts_with(&format!("metal/src/{domain}/"))) =>
            {
                Some(Ok(edge))
            }
            Ok(_) => None,
            Err(error) => Some(Err(error)),
        })
        .collect()
}

fn observed<'a>(references: &'a References, manual: &'a References, id: &str) -> Vec<&'a Evidence> {
    references
        .get(id)
        .into_iter()
        .flatten()
        .chain(manual.get(id).into_iter().flatten())
        .collect()
}

fn locate(root: &Path, file: &str, needle: &str) -> Result<(u64, String)> {
    if needle.is_empty() {
        return Err(format!("empty reviewed witness in {file}"));
    }
    let contents =
        fs::read_to_string(root.join(file)).map_err(|error| format!("{file}: {error}"))?;
    let offset = contents
        .find(needle)
        .ok_or_else(|| format!("missing reviewed witness {file}: {needle}"))?;
    let line = contents[..offset]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1;
    Ok((
        line as u64,
        contents
            .lines()
            .nth(line - 1)
            .unwrap_or("")
            .trim()
            .to_owned(),
    ))
}

fn witness(root: &Path, rule: &Value) -> Result<Value> {
    let file = string(&rule["file"])?;
    let (line, snippet) = locate(root, file, string(&rule["needle"])?)?;
    Ok(
        json!({"file": file, "line": line, "snippet": snippet, "reason": rule["reason"], "role": classify::processor_role(file)}),
    )
}

fn tsv_row(output: &mut String, fields: impl IntoIterator<Item = impl AsRef<str>>) {
    for (index, field) in fields.into_iter().enumerate() {
        if index != 0 {
            output.push('\t');
        }
        let field = field.as_ref();
        if field.contains(['\t', '\n', '\r', '"']) {
            output.push('"');
            output.push_str(&field.replace('"', "\"\""));
            output.push('"');
        } else {
            output.push_str(field);
        }
    }
    output.push('\n');
}

fn compact_manifest(metadata: &Value) -> Result<String> {
    let mut result = String::from("{\n");
    for (index, (key, value)) in object(metadata)?.iter().enumerate() {
        if index != 0 {
            result.push_str(",\n");
        }
        result.push_str(&serde_json::to_string(key).map_err(|error| error.to_string())?);
        result.push(':');
        if matches!(
            key.as_str(),
            "aliases" | "reexports" | "manual_typed_witnesses" | "witnesses"
        ) {
            result.push_str("[\n");
            for (index, item) in array(value)?.iter().enumerate() {
                if index != 0 {
                    result.push_str(",\n");
                }
                result.push_str(&serde_json::to_string(item).map_err(|error| error.to_string())?);
            }
            result.push_str("\n]");
        } else {
            result.push_str(&serde_json::to_string(value).map_err(|error| error.to_string())?);
        }
    }
    result.push_str("\n}\n");
    Ok(result)
}
