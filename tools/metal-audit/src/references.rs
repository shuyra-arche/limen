//! Conservative source dependencies for the rustdoc inventory.
//!
//! This is not a Rust call graph. Only explicit paths, scoped imports and
//! declared trait implementations produce evidence. Receiver methods, field
//! access, glob expansion and cfg evaluation are not inferred.

use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug)]
struct Token {
    word: String,
    /// Unicode scalar offset, matching the original inventory's columns.
    position: usize,
}

#[derive(Debug)]
struct Import {
    parts: Vec<String>,
    alias: String,
    token: usize,
    scope: isize,
    end: usize,
    kind: &'static str,
}

struct ResolvedImport {
    import: Import,
    qualified: String,
}

#[derive(Clone)]
struct Evidence {
    file: String,
    line: usize,
    column: usize,
    kind: &'static str,
    qualified_path: String,
    snippet: String,
}

type EvidenceKey = (String, usize, usize, &'static str, String);

#[derive(Default)]
struct EvidenceSet {
    seen: HashSet<EvidenceKey>,
    /// Preserve insertion order for equal stable-sort keys.
    items: Vec<Evidence>,
}

fn starts(chars: &[char], at: usize, wanted: &[char]) -> bool {
    chars.get(at..at + wanted.len()) == Some(wanted)
}

fn blank(chars: &mut [char], start: usize, end: usize) {
    for c in &mut chars[start..end] {
        if *c != '\n' {
            *c = ' ';
        }
    }
}

fn raw_string(chars: &[char], at: usize) -> Option<(usize, usize)> {
    let mut end = if starts(chars, at, &['b', 'r']) || starts(chars, at, &['c', 'r']) {
        at + 2
    } else if chars.get(at) == Some(&'r') {
        at + 1
    } else {
        return None;
    };
    let hashes_start = end;
    while chars.get(end) == Some(&'#') {
        end += 1;
    }
    (chars.get(end) == Some(&'"')).then_some((end + 1, end - hashes_start))
}

fn mask_comments_strings(text: &str) -> Vec<char> {
    let original: Vec<char> = text.chars().collect();
    let mut masked = original.clone();
    let n = original.len();
    let mut i = 0;
    while i < n {
        let end = if starts(&original, i, &['/', '/']) {
            original[i..]
                .iter()
                .position(|c| *c == '\n')
                .map_or(n, |offset| i + offset)
        } else if starts(&original, i, &['/', '*']) {
            let (mut j, mut depth) = (i + 2, 1);
            while j < n && depth != 0 {
                if starts(&original, j, &['/', '*']) {
                    depth += 1;
                    j += 2;
                } else if starts(&original, j, &['*', '/']) {
                    depth -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            j
        } else if let Some((content, hashes)) = raw_string(&original, i) {
            let mut j = content;
            let mut end = n;
            while j < n {
                if original[j] == '"'
                    && original
                        .get(j + 1..j + 1 + hashes)
                        .is_some_and(|tail| tail.iter().all(|c| *c == '#'))
                {
                    end = j + 1 + hashes;
                    break;
                }
                j += 1;
            }
            end
        } else if original[i] == '"' {
            let mut j = i + 1;
            while j < n {
                if original[j] == '\\' {
                    j += 2;
                } else if original[j] == '"' {
                    j += 1;
                    break;
                } else {
                    j += 1;
                }
            }
            j.min(n)
        } else if original[i] == '\'' {
            if original.get(i + 1) == Some(&'\\')
                && original.get(i + 2).is_some_and(|c| *c != '\n')
                && original.get(i + 3) == Some(&'\'')
            {
                i + 4
            } else if original
                .get(i + 1)
                .is_some_and(|c| !matches!(c, '\'' | '\\' | '\n'))
                && original.get(i + 2) == Some(&'\'')
            {
                i + 3
            } else {
                i += 1;
                continue;
            }
        } else {
            i += 1;
            continue;
        };
        blank(&mut masked, i, end);
        i = end;
    }
    masked
}

fn whitespace(c: char) -> bool {
    // Python's Unicode whitespace additionally includes these separators.
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

fn identifier_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn ascii_identifier(word: &str) -> bool {
    let mut chars = word.chars();
    chars.next().is_some_and(identifier_start)
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn identifier(word: &str) -> bool {
    word == "$crate" || ascii_identifier(word)
}

fn tokenize(chars: &[char]) -> Vec<Token> {
    let mut result = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if whitespace(chars[i]) {
            i += 1;
            continue;
        }
        let start = i;
        if starts(chars, i, &['$', 'c', 'r', 'a', 't', 'e']) {
            i += 6;
        } else if identifier_start(chars[i]) {
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
        } else if starts(chars, i, &[':', ':']) || starts(chars, i, &['-', '>']) {
            i += 2;
        } else {
            i += 1;
        }
        result.push(Token {
            word: chars[start..i].iter().collect(),
            position: start,
        });
    }
    result
}

type ImportLeaf = (Vec<String>, String, usize);

fn import_group(
    tree: &[Token],
    cursor: &mut usize,
    prefix: &[String],
    leaves: &mut Vec<ImportLeaf>,
) {
    while *cursor < tree.len() {
        match tree[*cursor].word.as_str() {
            "}" => {
                *cursor += 1;
                return;
            }
            "," => {
                *cursor += 1;
                continue;
            }
            _ => {}
        }
        let mut path = prefix.to_vec();
        if tree[*cursor].word == "{" {
            *cursor += 1;
            import_group(tree, cursor, &path, leaves);
            continue;
        }
        while *cursor < tree.len() {
            let word = &tree[*cursor].word;
            if word == "{" {
                *cursor += 1;
                import_group(tree, cursor, &path, leaves);
                break;
            }
            if word == "*" {
                *cursor += 1;
                leaves.push((path, "*".into(), *cursor - 1));
                break;
            }
            if !identifier(word) {
                *cursor += 1;
                break;
            }
            path.push(word.clone());
            *cursor += 1;
            if *cursor < tree.len() && tree[*cursor].word == "::" {
                *cursor += 1;
                continue;
            }
            let mut alias = path.last().unwrap().clone();
            let leaf_token = *cursor - 1;
            if *cursor < tree.len() && tree[*cursor].word == "as" {
                *cursor += 1;
                if *cursor < tree.len() {
                    alias = tree[*cursor].word.clone();
                    *cursor += 1;
                }
            }
            if path.last().is_some_and(|part| part == "self") {
                path.pop();
                if alias == "self" {
                    if let Some(last) = path.last() {
                        alias = last.clone();
                    }
                }
            }
            leaves.push((path, alias, leaf_token));
            break;
        }
        if *cursor < tree.len() && tree[*cursor].word == "," {
            *cursor += 1;
        }
    }
}

fn imports(
    tokens: &[Token],
    scope_of: &[isize],
    close_at: &HashMap<isize, usize>,
) -> (Vec<Import>, Vec<bool>) {
    let mut result = Vec::new();
    let mut use_tokens = vec![false; tokens.len()];
    for (start, token) in tokens.iter().enumerate() {
        if token.word != "use" {
            continue;
        }
        let mut end = start + 1;
        while end < tokens.len() && tokens[end].word != ";" {
            end += 1;
        }
        if end == tokens.len() {
            continue;
        }
        use_tokens[start..=end].fill(true);
        let tree = &tokens[start + 1..end];
        let mut leaves = Vec::new();
        import_group(tree, &mut 0, &[], &mut leaves);
        let scope = scope_of[start];
        let scope_end = close_at.get(&scope).copied().unwrap_or(tokens.len());
        let public = start > 0 && tokens[start - 1].word == "pub";
        for (parts, alias, leaf_token) in leaves {
            if !parts.is_empty() {
                result.push(Import {
                    parts,
                    alias,
                    token: start + 1 + leaf_token,
                    scope,
                    end: scope_end,
                    kind: if public { "reexport" } else { "import" },
                });
            }
        }
    }
    (result, use_tokens)
}

fn normalize(
    parts: &[String],
    at: usize,
    common: bool,
    resolved: &[ResolvedImport],
) -> Option<String> {
    match parts.first()?.as_str() {
        "metal" => return Some(parts.join("::")),
        "crate" | "$crate" => return common.then(|| format!("metal::{}", parts[1..].join("::"))),
        _ => {}
    }
    let candidates: Vec<_> = resolved
        .iter()
        .filter(|u| u.import.alias == parts[0] && u.import.scope < at as isize && at < u.import.end)
        .collect();
    let nearest = candidates.iter().map(|u| u.import.scope).max()?;
    let names: BTreeSet<_> = candidates
        .iter()
        .filter(|u| u.import.scope == nearest)
        .map(|u| u.qualified.as_str())
        .collect();
    if names.len() != 1 {
        return None;
    }
    let mut result = names.first()?.to_string();
    if parts.len() > 1 {
        result.push_str("::");
        result.push_str(&parts[1..].join("::"));
    }
    Some(result)
}

fn source_lines(text: &str) -> Vec<String> {
    // Match the original splitlines, including Unicode line separators.
    let mut lines = Vec::new();
    let mut line = String::new();
    for c in text.chars() {
        if matches!(
            c,
            '\n' | '\r'
                | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            lines.push(std::mem::take(&mut line));
        } else {
            line.push(c);
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn scan_file(
    filename: &str,
    text: &str,
    by_path: &BTreeMap<String, BTreeSet<String>>,
    traits: &BTreeSet<String>,
    evidence: &mut BTreeMap<String, EvidenceSet>,
) {
    let tokens = tokenize(&mask_comments_strings(text));
    if tokens.is_empty() {
        return;
    }
    let mut line_starts = vec![0];
    line_starts.extend(
        text.chars()
            .enumerate()
            .filter_map(|(i, c)| (c == '\n').then_some(i + 1)),
    );
    let lines = source_lines(text);
    let mut scope_of = Vec::with_capacity(tokens.len());
    let mut close_at = HashMap::new();
    let mut stack = vec![-1];
    for (i, token) in tokens.iter().enumerate() {
        scope_of.push(*stack.last().unwrap());
        if token.word == "{" {
            stack.push(i as isize);
        } else if token.word == "}" && stack.len() > 1 {
            close_at.insert(stack.pop().unwrap(), i);
        }
    }
    let (mut pending, use_tokens) = imports(&tokens, &scope_of, &close_at);
    let common = filename.starts_with("metal/src/");
    let mut resolved = Vec::new();
    // Imports may themselves be written through another scoped import.
    for _ in 0..8 {
        let before = pending.len();
        let mut rest = Vec::new();
        for import in pending {
            if let Some(qualified) = normalize(&import.parts, import.token, common, &resolved) {
                resolved.push(ResolvedImport { import, qualified });
            } else {
                rest.push(import);
            }
        }
        if rest.len() == before {
            break;
        }
        pending = rest;
    }
    let mut record = |path: &str, at: usize, kind: &'static str| {
        let Some(ids) = by_path.get(path) else {
            return;
        };
        let position = tokens[at].position;
        let line = line_starts.partition_point(|start| *start <= position);
        let column = position - line_starts[line - 1] + 1;
        let item = Evidence {
            file: filename.to_string(),
            line,
            column,
            kind,
            qualified_path: path.to_string(),
            snippet: lines[line - 1].trim_matches(whitespace).to_string(),
        };
        let key = (filename.to_string(), line, column, kind, path.to_string());
        for id in ids {
            let found = evidence.entry(id.clone()).or_default();
            if found.seen.insert(key.clone()) {
                found.items.push(item.clone());
            }
        }
    };
    for u in &resolved {
        record(&u.qualified, u.import.token, u.import.kind);
    }
    // A path must contain ::. Unqualified names do not establish a dependency.
    for (i, token) in tokens.iter().enumerate() {
        if use_tokens[i] || !identifier(&token.word) {
            continue;
        }
        if i > 0 && tokens[i - 1].word == "::" {
            continue;
        }
        let mut parts = vec![token.word.clone()];
        let mut j = i + 1;
        while j < tokens.len() && tokens[j].word == "::" {
            j += 1;
            if j < tokens.len() && tokens[j].word == "<" {
                let mut depth = 0;
                while j < tokens.len() {
                    if tokens[j].word == "<" {
                        depth += 1;
                    } else if tokens[j].word == ">" {
                        depth -= 1;
                        if depth == 0 {
                            j += 1;
                            break;
                        }
                    }
                    j += 1;
                }
                if j < tokens.len() && tokens[j].word == "::" {
                    j += 1;
                } else {
                    break;
                }
            }
            if j < tokens.len() && identifier(&tokens[j].word) {
                parts.push(tokens[j].word.clone());
                j += 1;
            } else {
                break;
            }
        }
        if parts.len() < 2 {
            continue;
        }
        let Some(path) = normalize(&parts, i, common, &resolved) else {
            continue;
        };
        let segments: Vec<_> = path.split("::").collect();
        for n in 2..=segments.len() {
            record(
                &segments[..n].join("::"),
                i,
                if n == segments.len() {
                    "qualified_path"
                } else {
                    "qualified_prefix"
                },
            );
        }
    }
    // Only the actual trait after an impl's generic parameters is matched.
    // Immediate declared members are implementations, not inferred calls.
    for (i, token) in tokens.iter().enumerate() {
        if token.word != "impl" {
            continue;
        }
        let (mut j, mut angles) = (i + 1, 0_i32);
        while j < tokens.len() {
            match tokens[j].word.as_str() {
                "<" => angles += 1,
                ">" => angles = (angles - 1).max(0),
                "{" if angles == 0 => break,
                _ => {}
            }
            j += 1;
        }
        let Some(&end) = close_at.get(&(j as isize)) else {
            continue;
        };
        if !tokens[i + 1..j].iter().any(|t| t.word == "for") {
            continue;
        }
        let mut k = i + 1;
        if k < j && tokens[k].word == "<" {
            let mut depth = 0;
            while k < j {
                if tokens[k].word == "<" {
                    depth += 1;
                } else if tokens[k].word == ">" {
                    depth -= 1;
                    if depth == 0 {
                        k += 1;
                        break;
                    }
                }
                k += 1;
            }
        }
        if k < j && tokens[k].word == "!" {
            k += 1;
        }
        let start = k;
        let mut parts = Vec::new();
        while k < j && identifier(&tokens[k].word) {
            parts.push(tokens[k].word.clone());
            k += 1;
            if k < j && tokens[k].word == "::" {
                k += 1;
            } else {
                break;
            }
        }
        let Some(trait_path) = normalize(&parts, start, common, &resolved) else {
            continue;
        };
        if !traits.contains(&trait_path) {
            continue;
        }
        record(&trait_path, i, "trait_implementation");
        for k in j + 1..end {
            if scope_of[k] != j as isize {
                continue;
            }
            if matches!(tokens[k].word.as_str(), "fn" | "type" | "const") && k + 1 < tokens.len() {
                let name = &tokens[k + 1].word;
                if identifier(name) {
                    record(
                        &format!("{trait_path}::{name}"),
                        k + 1,
                        "trait_member_implementation",
                    );
                }
            }
        }
    }
}

/// Scan tracked Rust sources and return the complete reference-file schema.
pub fn scan(root: &Path, inventory: &Value) -> Result<Value, String> {
    let definitions = inventory["definitions"]
        .as_array()
        .ok_or("inventory definitions must be an array")?;
    let mut by_path: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut traits = BTreeSet::new();
    for row in definitions {
        let kind = row["kind"].as_str().ok_or("definition kind is missing")?;
        if kind == "struct_field" {
            continue;
        }
        let id = row["id"].as_str().ok_or("definition id is missing")?;
        let mut paths: Vec<&str> = row["public_paths"]
            .as_array()
            .map(|paths| paths.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if let Some(path) = row["definition_path"]
            .as_str()
            .filter(|s| s.starts_with("metal::"))
        {
            paths.push(path);
        }
        for path in paths {
            if path
                .strip_prefix("metal::")
                .is_some_and(|rest| rest.split("::").all(ascii_identifier))
            {
                by_path.entry(path.into()).or_default().insert(id.into());
                if kind == "trait" {
                    traits.insert(path.to_string());
                }
            }
        }
    }
    let output = Command::new("git")
        .args(["ls-files", "--", "*.rs"])
        .current_dir(root)
        .output()
        .map_err(|e| format!("list Rust sources in {}: {e}", root.display()))?;
    if !output.status.success() {
        return Err(format!(
            "git ls-files failed in {}: {}",
            root.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let filenames = String::from_utf8(output.stdout)
        .map_err(|e| format!("git source listing is not UTF-8: {e}"))?;
    let mut evidence = BTreeMap::new();
    for filename in filenames.lines() {
        let path = root.join(filename);
        let text =
            fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        // Match text-mode universal newline conversion before locating tokens.
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        scan_file(filename, &text, &by_path, &traits, &mut evidence);
    }
    let mut references = Map::new();
    for (id, mut found) in evidence {
        found.items.sort_by(|a, b| {
            (&a.file, a.line, a.column, a.kind).cmp(&(&b.file, b.line, b.column, b.kind))
        });
        let values = found
            .items
            .into_iter()
            .map(|item| {
                json!({
                    "file": item.file, "line": item.line, "column": item.column, "kind": item.kind,
                    "qualified_path": item.qualified_path, "snippet": item.snippet,
                })
            })
            .collect();
        references.insert(id, Value::Array(values));
    }
    Ok(json!({
        "schema": 1,
        "method": "conservative syntactic references; not a call graph",
        "references": references,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masking_preserves_unicode_columns_and_ignores_literals() {
        let text = "/* 界 /* nested */ */ r##\"metal::hidden\"## '字' metal::Visible";
        let tokens = tokenize(&mask_comments_strings(text));
        assert_eq!(
            tokens.iter().map(|t| t.word.as_str()).collect::<Vec<_>>(),
            ["metal", "::", "Visible"]
        );
        let byte = text.rfind("metal::Visible").unwrap();
        assert_eq!(tokens[0].position, text[..byte].chars().count());
        assert_ne!(tokens[0].position, byte);
    }

    #[test]
    fn scoped_imports_and_trait_members_do_not_infer_receiver_calls() {
        let by_path = BTreeMap::from([
            ("metal::Provider".into(), BTreeSet::from(["trait".into()])),
            (
                "metal::Provider::read".into(),
                BTreeSet::from(["method".into()]),
            ),
            ("metal::Other".into(), BTreeSet::from(["other".into()])),
        ]);
        let traits = BTreeSet::from(["metal::Provider".into()]);
        let text = "use metal::Provider as P;\nimpl<T: metal::Other> P for T { fn read(&self) { self.read(); } }\nfn consumer() { use metal::Other as P; P::missing(); }";
        let mut found = BTreeMap::new();
        scan_file("server/src/example.rs", text, &by_path, &traits, &mut found);
        let methods = &found["method"].items;
        assert_eq!(methods.len(), 1);
        assert_eq!(methods[0].kind, "trait_member_implementation");
        assert_eq!(methods[0].line, 2);
        assert!(
            found["trait"]
                .items
                .iter()
                .any(|e| e.kind == "trait_implementation")
        );
        assert!(
            !found["other"]
                .items
                .iter()
                .any(|e| e.kind == "trait_implementation")
        );
    }
}
