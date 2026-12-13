#!/usr/bin/env python3
"""Enumerate rustdoc JSON exports and members; never infer leaf-name callers.

Locally derived impls are retained, while inherited core blanket/synthetic
impls are counted separately. No compilation or network access is performed.
"""
import argparse
import collections
import hashlib
import json
from pathlib import Path


def extract(paths):
    merged, exports, coverage, inputs = {}, {}, [], []
    for filename in paths:
        raw = Path(filename).read_bytes()
        doc = json.loads(raw)
        index, names, target = doc['index'], doc['paths'], doc['target']['triple']
        inputs.append({'file': Path(filename).name, 'sha256': hashlib.sha256(raw).hexdigest(),
                       'target': target, 'format_version': doc['format_version'],
                       'includes_private': doc['includes_private']})
        public, exposure, context = collections.defaultdict(set), collections.defaultdict(set), {}
        pending, skipped = collections.deque(), collections.Counter()
        seen_impls, local_impls, missing = set(), set(), set()

        def item(ident):
            return index.get(str(ident))

        def local(it):
            return it and it['crate_id'] == 0

        def source(it):
            return (it.get('span') or {}).get('filename', '')

        def canonical(ident):
            named = names.get(str(ident))
            if named:
                return '::'.join(named['path'])
            it = item(ident)
            return (it.get('name') or '<anonymous>') if it else '<external>'

        def normalized(v):
            if isinstance(v, list):
                return [normalized(x) for x in v]
            if isinstance(v, dict):
                return {k: (canonical(x) if k == 'id' else normalized(x)) for k, x in v.items()}
            return v

        def render(v):
            if v is None:
                return ''
            if 'resolved_path' in v:
                return render_path(v['resolved_path'])
            if 'generic' in v or 'primitive' in v:
                return v.get('generic', v.get('primitive'))
            if 'borrowed_ref' in v:
                r = v['borrowed_ref']
                return '&' + ('mut ' if r['is_mutable'] else '') + render(r['type'])
            if 'tuple' in v:
                return '(' + ', '.join(render(x) for x in v['tuple']) + ')'
            return json.dumps(normalized(v), sort_keys=True, separators=(',', ':'))

        def render_path(p):
            text, args = canonical(p['id']), p.get('args') or {}
            if 'angle_bracketed' in args:
                parts = [render(a['type']) if 'type' in a else a['lifetime'] if 'lifetime' in a
                         else json.dumps(normalized(a), sort_keys=True, separators=(',', ':'))
                         for a in args['angle_bracketed']['args']]
                if parts:
                    text += '<' + ', '.join(parts) + '>'
            return text

        def register(ident, path=None, reason='module_export', ctx=None):
            if not local(item(ident)):
                return
            ident = str(ident)
            first, changed = ident not in exposure, path is not None and path not in public[ident]
            if path is not None:
                public[ident].add(path)
            exposure[ident].add(reason)
            if ctx is not None:
                context[ident] = ctx
            if first or changed:
                pending.append(ident)

        def descend(ident, path, seen):
            it = item(ident)
            if it is None or it['visibility'] != 'public':
                return
            if 'use' in it['inner']:
                walk(ident, path, seen)
            elif it['name']:
                walk(ident, path + '::' + it['name'], seen)

        def walk(ident, path, seen):
            it = item(ident)
            if it is None:
                missing.add((str(ident), path))
                return
            if str(ident) in seen:
                return
            seen = seen | {str(ident)}
            kind, v = next(iter(it['inner'].items()))
            if kind == 'use':
                edge = {'source': v['source'], 'name': v['name'], 'glob': v['is_glob'],
                        'span': it.get('span') or {}, 'target_definition': canonical(v['id']),
                        'export_parent': path, 'doc_hidden': any('doc(hidden)' in str(a) or 'Doc(Hidden)' in str(a) for a in it['attrs'])}
                key = json.dumps(edge, sort_keys=True)
                exports.setdefault(key, {**edge, 'targets': set()})['targets'].add(target)
                if v['is_glob']:
                    used = item(v['id'])
                    if used and 'module' in used['inner']:
                        for c in used['inner']['module']['items']:
                            descend(c, path, seen)
                    else:
                        missing.add((str(v['id']), path + '::*'))
                else:
                    walk(v['id'], path + '::' + v['name'], seen)
                return
            register(ident, path)
            if kind == 'module':
                for c in v['items']:
                    descend(c, path, seen)

        def member(ident, owner, kind, force=False, qualifier=None):
            it = item(ident)
            if not local(it) or (it['visibility'] != 'public' and not force):
                return
            ctx = {'owner': canonical(owner), 'owner_span': item(owner).get('span'),
                   'member_kind': kind, **(qualifier or {})}
            label = it['name'] or '<unnamed>'
            owner_paths = public[str(owner)]
            if owner_paths:
                for p in tuple(owner_paths):
                    path = f"<{p} as {qualifier['trait']}>::{label}" if qualifier and qualifier.get('trait') else p + '::' + label
                    register(ident, path, 'member', ctx)
            else:
                register(ident, reason='signature_member', ctx=ctx)

        def refs(v):
            if isinstance(v, dict):
                if 'resolved_path' in v:
                    yield v['resolved_path']['id']
                if 'trait_bound' in v:
                    yield v['trait_bound']['trait']['id']
                for c in v.values():
                    yield from refs(c)
            elif isinstance(v, list):
                for c in v:
                    yield from refs(c)

        walk(doc['root'], 'metal', set())
        while pending:
            ident = pending.popleft()
            it = item(ident)
            kind, v = next(iter(it['inner'].items()))
            if kind == 'module':
                continue
            if kind in {'struct', 'union', 'enum', 'trait'}:
                if kind == 'struct':
                    shape = v['kind']
                    fs = shape.get('plain', {}).get('fields', []) if isinstance(shape, dict) else []
                    if isinstance(shape, dict) and 'tuple' in shape:
                        fs = [x for x in shape['tuple'] if x is not None]
                    for x in fs:
                        member(x, ident, 'struct_field')
                elif kind == 'union':
                    for x in v['fields']:
                        member(x, ident, 'union_field')
                elif kind == 'enum':
                    for x in v['variants']:
                        member(x, ident, 'enum_variant', True)
                elif kind == 'trait':
                    for x in v['items']:
                        member(x, ident, 'trait_member', True)
                for iid in v.get('impls', []):
                    imp = item(iid)
                    if imp is None:
                        missing.add((str(iid), 'impl for ' + canonical(ident)))
                        continue
                    iv = imp['inner']['impl']
                    skip = 'synthetic' if iv['is_synthetic'] else 'blanket' if iv['blanket_impl'] is not None else 'external' if not source(imp).startswith('metal/') else None
                    if skip:
                        if str(iid) not in seen_impls:
                            skipped[skip + '_impls'] += 1
                        seen_impls.add(str(iid))
                        continue
                    local_impls.add(str(iid))
                    derived = any('AutomaticallyDerived' in str(a) or 'automatically_derived' in str(a) for a in imp['attrs'])
                    trait = render_path(iv['trait']) if iv['trait'] else None
                    q = {'trait': trait, 'for_type': render(iv['for']), 'impl_span': imp.get('span'), 'derived': derived}
                    if trait:
                        for p in tuple(public[ident]) or [None]:
                            register(iid, f'<{p} as {trait}>' if p else None,
                                     'derived_impl' if derived else 'trait_impl', {'owner': canonical(ident), **q})
                    for mid in iv['items']:
                        member(mid, ident, 'trait_impl_member' if trait else 'inherent_member', trait is not None, q)
            elif kind == 'variant':
                shape = v['kind']
                if isinstance(shape, dict):
                    fs = shape.get('struct', {}).get('fields', [])
                    if 'tuple' in shape:
                        fs = [x for x in shape['tuple'] if x is not None]
                    for x in fs:
                        member(x, ident, 'variant_field', True)
            elif kind == 'type_alias' and 'resolved_path' in v['type']:
                aid = v['type']['resolved_path']['id']
                if local(item(aid)):
                    for alias in tuple(public[ident]):
                        register(aid, alias, 'type_alias_target')
            if kind != 'impl':
                for ref in refs(v):
                    ri = item(ref)
                    if local(ri) and next(iter(ri['inner'])) not in {'module', 'use', 'impl'}:
                        register(ref, reason='signature')
        # Public traits may have local generic/primitive implementations which
        # are not attached to any struct's `impls` list (e.g. TableFormat for F).
        # Enumerate these explicit declarations as implementation contracts.
        for iid, imp in index.items():
            if 'impl' not in imp['inner'] or not source(imp).startswith('metal/'):
                continue
            iv = imp['inner']['impl']
            if iv['is_synthetic'] or iv['trait'] is None or iid in exposure:
                continue
            tid = str(iv['trait']['id'])
            fid = str(iv['for'].get('resolved_path', {}).get('id', ''))
            if tid not in exposure and fid not in exposure:
                continue
            derived = any('AutomaticallyDerived' in str(a) or 'automatically_derived' in str(a) for a in imp['attrs'])
            trait, for_type = render_path(iv['trait']), render(iv['for'])
            ctx = {'owner': for_type, 'trait': trait, 'for_type': for_type,
                   'impl_span': imp.get('span'), 'derived': derived}
            register(iid, f'<{for_type} as {trait}>', 'local_trait_implementation', ctx)
            local_impls.add(str(iid))
            for mid in iv['items']:
                mi = item(mid)
                if local(mi):
                    register(mid, f"<{for_type} as {trait}>::{mi['name']}", 'local_trait_implementation_member',
                             {**ctx, 'member_kind': 'trait_impl_member'})
        counts = collections.Counter()
        for ident, reasons in exposure.items():
            it = item(ident)
            kind = next(iter(it['inner']))
            ctx, span = context.get(ident, {}), it.get('span') or {}
            name = it['name'] or (ctx.get('for_type', '') + ' as ' + str(ctx.get('trait', '')))
            origin = {'file': span.get('filename'), 'begin': span.get('begin'), 'end': span.get('end'), 'kind': kind, 'name': name}
            origin.update({k: ctx[k] for k in ['owner', 'trait', 'for_type'] if k in ctx})
            key = hashlib.sha256(json.dumps(origin, sort_keys=True).encode()).hexdigest()[:16]
            row = merged.setdefault(key, {'id': key, 'name': name, 'kind': kind, 'source': span,
                'definition_path': canonical(ident), 'context': ctx, 'declared_visibility': it['visibility'], 'public_paths': set(),
                'targets': set(), 'exposure': set(), 'doc_hidden': any('Doc(Hidden)' in str(a) or 'doc(hidden)' in str(a) for a in it['attrs'])})
            row['public_paths'].update(public[ident]); row['targets'].add(target); row['exposure'].update(reasons)
            counts[kind] += 1
        coverage.append({'target': target, 'enumerated_definitions_and_members': len(exposure),
                         'by_rustdoc_kind': dict(sorted(counts.items())), 'local_impls_observed': len(local_impls),
                         'excluded_inherited_impls': dict(skipped), 'unresolved': sorted([list(x) for x in missing])})
    for row in merged.values():
        for f in ['public_paths', 'targets', 'exposure']:
            row[f] = sorted(row[f])
    for row in exports.values():
        row['targets'] = sorted(row['targets'])
    return {'schema': 1, 'inputs': inputs, 'coverage': coverage,
            'definitions': sorted(merged.values(), key=lambda r: (r['source'].get('filename', ''), r['source'].get('begin', []), r['kind'], r['name'])),
            'reexports': sorted(exports.values(), key=lambda r: (r['span'].get('filename', ''), r['span'].get('begin', []), r['name']))}


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('input_dir', type=Path); p.add_argument('output', type=Path)
    args = p.parse_args(); result = extract(sorted(args.input_dir.glob('*.json')))
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps({'definitions': len(result['definitions']), 'reexports': len(result['reexports']), 'coverage': result['coverage']}, ensure_ascii=False))
