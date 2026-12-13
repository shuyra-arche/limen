#!/usr/bin/env python3
"""Conservative source references for a rustdoc inventory, not a Rust call graph.

Only explicit qualified paths, scoped imports and trait implementations produce
symbol evidence. Receiver method/field names are deliberately not guessed.
"""
import argparse
import bisect
from collections import defaultdict
import json
from pathlib import Path
import re
import subprocess

TOKEN = re.compile(r'\$crate|[A-Za-z_][A-Za-z_0-9]*|::|->|[^\s]')
IDENT = re.compile(r'(?:\$crate|[A-Za-z_][A-Za-z_0-9]*)\Z')


def mask_comments_strings(text):
    chars = list(text)
    i, n = 0, len(chars)
    def blank(a, b):
        for p in range(a, b):
            if chars[p] != '\n':
                chars[p] = ' '
    while i < n:
        if text.startswith('//', i):
            end = text.find('\n', i)
            end = n if end < 0 else end
            blank(i, end); i = end
        elif text.startswith('/*', i):
            j, depth = i + 2, 1
            while j < n and depth:
                if text.startswith('/*', j): depth += 1; j += 2
                elif text.startswith('*/', j): depth -= 1; j += 2
                else: j += 1
            blank(i, j); i = j
        elif (m := re.match(r'(?:br|cr|r)(#*)"', text[i:])):
            ending = '"' + m.group(1)
            end = text.find(ending, i + len(m.group(0)))
            end = n if end < 0 else end + len(ending)
            blank(i, end); i = end
        elif text[i] == '"':
            j = i + 1
            while j < n:
                if text[j] == '\\': j += 2
                elif text[j] == '"': j += 1; break
                else: j += 1
            blank(i, min(j, n)); i = j
        elif text[i] == "'" and (m := re.match(r"'(?:\\.|[^'\\\n])'", text[i:])):
            end = i + len(m.group(0)); blank(i, end); i = end
        else:
            i += 1
    return ''.join(chars)


def imports(tokens, scope_of, close_at):
    """Yield leaves of nested use trees, retaining their lexical scope."""
    out, ranges = [], []
    for start, (word, pos) in enumerate(tokens):
        if word != 'use': continue
        end = start + 1
        while end < len(tokens) and tokens[end][0] != ';': end += 1
        if end == len(tokens): continue
        ranges.append((start, end))
        tree = [t[0] for t in tokens[start + 1:end]]
        cursor = 0
        leaves = []
        def group(prefix):
            nonlocal cursor
            while cursor < len(tree):
                if tree[cursor] == '}': cursor += 1; return
                if tree[cursor] == ',': cursor += 1; continue
                path = list(prefix)
                if tree[cursor] == '{':
                    cursor += 1; group(path); continue
                while cursor < len(tree):
                    word = tree[cursor]
                    if word == '{': cursor += 1; group(path); break
                    if word == '*':
                        cursor += 1; leaves.append((path, '*', cursor - 1)); break
                    if not IDENT.fullmatch(word):
                        cursor += 1; break
                    path.append(word); cursor += 1
                    if cursor < len(tree) and tree[cursor] == '::':
                        cursor += 1; continue
                    alias = path[-1]
                    leaf_token = cursor - 1
                    if cursor < len(tree) and tree[cursor] == 'as':
                        cursor += 1
                        if cursor < len(tree): alias = tree[cursor]; cursor += 1
                    if path[-1] == 'self':
                        path.pop()
                        if alias == 'self' and path: alias = path[-1]
                    leaves.append((path, alias, leaf_token)); break
                if cursor < len(tree) and tree[cursor] == ',': cursor += 1
        group([])
        scope = scope_of[start]
        scope_end = close_at.get(scope, len(tokens))
        public = start > 0 and tokens[start - 1][0] == 'pub'
        for parts, alias, leaf_token in leaves:
            if parts:
                out.append({'parts': parts, 'alias': alias, 'token': start + 1 + leaf_token,
                            'scope': scope, 'end': scope_end,
                            'kind': 'reexport' if public else 'import'})
    return out, ranges


def scan(root, definitions):
    """Return {definition_id: [evidence]}; all evidence is syntactic or impl evidence."""
    root = Path(root)
    by_path = defaultdict(set)
    traits = {}
    for row in definitions:
        if row['kind'] == 'struct_field':
            continue  # fields need receiver type resolution, never Type::field guesses
        paths = list(row.get('public_paths', []))
        canonical = row.get('definition_path', '')
        if canonical.startswith('metal::'): paths.append(canonical)
        for path in paths:
            if re.fullmatch(r'metal(?:::[A-Za-z_][A-Za-z_0-9]*)+', path):
                by_path[path].add(row['id'])
                if row['kind'] == 'trait': traits[path] = row['id']
    files = subprocess.check_output(['git', 'ls-files', '--', '*.rs'], cwd=root, text=True).splitlines()
    evidence = defaultdict(dict)
    for filename in files:
        text = (root / filename).read_text()
        clean = mask_comments_strings(text)
        tokens = [(m.group(), m.start()) for m in TOKEN.finditer(clean)]
        if not tokens: continue
        line_starts = [0] + [m.end() for m in re.finditer('\n', text)]
        lines = text.splitlines()
        scope_of, close_at, parent, stack = [], {}, {-1: -2}, [-1]
        for i, (word, _) in enumerate(tokens):
            scope_of.append(stack[-1])
            if word == '{': parent[i] = stack[-1]; stack.append(i)
            elif word == '}' and len(stack) > 1:
                close_at[stack.pop()] = i
        uses, use_ranges = imports(tokens, scope_of, close_at)
        use_tokens = set()
        for a, b in use_ranges: use_tokens.update(range(a, b + 1))
        common = filename.startswith('metal/src/')
        resolved = []
        def normalize(parts, at, trail=()):
            if not parts: return None
            if parts[0] == 'metal': return '::'.join(parts)
            if parts[0] in ('crate', '$crate'):
                return 'metal::' + '::'.join(parts[1:]) if common else None
            if parts[0] in trail: return None
            candidates = [u for u in resolved if u['alias'] == parts[0]
                          and u['scope'] < at < u['end']]
            if not candidates: return None
            nearest = max(u['scope'] for u in candidates)
            names = {u['qualified'] for u in candidates if u['scope'] == nearest}
            if len(names) != 1: return None
            return next(iter(names)) + ('::' + '::'.join(parts[1:]) if len(parts) > 1 else '')
        # Repeat to resolve an import written through another scoped import.
        pending = list(uses)
        for _ in range(8):
            rest = []
            for u in pending:
                path = normalize(u['parts'], u['token'])
                if path:
                    resolved.append(dict(u, qualified=path))
                else: rest.append(u)
            if len(rest) == len(pending): break
            pending = rest
        def record(path, at, kind):
            if path not in by_path: return
            pos = tokens[at][1]
            line = bisect.bisect_right(line_starts, pos)
            column = pos - line_starts[line - 1] + 1
            item = {'file': filename, 'line': line, 'column': column,
                    'kind': kind, 'qualified_path': path,
                    'snippet': lines[line - 1].strip()}
            key = (filename, line, column, kind, path)
            for ident in by_path[path]: evidence[ident][key] = item
        for u in resolved: record(u['qualified'], u['token'], u['kind'])
        # A path must contain ::; unqualified name matches are not evidence.
        paths_at = {}
        for i, (word, _) in enumerate(tokens):
            if i in use_tokens or not IDENT.fullmatch(word): continue
            if i > 0 and tokens[i - 1][0] == '::': continue
            parts, j = [word], i + 1
            while j < len(tokens) and tokens[j][0] == '::':
                j += 1
                if j < len(tokens) and tokens[j][0] == '<':
                    depth = 0
                    while j < len(tokens):
                        if tokens[j][0] == '<': depth += 1
                        elif tokens[j][0] == '>':
                            depth -= 1
                            if depth == 0: j += 1; break
                        j += 1
                    if j < len(tokens) and tokens[j][0] == '::': j += 1
                    else: break
                if j < len(tokens) and IDENT.fullmatch(tokens[j][0]):
                    parts.append(tokens[j][0]); j += 1
                else: break
            if len(parts) < 2: continue
            path = normalize(parts, i)
            if not path: continue
            paths_at[i] = path
            # Parent paths are explicit namespaces/types in the same expression.
            segments = path.split('::')
            for n in range(2, len(segments) + 1):
                prefix = '::'.join(segments[:n])
                record(prefix, i, 'qualified_path' if n == len(segments) else 'qualified_prefix')
        # Resolve explicit trait impl headers. Associate only immediate declared
        # members, not arbitrary same-named calls inside their method bodies.
        for i, (word, _) in enumerate(tokens):
            if word != 'impl': continue
            j, angles = i + 1, 0
            while j < len(tokens):
                value = tokens[j][0]
                if value == '<': angles += 1
                elif value == '>': angles = max(0, angles - 1)
                elif value == '{' and angles == 0: break
                j += 1
            if j == len(tokens) or j not in close_at: continue
            head = [t[0] for t in tokens[i + 1:j]]
            if 'for' not in head: continue
            k = i + 1
            if k < j and tokens[k][0] == '<':
                depth = 0
                while k < j:
                    if tokens[k][0] == '<': depth += 1
                    elif tokens[k][0] == '>':
                        depth -= 1
                        if depth == 0: k += 1; break
                    k += 1
            if k < j and tokens[k][0] == '!': k += 1
            start = k
            parts = []
            while k < j and IDENT.fullmatch(tokens[k][0]):
                parts.append(tokens[k][0]); k += 1
                if k < j and tokens[k][0] == '::': k += 1
                else: break
            trait_path = normalize(parts, start)
            if trait_path not in traits: continue
            record(trait_path, i, 'trait_implementation')
            for k in range(j + 1, close_at[j]):
                if scope_of[k] != j: continue
                if tokens[k][0] in ('fn', 'type', 'const') and k + 1 < len(tokens):
                    name = tokens[k + 1][0]
                    if IDENT.fullmatch(name):
                        record(trait_path + '::' + name, k + 1, 'trait_member_implementation')
    return {ident: sorted(items.values(), key=lambda x: (x['file'], x['line'], x['column'], x['kind']))
            for ident, items in evidence.items()}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('inventory', type=Path)
    parser.add_argument('--root', type=Path, default=Path(__file__).resolve().parents[2])
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    records = json.loads(args.inventory.read_text())['definitions']
    found = scan(args.root, records)
    args.output.write_text(json.dumps({'schema': 1, 'method': 'conservative syntactic references; not a call graph',
                                      'references': found}, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps({'definitions': len(records), 'with_references': len(found),
                      'references': sum(len(v) for v in found.values())}))
