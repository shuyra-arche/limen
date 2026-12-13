#!/usr/bin/env python3
"""Write the bounded Model/Module/PCI index and manifest from shared extraction."""
import argparse
import collections
import csv
import json
from pathlib import Path


def role(path):
    if path.startswith('server/src/'):
        return 'Server'
    if path.startswith('metal/platform/src/'):
        return 'Platform'
    if path.startswith(('metal/aarch64/src/', 'metal/x86_64/src/', 'metal/riscv64/')) and '/tests/' not in path:
        return 'Backend'
    if '/benches/' in path:
        return 'Bench'
    if path.startswith('verify/processor/'):
        return 'IndependentGuest'
    if path.startswith('verify/image/'):
        return 'Image'
    if '/tests/' in path:
        return 'Test'
    if path.startswith('metal/src/'):
        return 'MetalInternal'
    return 'OtherSource'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('inventory', type=Path)
    parser.add_argument('references', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    inventory = json.loads(args.inventory.read_text())
    references = json.loads(args.references.read_text())['references']
    rows = [row for row in inventory['definitions'] if row['source'].get('filename', '').startswith(
        ('metal/src/model/', 'metal/src/module/', 'metal/src/pci/'))]
    edges = [edge for edge in inventory['reexports'] if edge['span']['filename'].startswith(
        ('metal/src/model/', 'metal/src/module/', 'metal/src/pci/'))]
    assert len({row['id'] for row in rows}) == len(rows)
    with args.output.open('w', newline='') as stream:
        writer = csv.writer(stream, delimiter='\t', lineterminator='\n')
        writer.writerow(['id', 'family', 'kind', 'definition', 'source', 'targets',
                         'public_paths', 'reference_roles', 'reference_count',
                         'reference_examples', 'evidence_limit'])
        for row in rows:
            source = row['source']
            refs = references.get(row['id'], [])
            external = [ref for ref in refs if role(ref['file']) != 'MetalInternal']
            examples = []
            for ref in external:
                item = f"{ref['file']}:{ref['line']}:{ref['kind']}"
                if item not in examples:
                    examples.append(item)
                if len(examples) == 4:
                    break
            writer.writerow([
                row['id'], source['filename'].split('/')[2], row['kind'],
                row['name'] if row['definition_path'] in ('<anonymous>', row['name']) else row['definition_path'],
                f"{source['filename']}:{source['begin'][0]}", ','.join(row['targets']),
                ';'.join(row['public_paths']), ','.join(sorted({role(ref['file']) for ref in external})),
                len(external), ';'.join(examples),
                'syntactic reference; not receiver dispatch' if external else 'no resolved external reference; not unused proof',
            ])
    metadata = {
        'schema': 1,
        'source_revision': '8576b512222f54c6ca37c1b21f3bd69a78d75430',
        'source_tree': '8bf95706297931ba49ff9becaffa6ba1a48124b0',
        'definition_rows': len(rows),
        'inputs': inventory['inputs'],
        'recorded_compiler_views': inventory['coverage'],
        'definitions_by_target': dict(sorted(collections.Counter(
            target for row in rows for target in row['targets']).items())),
        'reexports_by_target': dict(sorted(collections.Counter(
            target for edge in edges for target in edge['targets']).items())),
        'reexport_edges': len(edges),
        'reexports': edges,
    }
    args.output.with_suffix('.json').write_text(json.dumps(metadata, indent=2) + '\n')
    print(json.dumps({'definitions': len(rows), 'reexports': len(edges), 'families': dict(collections.Counter(
        row['source']['filename'].split('/')[2] for row in rows)),
        'with_external_reference': sum(any(role(ref['file']) != 'MetalInternal'
            for ref in references.get(row['id'], [])) for row in rows)}))


if __name__ == '__main__':
    main()
