#!/usr/bin/env python3
"""Create the bounded Memory/Description/Firmware/Boot export audit.

Consumes the shared rustdoc census and conservative reference index. Does not
compile code, mutate APIs, or classify unmatched receiver calls by leaf name.
"""
import argparse
import collections
import csv
import json
from pathlib import Path
import subprocess

DOMAINS = ('memory', 'description', 'firmware', 'boot')
TARGETS = {'x86_64-unknown-linux-gnu': 'H', 'riscv64gc-unknown-none-elf': 'R',
           'aarch64-unknown-uefi': 'A', 'x86_64-unknown-uefi': 'X'}
REFERENCE_CLASSES = {
 'P': 'Server / Backend / Platform reference or implementation observed',
 'T': 'test / bench / verification Image / independent Guest reference observed; no P role resolved',
 'C': 'only common Metal reference observed',
 'N': 'namespace-prefix navigation reference only',
 'U': 'no resolved reference; receiver dispatch and external caller closure pending',
}
ROLE_CODES = {'server': 'S', 'backend': 'B', 'platform': 'P', 'test': 'T',
              'bench': 'b', 'verification-image': 'I', 'independent-guest': 'G',
              'common-metal': 'M', 'other': 'O'}
EVIDENCE_CODES = {'qualified_path': 'Q', 'qualified_prefix': 'N', 'import': 'U',
                  'reexport': 'R', 'trait_implementation': 'I',
                  'trait_member_implementation': 'M', 'manual_typed_receiver_or_field': 'T'}
FAMILIES = {
 'boot': ('Boot handoff', 'consumer / assembly', 'Original Major, Image resident material and firmware descriptions',
          'Admission carries actual boot facts; MajorMaterial and limen_riscv_major supply resident material. The treaty has real cross-role uses.'),
 'acpi': ('ACPI descriptions', 'consumer', 'Description retaining the original ACPI table bytes',
          'Validated topology, PCI, interrupt and remapping descriptions do not grant MMIO, routing or device authority.'),
 'dtb': ('Device Tree descriptions', 'consumer', 'DeviceTree / NodeId retaining the original DTB bytes',
         'Nodes, properties, ranges and bindings preserve their original source; parsing is not hardware admission.'),
 'description-nav': ('Description navigation', 'navigation', 'Original description definitions', 'Aliases do not create a second description owner.'),
 'sbi': ('SBI services and transport', 'consumer / provider / assembly', 'Original SBI endpoint and each admitted service',
         'Transport is the Backend contract, Call binds the selected transport, and Hart/Timer/IPI services retain admitted relations.'),
 'psci': ('PSCI / SMCCC', 'consumer / provider', 'Original conduit, PSCI description and checked service',
          'Backend supplies native Smccc operations; description, required version and actual availability are separately checked.'),
 'uefi': ('UEFI Loader / map', 'consumer / assembly', 'Loader buffers, image and read access; FirmwareMap checked observation',
          'Public Loader fields carry trusted input, which still requires admission checks; public visibility is not hardware evidence.'),
 'firmware-map': ('Firmware memory use', 'consumer', 'Actual firmware map and its reader', 'MemoryUse describes a region; its actual memory owner retains allocation and reclaim responsibilities.'),
 'firmware-nav': ('Firmware navigation', 'navigation', 'Original firmware protocol definitions', 'Module paths do not assemble a global firmware service.'),
 'ram': ('Retained RAM access', 'consumer', 'Original mapping and its exclusive / retained borrow',
         'MappedRange / RetainedRange preserve original coordinates and retention. publish_image selects the Image writer; executing processors still owe local fetch synchronization.'),
 'register': ('Device windows and registers', 'consumer / provider / assembly', 'Original device mapping and register-effect owner',
              'RegisterRange is geometry; RegisterWindow retains mapping. DeviceBarrier is a Provider contract. limen_device_barrier remains defined under the access treaty as an assembly export.'),
 'publication': ('Executable RAM / cache publication', 'provider / assembly', 'Image-selected RAM-domain Provider and actual writer',
                 'Providers fulfill InstructionPublication / Publication safety contracts. PublicationSet is static call support, not completion evidence.'),
 'access-assembly': ('Access assembly', 'assembly', 'Final Image', 'Two writer/cache macros select static Providers; old root paths remain available.'),
 'command': ('Device commands', 'consumer / provider', 'Actual controller and original command', 'CommandControl admission, effect acknowledgement and retirement remain with the actual command owner.'),
 'mmu-assembly': ('MMU assembly', 'assembly', 'Final Image', 'Three translation macros bind original Providers without acquiring runtime installation or material ownership.'),
 'mmu-native': ('Native translation controls', 'provider / assembly', 'Original Processor translation controls and selected Backend',
                'Architecture controls, registers, operations and Maintenance describe actual operations and readback. Tables bind the original implementation.'),
 'mmu-format': ('Table format and material', 'consumer / provider', 'Original table node, TableFormat and actual TableMaterial Provider',
                'TableFormat describes per-level geometry. TableMaterial Providers include Server CellPage; Provider is not synonymous with ISA Backend.'),
 'mmu-descriptor': ('Fixed descriptor primitives', 'consumer / provider', 'Original 4 KiB table and protected descriptor',
                    'The 512-entry, 64-bit little-endian shape is this mechanism budget. LiveEntry grants neither edit nor retirement authority.'),
 'mmu-device': ('Device table format', 'provider', 'Original I/O format and controller binding',
                'device::Format permits 1-3 actual levels with at most 512 entries each. TreeBinding preserves root/requester/tag. This is separate from the CPU five-level budget.'),
 'mmu-binding': ('I/O binding protocol', 'consumer / provider', 'Original controller command, observation and outstanding operation',
                 'BindingControl distinguishes rejection, committed/unknown effects and original completion. It is a runtime protocol, not Image assembly.'),
 'mmu-external': ('External translation use', 'consumer / provider', 'Original requester, controller, tree and usage relation',
                  'SourceProvider / RequesterControl supply actual operations. Usage, Custody and Peer retain original relations, receipts and material.'),
 'mmu-layout': ('CPU runtime layout', 'consumer', 'Server builder and original layout material',
                'Server boot consumes Plan, Pages, Path and Processor slots. The internal name does not make them private; sharing, freeze and capacity obligations remain.'),
 'mmu-internal-control': ('CPU translation Provider binding', 'provider / assembly', 'Executing Processor / installation domain and its Provider',
                          'LocalTranslation supplies admission, observation, preparation and installation. InstallationSet selects operations without transferring LocalContext ownership.'),
 'mmu-internal-format': ('CPU format and encoding', 'consumer / provider', 'Original InternalFormat profile and DescriptorEncoding Provider',
                         'Server consumes InternalFormat to build trees; Backend supplies encoding. Its present 4 KiB / 512-entry / at-most-five-level budget does not constrain every TableFormat.'),
 'mmu-internal-isa': ('CPU ABI and target formats', 'consumer / provider', 'Actual target controls, admission data and original format',
                      'ISA submodule values support Backend / Image / common adapters. They do not replace actual hardware state.'),
 'mmu-internal-runtime': ('CPU translation runtime', 'consumer', 'Original LocalContext, nodes, uses and retirement operations',
                          'Installation, Usage, Peer, Translation and RootRetirement retain material and outstanding obligations. Errors and copied observations do not establish completion.'),
 'mmu-tree': ('Common page-table tree', 'consumer / provider', 'Original TableStore / Root / TableBranch and material Provider',
              'Structure, paths and retirement use the format contract. OwnedTable and other aliases share the underlying mechanism without creating new owners.'),
 'mmu-sv': ('Sv page-number encoding', 'consumer / provider', 'Original checked physical address and encoded page number', 'PageNumber expresses encodability; actual pages and hardware uses remain separately retained.'),
 'mmu-treaty': ('Translation consumer exports', 'consumer', 'Actual translation mechanism and material owners', 'Context/material/binding reexports retain original definitions. GEOMETRY is a module capability identifier, not a callable admitted instance.'),
 'memory-nav': ('Memory navigation', 'navigation', 'Original memory mechanism definitions', 'Module visibility provides navigation; actual types and operations determine roles.'),
}


def family(row):
    p = row['source'].get('filename', '')
    if p.startswith('metal/src/boot/'): return 'boot'
    if p.startswith('metal/src/description/'):
        if '/acpi' in p: return 'acpi'
        if '/devicetree' in p: return 'dtb'
        return 'description-nav'
    if p.startswith('metal/src/firmware/'):
        if '/sbi' in p: return 'sbi'
        if '/psci' in p: return 'psci'
        if '/uefi/' in p: return 'uefi'
        if p.endswith('/treaty/map.rs'): return 'firmware-map'
        return 'firmware-nav'
    if p.endswith('/access/treaty/ram.rs'): return 'ram'
    if p.endswith('/access/treaty/register.rs') or p.endswith('/memory/register.rs'): return 'register'
    if p.endswith('/memory/cache.rs'): return 'publication'
    if p.endswith('/access/assembly.rs'): return 'access-assembly'
    if p.endswith('/memory/command.rs'): return 'command'
    if p.endswith('/mmu/assembly.rs'): return 'mmu-assembly'
    if any(p.endswith('/mmu/' + x + '.rs') for x in ('arm', 'riscv64', 'x86_64', 'native')): return 'mmu-native'
    if p.endswith('/mmu/format.rs') or p.endswith('/mmu/treaty/material.rs'): return 'mmu-format'
    if p.endswith('/mmu/descriptor.rs'): return 'mmu-descriptor'
    if p.endswith('/mmu/device.rs'): return 'mmu-device'
    if p.endswith('/mmu/binding.rs'): return 'mmu-binding'
    if '/mmu/external/' in p: return 'mmu-external'
    if '/mmu/internal/layout/' in p: return 'mmu-layout'
    if p.endswith('/mmu/internal/control.rs'): return 'mmu-internal-control'
    if any(p.endswith('/mmu/internal/' + x + '.rs') for x in ('encoding', 'format')): return 'mmu-internal-format'
    if any('/mmu/internal/' + x + '/' in p for x in ('riscv64', 'aarch64', 'x86_64')): return 'mmu-internal-isa'
    if '/mmu/internal/' in p: return 'mmu-internal-runtime'
    if '/mmu/table/' in p: return 'mmu-tree'
    if '/mmu/sv/' in p: return 'mmu-sv'
    if '/mmu/treaty/' in p or p.endswith('/mmu/mod.rs'): return 'mmu-treaty'
    return 'memory-nav'


def caller_role(filename):
    if '/benches/' in filename: return 'bench'
    if '/tests/' in filename or filename.startswith('tests/'): return 'test'
    if filename.startswith('verify/processor/'): return 'independent-guest'
    if filename.startswith('verify/'): return 'verification-image'
    if filename.startswith('server/src/'): return 'server'
    if filename.startswith('metal/platform/'): return 'platform'
    if filename.startswith('metal/src/'): return 'common-metal'
    if filename.startswith('metal/'): return 'backend'
    return 'other'


# These few receiver/field references were checked with their exact typed
# binding and source. They do not extrapolate a family witness to every member.
MANUAL = [
 ('metal::memory::access::treaty::ram::MappedRange::split', 'metal/tests/memory/access/publication.rs', 34, [8, 33], 'mapping is the exact MappedRange::new result'),
 ('metal::memory::access::treaty::ram::MappedRange::publish_image', 'metal/tests/memory/access/publication.rs', 35, [8, 33, 34], 'code is the second MappedRange returned by split'),
 ('metal::memory::access::treaty::ram::MappedRange::bytes', 'metal/tests/memory/access/publication.rs', 38, [8, 33, 34], 'the same code mapping is read before its borrow ends'),
 ('metal::memory::register::RegisterRange::restrict', 'metal/tests/memory/access/device.rs', 25, [23, 24], 'parent is the exact RegisterRange::new result'),
 ('metal::memory::register::RegisterRange::supports', 'metal/tests/memory/access/device.rs', 26, [23, 24, 25], 'child is the RegisterRange returned by restrict'),
 ('metal::memory::mmu::internal::layout::Path::indices', 'server/src/entry/boot/tree.rs', 87, [12, 85], 'path is the unshadowed Path::new result'),
 ('metal::memory::mmu::internal::layout::Path::base', 'server/src/entry/boot/tree.rs', 88, [12, 85], 'the same Path receiver yields the level base'),
 ('metal::firmware::uefi::Loader::descriptors', 'metal/src/boot/handoff/uefi.rs', 75, [18, 68], 'loader has the explicit &Loader parameter type'),
 ('metal::firmware::uefi::Loader::stride', 'metal/src/boot/handoff/uefi.rs', 76, [18, 68], 'loader has the explicit &Loader parameter type'),
 ('metal::firmware::uefi::Loader::version', 'metal/src/boot/handoff/uefi.rs', 77, [18, 68], 'loader has the explicit &Loader parameter type'),
 ('metal::firmware::uefi::Loader::descriptor_limit', 'metal/src/boot/handoff/uefi.rs', 78, [18, 68], 'loader has the explicit &Loader parameter type'),
 ('metal::firmware::uefi::Loader::device_tree', 'metal/src/boot/handoff/uefi.rs', 82, [18, 68], 'loader has the explicit &Loader parameter type'),
 ('metal::firmware::uefi::Loader::acpi', 'metal/src/boot/handoff/uefi.rs', 113, [18, 68], 'loader has the explicit &Loader parameter type'),
 ('metal::firmware::uefi::Loader::image', 'metal/src/boot/handoff/uefi.rs', 133, [18, 68], 'loader has the explicit &Loader parameter type'),
]


def create(surface_file, references_file, root, output):
    surface = json.loads(Path(surface_file).read_text())
    refs = json.loads(Path(references_file).read_text())['references']
    rows = [r for r in surface['definitions'] if any(r['source'].get('filename', '').startswith('metal/src/' + d + '/') for d in DOMAINS)]
    paths = collections.defaultdict(list)
    for row in rows:
        for p in row['public_paths']: paths[p].append(row['id'])
    manual_count = 0
    for path, file, line, support, why in MANUAL:
        assert path in paths, path
        text = (root / file).read_text().splitlines()
        assert line <= len(text), (file, line)
        ev = {'file': file, 'line': line, 'column': 1, 'kind': 'manual_typed_receiver_or_field',
              'qualified_path': path, 'support_lines': support, 'reason': why, 'snippet': text[line - 1].strip()}
        for ident in paths[path]: refs.setdefault(ident, []).append(ev); manual_count += 1
    symbols, witnesses, witness_keys = [], [], {}
    family_stats = collections.defaultdict(lambda: {'definitions': 0, 'explicit': 0, 'derived': 0, 'caller_roles_observed': set(), 'witnesses': []})
    statuses = collections.Counter()
    for row in rows:
        fid = family(row); fam = FAMILIES[fid]; ctx = row.get('context', {})
        observed = refs.get(row['id'], [])
        # Prefixes locate a namespace; keep them separate from item references.
        direct = [e for e in observed if e['kind'] != 'qualified_prefix']
        roles = {caller_role(e['file']) for e in direct}
        prod = roles & {'server', 'backend', 'platform'}
        test = roles & {'test', 'bench', 'independent-guest', 'verification-image'}
        if prod: status = 'P'
        elif test: status = 'T'
        elif roles: status = 'C'
        elif observed: status = 'N'
        else: status = 'U'
        statuses[status] += 1
        # Keep one strongest location per observed role; retain every manual
        # typed witness. Full syntactic references remain reproducible outside
        # the repository, rather than duplicating thousands of navigation hits.
        priorities = {'manual_typed_receiver_or_field': 0, 'trait_implementation': 1,
                      'trait_member_implementation': 1, 'qualified_path': 2,
                      'import': 3, 'reexport': 3, 'qualified_prefix': 4}
        chosen, seen_roles = [], set()
        for e in sorted(direct or observed, key=lambda e: (priorities[e['kind']], e['file'], e['line'], e['column'])):
            role = caller_role(e['file'])
            if role not in seen_roles or e['kind'] == 'manual_typed_receiver_or_field':
                chosen.append(e); seen_roles.add(role)
        refids = []
        for e in chosen:
            value = [e['file'], e['line'], e['column'], EVIDENCE_CODES[e['kind']]]
            key = tuple(value)
            if key not in witness_keys:
                witness_keys[key] = len(witnesses); witnesses.append(value)
            refids.append(witness_keys[key])
        if ctx.get('trait'):
            displayed = f"<{ctx['for_type']} as {ctx['trait']}>"
            if row['kind'] != 'impl': displayed += '::' + row['name']
        elif ctx.get('owner'):
            displayed = ctx['owner'] + '::' + row['name']
        else:
            displayed = row['definition_path']
        symbol = {'id': row['id'], 'definition': displayed.removeprefix('metal::'), 'kind': row['kind'],
                  'member_kind': ctx.get('member_kind'), 'source': [row['source']['filename'], row['source']['begin'][0], row['source']['end'][0]],
                  'family': fid, 'targets': ''.join(TARGETS[t] for t in sorted(row['targets'])),
                  'path_count': len(row['public_paths']), 'derived': bool(ctx.get('derived')),
                  'reference_status': status, 'caller_roles_observed': sorted(roles), 'evidence': sorted(set(refids))}
        symbol['references'] = len(direct)
        symbol['namespace_references'] = len(observed) - len(direct)
        symbols.append(symbol)
        st = family_stats[fid]; st['definitions'] += 1; st['derived' if symbol['derived'] else 'explicit'] += 1
        st['caller_roles_observed'].update(roles)
        for e in direct:
            if caller_role(e['file']) in {'server', 'backend', 'platform'} and e['kind'] != 'qualified_prefix':
                w = [e['file'], e['line'], e['kind'], e['qualified_path']]
                if w not in st['witnesses'] and len(st['witnesses']) < 5: st['witnesses'].append(w)
    reexports = [r for r in surface['reexports'] if any(r['span'].get('filename', '').startswith('metal/src/' + d + '/') for d in DOMAINS)]
    # Alias groups live on their defining item, not on a new copy of every
    # member. The shared extractor can regenerate all expanded member paths.
    aliases = [{'id': r['id'], 'definition': r['definition_path'], 'paths': r['public_paths'],
                'doc_hidden': r.get('doc_hidden', False)} for r in rows if not r.get('context')]
    families = {key: {'title': v[0], 'roles': v[1], 'owner': v[2], 'responsibility': v[3],
                     **{k: sorted(x) if isinstance(x, set) else x for k, x in family_stats[key].items()}}
                for key, v in FAMILIES.items() if key in family_stats}
    head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
    tree = subprocess.check_output(['git', 'rev-parse', 'HEAD^{tree}'], cwd=root, text=True).strip()
    counts = collections.Counter(r['kind'] for r in rows)
    by_target = {t: sum(t in r['targets'] for r in rows) for t in TARGETS}
    data = {'schema': 2, 'revision': head, 'tree': tree, 'scope': list(DOMAINS), 'target_legend': TARGETS,
            'rustdoc_inputs': surface['inputs'], 'coverage': {'definitions_and_members': len(rows),
                'by_kind': dict(sorted(counts.items())), 'by_target': by_target,
                'reexport_edges': len(reexports), 'manual_typed_witnesses': manual_count,
                'derived_rows': sum(r['derived'] for r in symbols),
                'reference_statuses': dict(statuses), 'unresolved_rustdoc_ids': sum(len(c['unresolved']) for c in surface['coverage'])},
            'index': {'file': 'memory-domains.tsv', 'definition_prefix': 'metal:: unless already qualified in angle brackets',
                      'source_prefix': 'metal/src/', 'reference_classes': REFERENCE_CLASSES,
                      'caller_roles': {v:k for k,v in ROLE_CODES.items()},
                      'witness_kinds': {v:k for k,v in EVIDENCE_CODES.items()},
                      'witness_columns': ['file', 'line', 'column', 'kind'],
                      'empty_witness_indices': '-',
                      'witness_policy': 'one strongest source per observed role plus all manual typed witnesses; not all references',
                      'alias_policy': 'canonical item aliases below; inherited member paths regenerated by memory-extract.py; bounds may restrict availability'},
            'families': families, 'aliases': aliases,
            'reexports': [{'parent': r['export_parent'], 'name': r['name'], 'source_path': r['source'],
                           'target': r['target_definition'], 'glob': r['glob'],
                           'source': [r['span']['filename'], r['span']['begin'][0]],
                           'targets': ''.join(TARGETS[t] for t in sorted(r['targets'])),
                           'doc_hidden': r.get('doc_hidden', False)} for r in reexports],
            'manual_typed_witnesses': [{'path': p, 'file': f, 'line': l, 'support_lines': support, 'reason': why}
                                       for p, f, l, support, why in MANUAL],
            'witnesses': witnesses}
    output.mkdir(exist_ok=True)
    # One object per line makes the data reviewable without duplicating large
    # type signatures or keeping the raw multi-megabyte rustdoc documents.
    with (output / 'memory-domains.json').open('w') as f:
        f.write('{\n')
        keys = list(data)
        for k in keys:
            f.write(json.dumps(k) + ':')
            if k in {'aliases', 'reexports', 'manual_typed_witnesses', 'witnesses'}:
                f.write('[\n' + ',\n'.join(json.dumps(x, ensure_ascii=False, separators=(',', ':')) for x in data[k]) + '\n]')
            else: f.write(json.dumps(data[k], ensure_ascii=False, separators=(',', ':')))
            f.write(',\n' if k != keys[-1] else '\n')
        f.write('}\n')
    with (output / 'memory-domains.tsv').open('w', newline='') as f:
        w = csv.writer(f, delimiter='\t', lineterminator='\n')
        w.writerow(['id', 'kind', 'member_kind', 'definition', 'source', 'family', 'targets', 'derived', 'public_path_count', 'reference_class', 'caller_roles', 'references', 'namespace_references', 'witness_indices'])
        for r in symbols:
            location = r['source'][0].removeprefix('metal/src/') + ':' + str(r['source'][1])
            w.writerow([r['id'], r['kind'], r['member_kind'] or '', r['definition'], location,
                        r['family'], r['targets'], int(r['derived']), r['path_count'], r['reference_status'],
                        ''.join(ROLE_CODES[v] for v in r['caller_roles_observed']), r['references'], r['namespace_references'],
                        ','.join(map(str,r['evidence'])) or '-'])
    print(json.dumps({'symbols': len(rows), 'reexports': len(reexports), 'witnesses': len(witnesses), 'statuses': dict(statuses),
                      'by_kind': dict(counts), 'by_target': by_target, 'family_stats': families}, ensure_ascii=False))
    return data


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('surface', type=Path); p.add_argument('references', type=Path)
    p.add_argument('--root', type=Path, default=Path(__file__).resolve().parents[2])
    p.add_argument('--output', type=Path, default=Path(__file__).resolve().parent)
    args = p.parse_args(); create(args.surface, args.references, args.root, args.output)
