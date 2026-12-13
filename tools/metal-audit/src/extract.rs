//! Enumerate the public rustdoc graph without guessing callers by leaf name.
//!
//! Canonical IDs retain the original inventory's source-key encoding. Local
//! derived impls remain visible; inherited blanket/synthetic impls are counted
//! separately. This module performs no compilation or interpreter calls.

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::Path;

fn id(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        _ => value.to_string(),
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn item_kind(item: &Value) -> Option<(&str, &Value)> {
    item.get("inner")?
        .as_object()?
        .iter()
        .next()
        .map(|(kind, body)| (kind.as_str(), body))
}

fn source(item: &Value) -> &str {
    text(&item["span"]["filename"])
}

fn local(item: Option<&Value>) -> bool {
    item.is_some_and(|item| item["crate_id"].as_u64() == Some(0))
}

fn span(item: &Value) -> Value {
    item.get("span")
        .filter(|value| !value.is_null())
        .cloned()
        .unwrap_or_else(|| json!({}))
}

fn attribute_contains(item: &Value, needles: &[&str]) -> bool {
    items(&item["attrs"]).iter().any(|attribute| {
        let encoded;
        let value = if let Some(value) = attribute.as_str() {
            value
        } else {
            encoded = attribute.to_string();
            &encoded
        };
        needles.iter().any(|needle| value.contains(needle))
    })
}

fn hidden(item: &Value) -> bool {
    attribute_contains(item, &["doc(hidden)", "Doc(Hidden)"])
}

fn derived(item: &Value) -> bool {
    attribute_contains(item, &["AutomaticallyDerived", "automatically_derived"])
}

/// Preserve sorted ASCII JSON with the original default separator spaces.
/// Compact mode uses the same escaping for rendered type fragments.
fn canonical_json(value: &Value, compact: bool) -> String {
    fn quoted(value: &str, output: &mut String) {
        use std::fmt::Write;
        output.push('"');
        for character in value.chars() {
            match character {
                '"' => output.push_str("\\\""),
                '\\' => output.push_str("\\\\"),
                '\u{8}' => output.push_str("\\b"),
                '\u{c}' => output.push_str("\\f"),
                '\n' => output.push_str("\\n"),
                '\r' => output.push_str("\\r"),
                '\t' => output.push_str("\\t"),
                ' '..='~' => output.push(character),
                character => {
                    let point = u32::from(character);
                    if point <= 0xffff {
                        let _ = write!(output, "\\u{point:04x}");
                    } else {
                        let point = point - 0x10000;
                        let high = 0xd800 + (point >> 10);
                        let low = 0xdc00 + (point & 0x3ff);
                        let _ = write!(output, "\\u{high:04x}\\u{low:04x}");
                    }
                }
            }
        }
        output.push('"');
    }
    fn encode(value: &Value, compact: bool, output: &mut String) {
        let comma = if compact { "," } else { ", " };
        let colon = if compact { ":" } else { ": " };
        match value {
            Value::String(value) => quoted(value, output),
            Value::Array(values) => {
                output.push('[');
                for (index, value) in values.iter().enumerate() {
                    if index != 0 {
                        output.push_str(comma);
                    }
                    encode(value, compact, output);
                }
                output.push(']');
            }
            Value::Object(values) => {
                output.push('{');
                let mut keys: Vec<_> = values.keys().collect();
                keys.sort();
                for (index, key) in keys.into_iter().enumerate() {
                    if index != 0 {
                        output.push_str(comma);
                    }
                    quoted(key, output);
                    output.push_str(colon);
                    encode(&values[key], compact, output);
                }
                output.push('}');
            }
            _ => output.push_str(&value.to_string()),
        }
    }
    let mut output = String::new();
    encode(value, compact, &mut output);
    output
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Default)]
struct Aggregate {
    rows: Vec<Value>,
    positions: BTreeMap<String, usize>,
}

fn union_strings(row: &mut Value, field: &str, added: impl IntoIterator<Item = String>) {
    let mut values: BTreeSet<String> = items(&row[field])
        .iter()
        .map(|value| text(value).to_owned())
        .collect();
    values.extend(added);
    row[field] = json!(values);
}

impl Aggregate {
    fn merge(&mut self, key: String, mut row: Value, fields: &[&str]) {
        if let Some(position) = self.positions.get(&key).copied() {
            for field in fields {
                let added = items(&row[*field])
                    .iter()
                    .map(|value| text(value).to_owned());
                union_strings(&mut self.rows[position], field, added);
            }
        } else {
            for field in fields {
                union_strings(&mut row, field, []);
            }
            self.positions.insert(key, self.rows.len());
            self.rows.push(row);
        }
    }
}

struct View<'a> {
    index: &'a Map<String, Value>,
    names: &'a Map<String, Value>,
    public: BTreeMap<String, BTreeSet<String>>,
    exposure: BTreeMap<String, BTreeSet<String>>,
    exposure_order: Vec<String>,
    context: BTreeMap<String, Value>,
    pending: VecDeque<String>,
    skipped: BTreeMap<String, usize>,
    seen_impls: BTreeSet<String>,
    local_impls: BTreeSet<String>,
    missing: BTreeSet<(String, String)>,
    exports: Aggregate,
}

impl<'a> View<'a> {
    fn new(index: &'a Map<String, Value>, names: &'a Map<String, Value>) -> Self {
        Self {
            index,
            names,
            public: BTreeMap::new(),
            exposure: BTreeMap::new(),
            exposure_order: Vec::new(),
            context: BTreeMap::new(),
            pending: VecDeque::new(),
            skipped: BTreeMap::new(),
            seen_impls: BTreeSet::new(),
            local_impls: BTreeSet::new(),
            missing: BTreeSet::new(),
            exports: Aggregate::default(),
        }
    }

    fn item(&self, ident: &str) -> Option<&'a Value> {
        self.index.get(ident)
    }

    fn canonical(&self, ident: &str) -> String {
        if let Some(named) = self.names.get(ident) {
            return items(&named["path"])
                .iter()
                .map(text)
                .collect::<Vec<_>>()
                .join("::");
        }
        self.item(ident)
            .map(|item| {
                item["name"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .unwrap_or("<anonymous>")
                    .to_owned()
            })
            .unwrap_or_else(|| "<external>".to_owned())
    }

    fn normalized(&self, value: &Value) -> Value {
        match value {
            Value::Array(values) => {
                Value::Array(values.iter().map(|value| self.normalized(value)).collect())
            }
            Value::Object(values) => Value::Object(
                values
                    .iter()
                    .map(|(key, value)| {
                        let value = if key == "id" {
                            Value::String(self.canonical(&id(value)))
                        } else {
                            self.normalized(value)
                        };
                        (key.clone(), value)
                    })
                    .collect(),
            ),
            _ => value.clone(),
        }
    }

    fn render(&self, value: &Value) -> String {
        if value.is_null() {
            return String::new();
        }
        if let Some(path) = value.get("resolved_path") {
            return self.render_path(path);
        }
        if let Some(name) = value.get("generic").or_else(|| value.get("primitive")) {
            return text(name).to_owned();
        }
        if let Some(reference) = value.get("borrowed_ref") {
            return format!(
                "&{}{}",
                if reference["is_mutable"] == true {
                    "mut "
                } else {
                    ""
                },
                self.render(&reference["type"])
            );
        }
        if let Some(tuple) = value.get("tuple") {
            return format!(
                "({})",
                items(tuple)
                    .iter()
                    .map(|value| self.render(value))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        canonical_json(&self.normalized(value), true)
    }

    fn render_path(&self, path: &Value) -> String {
        let mut output = self.canonical(&id(&path["id"]));
        let arguments = items(&path["args"]["angle_bracketed"]["args"]);
        let parts: Vec<_> = arguments
            .iter()
            .map(|argument| {
                if let Some(value) = argument.get("type") {
                    self.render(value)
                } else if let Some(value) = argument.get("lifetime") {
                    text(value).to_owned()
                } else {
                    canonical_json(&self.normalized(argument), true)
                }
            })
            .collect();
        if !parts.is_empty() {
            output.push('<');
            output.push_str(&parts.join(", "));
            output.push('>');
        }
        output
    }

    fn register(&mut self, ident: &str, path: Option<String>, reason: &str, ctx: Option<Value>) {
        if !local(self.item(ident)) {
            return;
        }
        let first = !self.exposure.contains_key(ident);
        let changed = path.is_some_and(|path| {
            self.public
                .entry(ident.to_owned())
                .or_default()
                .insert(path)
        });
        self.exposure
            .entry(ident.to_owned())
            .or_default()
            .insert(reason.to_owned());
        if let Some(ctx) = ctx {
            self.context.insert(ident.to_owned(), ctx);
        }
        if first {
            self.exposure_order.push(ident.to_owned());
        }
        if first || changed {
            self.pending.push_back(ident.to_owned());
        }
    }

    fn descend(&mut self, ident: &str, path: &str, seen: &BTreeSet<String>) {
        let Some(item) = self.item(ident) else {
            return;
        };
        if item["visibility"] != "public" {
            return;
        }
        if item["inner"].get("use").is_some() {
            self.walk(ident, path, seen);
        } else if !text(&item["name"]).is_empty() {
            self.walk(ident, &format!("{path}::{}", text(&item["name"])), seen);
        }
    }

    fn walk(&mut self, ident: &str, path: &str, seen: &BTreeSet<String>) {
        let Some(item) = self.item(ident) else {
            self.missing.insert((ident.to_owned(), path.to_owned()));
            return;
        };
        if seen.contains(ident) {
            return;
        }
        let mut seen = seen.clone();
        seen.insert(ident.to_owned());
        let Some((kind, body)) = item_kind(item) else {
            return;
        };
        if kind == "use" {
            let used_id = id(&body["id"]);
            let edge = json!({
                "source": body["source"], "name": body["name"], "glob": body["is_glob"],
                "span": span(item), "target_definition": self.canonical(&used_id),
                "export_parent": path, "doc_hidden": hidden(item)
            });
            self.exports.merge(canonical_json(&edge, false), edge, &[]);
            if body["is_glob"] == true {
                if let Some(module) = self
                    .item(&used_id)
                    .and_then(|item| item["inner"].get("module"))
                {
                    for child in items(&module["items"]) {
                        self.descend(&id(child), path, &seen);
                    }
                } else {
                    self.missing.insert((used_id, format!("{path}::*")));
                }
            } else {
                self.walk(&used_id, &format!("{path}::{}", text(&body["name"])), &seen);
            }
            return;
        }
        self.register(ident, Some(path.to_owned()), "module_export", None);
        if kind == "module" {
            for child in items(&body["items"]) {
                self.descend(&id(child), path, &seen);
            }
        }
    }

    fn member(
        &mut self,
        ident: &str,
        owner: &str,
        kind: &str,
        force: bool,
        qualifier: Option<&Value>,
    ) {
        let Some(item) = self.item(ident) else {
            return;
        };
        if !local(Some(item)) || (item["visibility"] != "public" && !force) {
            return;
        }
        let mut ctx = json!({
            "owner": self.canonical(owner), "owner_span": self.item(owner).and_then(|item| item.get("span")),
            "member_kind": kind
        });
        if let Some(qualifier) = qualifier.and_then(Value::as_object) {
            ctx.as_object_mut().unwrap().extend(qualifier.clone());
        }
        let label = item["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .unwrap_or("<unnamed>");
        let paths = self.public.get(owner).cloned().unwrap_or_default();
        if paths.is_empty() {
            self.register(ident, None, "signature_member", Some(ctx));
        } else {
            for path in paths {
                let qualified_trait = qualifier
                    .and_then(|qualifier| qualifier["trait"].as_str())
                    .filter(|name| !name.is_empty());
                let path = if let Some(qualified_trait) = qualified_trait {
                    format!("<{path} as {qualified_trait}>::{label}")
                } else {
                    format!("{path}::{label}")
                };
                self.register(ident, Some(path), "member", Some(ctx.clone()));
            }
        }
    }

    fn signature_refs(value: &Value, output: &mut Vec<String>) {
        match value {
            Value::Object(values) => {
                if let Some(path) = values.get("resolved_path") {
                    output.push(id(&path["id"]));
                }
                if let Some(bound) = values.get("trait_bound") {
                    output.push(id(&bound["trait"]["id"]));
                }
                for value in values.values() {
                    Self::signature_refs(value, output);
                }
            }
            Value::Array(values) => {
                for value in values {
                    Self::signature_refs(value, output);
                }
            }
            _ => {}
        }
    }

    fn expand(&mut self) {
        while let Some(ident) = self.pending.pop_front() {
            let Some((kind, body)) = self.item(&ident).and_then(item_kind) else {
                continue;
            };
            if kind == "module" {
                continue;
            }
            if matches!(kind, "struct" | "union" | "enum" | "trait") {
                match kind {
                    "struct" => {
                        let shape = &body["kind"];
                        let fields = shape.get("tuple").unwrap_or(&shape["plain"]["fields"]);
                        for field in items(fields).iter().filter(|value| !value.is_null()) {
                            self.member(&id(field), &ident, "struct_field", false, None);
                        }
                    }
                    "union" => {
                        for field in items(&body["fields"]) {
                            self.member(&id(field), &ident, "union_field", false, None);
                        }
                    }
                    "enum" => {
                        for variant in items(&body["variants"]) {
                            self.member(&id(variant), &ident, "enum_variant", true, None);
                        }
                    }
                    "trait" => {
                        for member in items(&body["items"]) {
                            self.member(&id(member), &ident, "trait_member", true, None);
                        }
                    }
                    _ => unreachable!(),
                }
                for impl_id in items(&body["impls"]) {
                    let impl_id = id(impl_id);
                    let Some(implementation) = self.item(&impl_id) else {
                        self.missing
                            .insert((impl_id, format!("impl for {}", self.canonical(&ident))));
                        continue;
                    };
                    let implementation_body = &implementation["inner"]["impl"];
                    let skip = if implementation_body["is_synthetic"] == true {
                        Some("synthetic_impls")
                    } else if !implementation_body["blanket_impl"].is_null() {
                        Some("blanket_impls")
                    } else if !source(implementation).starts_with("metal/") {
                        Some("external_impls")
                    } else {
                        None
                    };
                    if let Some(skip) = skip {
                        if self.seen_impls.insert(impl_id.clone()) {
                            *self.skipped.entry(skip.to_owned()).or_default() += 1;
                        }
                        continue;
                    }
                    self.local_impls.insert(impl_id.clone());
                    let is_derived = derived(implementation);
                    let trait_path = (!implementation_body["trait"].is_null())
                        .then(|| self.render_path(&implementation_body["trait"]));
                    let qualifier = json!({
                        "trait": trait_path, "for_type": self.render(&implementation_body["for"]),
                        "impl_span": implementation.get("span"), "derived": is_derived
                    });
                    if let Some(trait_path) = &trait_path {
                        let mut ctx = qualifier.clone();
                        ctx["owner"] = json!(self.canonical(&ident));
                        let mut paths: Vec<Option<String>> = self
                            .public
                            .get(&ident)
                            .into_iter()
                            .flatten()
                            .map(|path| Some(format!("<{path} as {trait_path}>")))
                            .collect();
                        if paths.is_empty() {
                            paths.push(None);
                        }
                        for path in paths {
                            self.register(
                                &impl_id,
                                path,
                                if is_derived {
                                    "derived_impl"
                                } else {
                                    "trait_impl"
                                },
                                Some(ctx.clone()),
                            );
                        }
                    }
                    for member in items(&implementation_body["items"]) {
                        self.member(
                            &id(member),
                            &ident,
                            if trait_path.is_some() {
                                "trait_impl_member"
                            } else {
                                "inherent_member"
                            },
                            trait_path.is_some(),
                            Some(&qualifier),
                        );
                    }
                }
            } else if kind == "variant" {
                let shape = &body["kind"];
                let fields = shape.get("tuple").unwrap_or(&shape["struct"]["fields"]);
                for field in items(fields).iter().filter(|value| !value.is_null()) {
                    self.member(&id(field), &ident, "variant_field", true, None);
                }
            } else if kind == "type_alias" {
                if let Some(path) = body["type"].get("resolved_path") {
                    let alias_target = id(&path["id"]);
                    if local(self.item(&alias_target)) {
                        for alias in self.public.get(&ident).cloned().unwrap_or_default() {
                            self.register(&alias_target, Some(alias), "type_alias_target", None);
                        }
                    }
                }
            }
            if kind != "impl" {
                let mut references = Vec::new();
                Self::signature_refs(body, &mut references);
                for reference in references {
                    let referenced = self.item(&reference);
                    if local(referenced)
                        && referenced
                            .and_then(item_kind)
                            .is_some_and(|(kind, _)| !matches!(kind, "module" | "use" | "impl"))
                    {
                        self.register(&reference, None, "signature", None);
                    }
                }
            }
        }
    }

    // Public traits can have local generic/primitive implementations not
    // attached to any struct's impl list. Preserve the original second pass.
    fn local_trait_implementations(&mut self) {
        for (impl_id, implementation) in self.index {
            let Some(body) = implementation["inner"].get("impl") else {
                continue;
            };
            if !source(implementation).starts_with("metal/")
                || body["is_synthetic"] == true
                || body["trait"].is_null()
                || self.exposure.contains_key(impl_id)
            {
                continue;
            }
            let trait_id = id(&body["trait"]["id"]);
            let for_id = body["for"]["resolved_path"]
                .get("id")
                .map(id)
                .unwrap_or_default();
            if !self.exposure.contains_key(&trait_id) && !self.exposure.contains_key(&for_id) {
                continue;
            }
            let trait_path = self.render_path(&body["trait"]);
            let for_type = self.render(&body["for"]);
            let ctx = json!({
                "owner": for_type, "trait": trait_path, "for_type": for_type,
                "impl_span": implementation.get("span"), "derived": derived(implementation)
            });
            self.register(
                impl_id,
                Some(format!("<{for_type} as {trait_path}>")),
                "local_trait_implementation",
                Some(ctx.clone()),
            );
            self.local_impls.insert(impl_id.clone());
            for member in items(&body["items"]) {
                let member_id = id(member);
                if let Some(member) = self.item(&member_id).filter(|member| local(Some(member))) {
                    let mut member_ctx = ctx.clone();
                    member_ctx["member_kind"] = json!("trait_impl_member");
                    self.register(
                        &member_id,
                        Some(format!(
                            "<{for_type} as {trait_path}>::{}",
                            text(&member["name"])
                        )),
                        "local_trait_implementation_member",
                        Some(member_ctx),
                    );
                }
            }
        }
    }

    fn finish(&self, target: &str, merged: &mut Aggregate) -> Value {
        let mut counts = BTreeMap::<String, usize>::new();
        for ident in &self.exposure_order {
            let item = self.item(ident).unwrap();
            let (kind, _) = item_kind(item).unwrap();
            let ctx = self
                .context
                .get(ident)
                .cloned()
                .unwrap_or_else(|| json!({}));
            let item_span = span(item);
            let name = item["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    format!(
                        "{} as {}",
                        text(&ctx["for_type"]),
                        ctx.get("trait").map(id).unwrap_or_default()
                    )
                });
            let mut origin = json!({
                "file": item_span.get("filename"), "begin": item_span.get("begin"), "end": item_span.get("end"),
                "kind": kind, "name": name
            });
            for key in ["owner", "trait", "for_type"] {
                if let Some(value) = ctx.get(key) {
                    origin[key] = value.clone();
                }
            }
            let key = hash(canonical_json(&origin, false).as_bytes())[..16].to_owned();
            let row = json!({
                "id": key, "name": name, "kind": kind, "source": item_span, "definition_path": self.canonical(ident),
                "context": ctx, "declared_visibility": item["visibility"],
                "public_paths": self.public.get(ident).cloned().unwrap_or_default(), "targets": [target],
                "exposure": self.exposure[ident], "doc_hidden": hidden(item)
            });
            merged.merge(key, row, &["public_paths", "targets", "exposure"]);
            *counts.entry(kind.to_owned()).or_default() += 1;
        }
        json!({
            "target": target, "enumerated_definitions_and_members": self.exposure.len(),
            "by_rustdoc_kind": counts, "local_impls_observed": self.local_impls.len(),
            "excluded_inherited_impls": self.skipped,
            "unresolved": self.missing.iter().map(|(id, path)| json!([id, path])).collect::<Vec<_>>()
        })
    }
}

fn location_order(left: &Value, right: &Value, field: &str) -> Ordering {
    let begin = |row: &Value| {
        items(&row[field]["begin"])
            .iter()
            .map(|value| value.as_u64().unwrap_or(0))
            .collect::<Vec<_>>()
    };
    text(&left[field]["filename"])
        .cmp(text(&right[field]["filename"]))
        .then_with(|| begin(left).cmp(&begin(right)))
}

/// Read each JSON view in filename order and return the merged public census.
pub fn extract(input_dir: &Path) -> Result<Value, String> {
    let entries = fs::read_dir(input_dir)
        .map_err(|error| format!("read {}: {error}", input_dir.display()))?;
    let mut paths = Vec::new();
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            paths.push(path);
        }
    }
    paths.sort();
    let mut merged = Aggregate::default();
    let mut exports = Aggregate::default();
    let mut inputs = Vec::new();
    let mut coverage = Vec::new();
    for path in paths {
        let bytes = fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
        let doc: Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("parse {}: {error}", path.display()))?;
        let index = doc["index"]
            .as_object()
            .ok_or_else(|| format!("{}: missing rustdoc index", path.display()))?;
        let names = doc["paths"]
            .as_object()
            .ok_or_else(|| format!("{}: missing rustdoc paths", path.display()))?;
        let target = doc["target"]["triple"]
            .as_str()
            .ok_or_else(|| format!("{}: missing target triple", path.display()))?;
        let root = doc
            .get("root")
            .ok_or_else(|| format!("{}: missing root item", path.display()))?;
        inputs.push(json!({
            "file": path.file_name().and_then(|name| name.to_str()).ok_or_else(|| format!("{}: non-UTF-8 filename", path.display()))?,
            "sha256": hash(&bytes), "target": target, "format_version": doc["format_version"], "includes_private": doc["includes_private"]
        }));
        let mut view = View::new(index, names);
        view.walk(&id(root), "metal", &BTreeSet::new());
        view.expand();
        view.local_trait_implementations();
        coverage.push(view.finish(target, &mut merged));
        for mut edge in view.exports.rows {
            let key = canonical_json(&edge, false);
            edge["targets"] = json!([target]);
            exports.merge(key, edge, &["targets"]);
        }
    }
    // Stable sorting preserves first-view/discovery order for equal keys,
    // including declarations with cfg-specific owners at one source location.
    merged.rows.sort_by(|left, right| {
        location_order(left, right, "source")
            .then_with(|| text(&left["kind"]).cmp(text(&right["kind"])))
            .then_with(|| text(&left["name"]).cmp(text(&right["name"])))
    });
    exports.rows.sort_by(|left, right| {
        location_order(left, right, "span")
            .then_with(|| text(&left["name"]).cmp(text(&right["name"])))
    });
    Ok(
        json!({ "schema": 1, "inputs": inputs, "coverage": coverage, "definitions": merged.rows, "reexports": exports.rows }),
    )
}
