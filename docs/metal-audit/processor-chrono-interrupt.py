#!/usr/bin/env python3
"""Classify the Processor/Chrono/Interrupt part of the shared rustdoc inventory."""
import argparse
import csv
import hashlib
import json
from collections import Counter, defaultdict
from pathlib import Path

REVISION = '8576b512222f54c6ca37c1b21f3bd69a78d75430'
FAMILIES = {
 'P1': ('Processor native entry', 'Provider; Assembly ABI',
        'Native entry controls, startup tables, terminal observations and exact shared entry ABI offsets. Backend implementations own register effects; the common entry owner retains original resident storage and admission.',
        [('metal/aarch64/src/processor/terminal.rs','processor::entry::PANIC_OFFSET','Native terminal assembly consumes the exact shared panic offset.'),
         ('metal/x86_64/src/processor/terminal.rs','processor::entry::SECONDARY','Native terminal assembly addresses the original shared emergency-stack record.'),
         ('metal/riscv64/standard/src/processor/startup.rs','use metal::processor::entry','RV64 startup implements the shared entry shape.')]),
 'P2': ('Processor native frame and execution ABI', 'Provider',
        'NativeSwitch, NativeFrame, NativeUser and ISA-specific Saved/Frame/UserFrame slots define the callback and storage ABI. A provider owns native register interpretation. Fixed common storage and typed binding preserve exact origin, size and alignment.',
        [('metal/riscv64/standard/src/processor/execution/mod.rs','unsafe impl NativeSwitch for Saved','Concrete RV64 ordinary switch provider.'),
         ('metal/aarch64/src/processor/execution/mod.rs','unsafe impl NativeFrame for Frame','Concrete AArch64 asynchronous frame provider.'),
         ('metal/x86_64/src/processor/execution/user.rs','NativeUser for Registers','Concrete x86 User representation provider.')]),
 'P3': ('Processor image assembly', 'Assembly',
        'Image selection macros and their hidden expansion helpers bind original providers. Alias exports do not create another runtime owner. Root macro paths remain compatibility paths.',
        [('verify/processor/uefi-guest/src/main.rs','assembly::limen_processor_registers','Independent production Server Image selects the local register provider.'),
         ('verify/processor/server-guest/src/main.rs','assembly::limen_riscv_execution','RV64 production Server Image selects execution operations.'),
         ('verify/image/guest/entry.rs','assembly::limen_arm_execution','Shared verification Image expands the selected execution provider.')]),
 'P4': ('Processor local storage, protection and startup materials', 'Consumer; Provider; Assembly',
        'Original CPU-local storage, stacks, LocalSupply and protection have real cross-role consumers. Server supplies synchronization material; Image supplies residence and native masking/register providers. These are not moved wholesale into assembly.',
        [('server/src/utils/sync/local/mod.rs','LocalSupply for Supply','Server implements its original local synchronization supply.'),
         ('verify/image/guest/lib.rs','pub type LocalStorage','Image combines resident storage with the selected masking provider.'),
         ('server/src/entry/boot/minor.rs','processor::treaty::{self, Minor','Server consumes the admitted minor and runtime entry.')]),
 'P5': ('Processor dispatcher and continuation', 'Consumer',
        'Dispatch identity, continuation, local occupancy, stop windows and Leave/TimerRecovery records retain one original dispatcher. Host unavailable counterparts preserve the API shape but do not admit native execution.',
        [('server/src/cross/continuation/current.rs','DispatchIdentity, Dispatcher, LocalExecution','Server retains and reobserves its original native dispatcher.'),
         ('server/src/basis/room/participation.rs','DispatchError, DispatchSet','Room participation consumes the shared dispatch set.'),
         ('server/src/cross/occupancy/charge/settlement.rs','DispatchSet, LeaveReceipt','Fund settlement consumes exact leave and accounting evidence.')]),
 'P6': ('Processor native capture and User adapters', 'Consumer; Provider adapter',
        'Common runtime Capture/Handler/Entry and target-specific User, timer, IPI and controller adapters retain their original frame and borrowed native owner until resume/settlement. ISA-specific callbacks do not become a universal User contract.',
        [('server/src/entry/hook/binding.rs','Capture, Entry, Handler, Interrupt','Server hooks consume the installed capture boundary.'),
         ('server/tests/metal/memory/mmu/riscv64/internal/owned/user_doorbell.rs','UserDoorbell, UserIpiStorage, UserTimerStorage','RV64 User scenario retains native doorbell/timer storage.'),
         ('server/tests/metal/memory/mmu/riscv64/internal/owned/user_plic.rs','UserPlic','RV64 User controller scenario consumes the retained adapter.')]),
 'P7': ('Processor extension custody', 'Consumer; Provider',
        'NativeSegment reset/run and Supply/Lease join the selected native extension owner with a Server continuation. Each admitted segment retains exact preservation material through pauses, migration and retirement.',
        [('metal/riscv64/standard/src/processor/execution/component/segment.rs','unsafe impl NativeSegment for Segment','Backend implements the native segment preservation contract.'),
         ('server/src/cross/continuation/segment.rs','supply.run(&mut ||','Server continuation invokes its retained native segment supply.'),
         ('metal/tests/processor/execution/extension.rs','rejection_and_retirement','Public contract test protects suspended-owner material.')]),
 'P8': ('Processor identity and CPU descriptions', 'Consumer; Provider admission',
        'CPU identities and ISA/status descriptions are observations used for native admission. A parsed status or feature record is not an authorization or a live processor ownership claim.',
        [('metal/riscv64/standard/src/interrupt/internal/timer/native.rs','RiscvExtension, RiscvIsa','Timer admission verifies the original CPU and ISA source.'),
         ('metal/aarch64/src/mmu/installation.rs','try_current_processor().is_none_or','AArch64 translation admission checks the installed processor identity.'),
         ('server/src/entry/boot/major.rs','ProcessorId::new','Server boot constructs the accepted processor identity.')]),
 'P9': ('Processor fault and program image', 'Consumer',
        'PageFaultReport/Cause/Origin and treaty::user::Image describe an observed fault or executable User entry. The type called Image is program metadata, not an Image assembly namespace.',
        [('server/src/units/loader.rs','treaty::user::Image','Loader consumes program entry metadata.'),
         ('server/src/cross/fault/qualification.rs','PageFaultCause, PageFaultOrigin, PageFaultReport','Fault qualification consumes the original report.'),
         ('server/src/entry/hook/mod.rs','treaty::user::Image','Entry hook accepts the program image.')]),
 'P10': ('Processor terminal and console', 'Consumer; Assembly',
        'The terminal/console facade consumes original output and resident emergency-entry material. Arming the secondary stack is a real Server boot operation; raw ABI support remains at processor::entry.',
        [('server/src/entry/boot/seal.rs','treaty::arm_secondary','Server boot seals the original emergency stack.'),
         ('server/src/entry/boot/handoff.rs','treaty::Terminal','Boot retains the selected terminal capability.'),
         ('verify/image/guest/uefi/virt.rs','Terminal::new','UEFI Image supplies original terminal resources.')]),
 'C1': ('Chrono native counter contracts', 'Provider',
        'CounterRead/CounterFrequency and Register implement native reads and qualified frequency. Each provider must refer to its real admitted timebase; frequency is independent of loader choice.',
        [('metal/riscv64/standard/src/chrono/registers.rs','CounterRead for Time','RV64 native source implements read operations.'),
         ('metal/aarch64/src/chrono/counter.rs','Register for Virtual','AArch64 counter qualifies its original source and rate.'),
         ('metal/x86_64/src/chrono/counter.rs','Register for Invariant','x86 counter qualifies its original timebase.')]),
 'C2': ('Chrono clock, sample, deadline and binding', 'Consumer; Provider admission',
        'Clock retains original processor/domain/rate; Sample and Deadline borrow that exact clock. BindError describes rejected qualification. Consumers must not compare or rebind arbitrary domains.',
        [('server/src/basis/sign/mod.rs','chrono::treaty::Clock','Sign retains its original clock.'),
         ('server/src/basis/room/fund/schedule.rs','clock.count_for(opens)','Fund checks deadlines against that clock.'),
         ('metal/aarch64/src/chrono/counter.rs','Clock::bind','Provider admission constructs the qualified Clock.')]),
 'C3': ('Chrono timing and meter evidence', 'Consumer; Trusted admission',
        'TimingBounds/StopBounds remain caller-supplied proofs; LocalTiming checks their original clock and interval. DurationBounds and MeterReceipt carry conservative measurement evidence into settlement.',
        [('server/src/cross/participation/funded.rs','Deadline, LocalTiming, StopBounds','Fund receives the original timing proof.'),
         ('server/src/basis/room/fund/settlement.rs','meter.evidence()','Settlement consumes the exact native meter evidence.'),
         ('server/tests/basis/execution/fund_smp.rs','TimingBounds','Native scenario supplies the timing profile; it is not a worst-case proof for physical hardware.')]),
 'I1': ('Interrupt receive and completion', 'Consumer; Provider',
        'Receive/HardwareClaim and exact ClaimId/ClaimConfirmation/Completion are shared across controllers. Original controller/context/source/round and unfinished completion stay with the native receiver.',
        [('metal/riscv64/standard/src/interrupt/external/plic/context.rs','unsafe impl HardwareClaim','PLIC implements original claim completion.'),
         ('metal/aarch64/src/interrupt/gic/cpu_interface/native.rs','unsafe impl HardwareClaim','GIC implements its native claim completion.'),
         ('metal/x86_64/src/interrupt/internal/apic/reception.rs','unsafe impl HardwareClaim','APIC binds an accepted vector without a fake destructive read.'),
         ('server/src/units/communication/interrupt/delivery.rs','claim: &impl HardwareClaim','Server receives identity; it does not take the controller completion authority.')]),
 'I2': ('Interrupt routing, notification and reminders', 'Consumer; Provider',
        'RouteControl tracks original issue/confirmation/retirement. NotifyProcessor retains destination and issuance semantics. Reminder owns relative wake programming separately from absolute StopTimer coverage.',
        [('server/src/units/communication/interrupt/programming.rs','route: &mut impl RouteControl','Server coordinates the original route without native backend dependencies.'),
         ('metal/x86_64/src/interrupt/internal/apic/ipi.rs','unsafe impl NotifyProcessor','x86 provider owns native IPI issuance.'),
         ('server/src/cross/park/schedule.rs','R: Reminder','Deadline scheduling uses the admitted local reminder.')]),
 'I3': ('Interrupt absolute stop and native diagnostics', 'Consumer; Provider',
        'AbsoluteTimer/StopTimer retain the original comparator, clock and pending effect. StopSource changes only the diagnostic boundary; StopFailure copies a bounded typed diagnostic, never pending-effect or claim ownership.',
        [('server/src/cross/participation/funded.rs','dyn StopTimer<Failure = StopFailure>','Fund borrows the erased boundary while retaining original comparator custody.'),
         ('metal/riscv64/standard/src/interrupt/internal/timer/native.rs','AbsoluteTimer for Timer','RV64 provider retains the actual pending effect.'),
         ('metal/tests/interrupt/source.rs','independent_failure_preserves_pending_write','External public contract test covers a new diagnostic and recovery without reissuing writes.')]),
 'I4': ('Supervisor register provider', 'Provider; Assembly bridge',
        'SupervisorRegisters and SupervisorOperations describe RV64 line operations. At this pinned revision the chosen table does not drive Sstc comparison; those two unused table callbacks must not be claimed as tested comparator replacement.',
        [('metal/riscv64/standard/src/interrupt/internal/supervisor.rs','unsafe impl SupervisorRegisters','RV64 register implementation.'),
         ('verify/image/riscv64/tests/providers/supervisor.rs','unsafe impl SupervisorRegisters','Independent line provider replacement.'),
         ('metal/riscv64/standard/src/interrupt/internal/timer/native.rs','Supervisor::set_comparison','Sstc still uses the concrete backend at this revision.')]),
 'I5': ('Supervisor line leases', 'Consumer; Native adapter',
        'Supervisor::take delivers original timer/external Reception leases once. Backend controllers borrow them; the common Processor Delivery record prevents duplicate admission. Dropping a lease does not prove hardware retirement.',
        [('metal/src/processor/executor/riscv64/local.rs','supervisor::Delivery','Common native CPU storage owns take-once delivery state.'),
         ('metal/riscv64/standard/src/interrupt/external/plic/context.rs','supervisor::{Cause, Reception}','PLIC borrows its original local external line.'),
         ('server/tests/basis/execution/riscv_timer.rs','Reception, Supervisor','Native scenario receives and lends the timer line.')]),
 'I6': ('Supervisor software reception', 'Consumer; Native adapter',
        'Receiver/Wake and the local IPI Error preserve SSIE/SSIP and original mailbox obligations. This receiver is not the general controller Receive trait.',
        [('metal/src/processor/execution/dispatcher/mod.rs','reception::ipi::Receiver','Common dispatcher waits with the admitted software receiver.'),
         ('server/tests/basis/execution/migration/sbi.rs','Receiver, Wake','SBI migration scenario consumes actual wake observations.'),
         ('metal/src/processor/execution/riscv64/adapter/runtime/doorbell.rs','receiver: Receiver,','RV64 User doorbell retains the original receiver.')]),
 'I7': ('Supervisor User controller and timer contracts', 'Provider adapter; Consumer',
        'UserController/UserAccess/UserReceiver and UserTimer connect native PLIC/timer owners to RV64 User appointments. Signatures retain Reception and their native failure contracts; these are not universal controller traits.',
        [('metal/riscv64/standard/src/interrupt/external/plic/user.rs','unsafe impl UserReceiver','PLIC implements the User receiver adapter.'),
         ('metal/riscv64/standard/src/interrupt/internal/timer/native.rs','UserTimer','Native timer supplies its User appointment contract.'),
         ('metal/src/processor/execution/riscv64/adapter/runtime/ext_appointment.rs','UserController','User appointment retains the actual controller owner.')]),
 'I8': ('Interrupt Image assembly', 'Assembly',
        'limen_supervisor_interrupts binds the selected native line provider. Hidden macro expansion support is separate from resident line leases, claims and completion.',
        [('verify/processor/server-guest/src/main.rs','assembly::limen_supervisor_interrupts','Independent production Server Image selects its line provider.'),
         ('verify/image/guest/entry.rs','assembly::limen_supervisor_interrupts','Shared verification Image binds the requested provider.')]),
 'N': ('Domain namespace', 'Navigation',
       'Public domain/module exports group their actual owners; a namespace is not a runtime capability or a proof that every child is used.', [])
}


def family(row):
    p = row['source']['filename']
    name = row['name']
    if name in ('PANIC_OFFSET', 'SECONDARY'): return 'P1'
    if p.startswith('metal/src/chrono/'):
        if p == 'metal/src/chrono/mod.rs': return 'C1'
        if p.endswith(('timing.rs','receipt.rs')): return 'C3'
        return 'C2'
    if p.startswith('metal/src/interrupt/'):
        if '/assembly' in p: return 'I8'
        if '/reception/registers' in p: return 'I4'
        if '/reception/supervisor' in p: return 'I5'
        if '/reception/ipi/' in p: return 'I6'
        if p.endswith(('/reception/controller.rs','/reception/timer.rs')): return 'I7'
        if p.endswith('/claim.rs'): return 'I1'
        if p.endswith(('/route.rs','/ipi.rs','/reminder.rs')): return 'I2'
        if p.endswith(('/source.rs','/stop.rs','/absolute.rs','/timer.rs')): return 'I3'
        return 'N'
    if p.startswith('metal/src/processor/'):
        if '/description/' in p or p == 'metal/src/processor/mod.rs': return 'P8'
        if '/entry/' in p and '/executor/' not in p: return 'P1'
        if '/assembly/' in p or '/adapter/binding.rs' in p or p.endswith(('/adapter/mod.rs','/adapter/terminal.rs')): return 'P3'
        if '/execution/terminal/' in p: return 'P10'
        if p.endswith(('/treaty/extension.rs','/execution/extension.rs')): return 'P7'
        if p.endswith(('/treaty/fault.rs','/treaty/user.rs')): return 'P9'
        if '/adapter/runtime/' in p or '/execution/runtime/' in p: return 'P6'
        if '/execution/dispatcher/' in p or p.endswith(('/execution/continuation.rs','/execution/unavailable.rs','/treaty/execution.rs','/treaty/mod.rs')): return 'P5'
        if '/executor/' in p or p.endswith(('/local.rs','/protection.rs','/treaty/stack.rs')): return 'P4'
        if '/execution/' in p: return 'P2'
    raise ValueError('unclassified source ' + p)


def role(file):
    if file.startswith('server/src/'): return 'Server'
    if file.startswith('server/tests/'): return 'Server tests'
    if file.startswith('server/benches/'): return 'Server benches'
    if file.startswith('metal/platform/'): return 'Platform'
    if file.startswith('metal/src/'): return 'Common Metal'
    if file.startswith('metal/tests/'): return 'Metal tests'
    if file.startswith('metal/'):
        return 'Backend tests' if '/tests/' in file else 'Backend'
    if file.startswith('verify/image/'):
        if '/benches/' in file: return 'Image benches'
        if '/tests/' in file: return 'Image tests'
        return 'Image'
    if file.startswith('verify/processor/'): return 'Independent Guest'
    if file.startswith('verify/'): return 'Verification infrastructure'
    return 'Other repository caller'


MANUAL_MEMBERS = [
 ('metal::chrono::treaty::Clock::count_for','server/src/basis/room/fund/schedule.rs','let first = clock.count_for(opens)?;','clock is obtained from LocalTiming::clock in this function.'),
 ('metal::chrono::treaty::Clock::deadline','server/src/cross/park/schedule.rs','let next_wait = work.next.map(|next| sign.clock.deadline(next));','Sign::clock is declared as the original borrowed Chrono Clock.'),
 ('metal::chrono::treaty::MeterReceipt::occupancy','server/src/basis/room/fund/settlement.rs','if meter.occupancy() != occupancy {','meter is the function parameter MeterReceipt<Occupancy>.'),
 ('metal::chrono::treaty::MeterReceipt::is_unused','server/src/basis/room/fund/settlement.rs','leave.unused() != meter.is_unused()','meter is the function parameter MeterReceipt<Occupancy>.'),
 ('metal::chrono::treaty::MeterReceipt::evidence','server/src/basis/room/fund/settlement.rs','let evidence = meter.evidence().ok_or(Error::Timing)?;','meter is the function parameter MeterReceipt<Occupancy>.'),
 ('metal::interrupt::treaty::HardwareClaim::identity','server/src/units/communication/interrupt/delivery.rs','Effect::Claim(claim.identity(), defer)','claim is declared &impl HardwareClaim in InterruptSource::receive.'),
 ('metal::interrupt::treaty::RouteControl::enable_ready','server/src/units/communication/interrupt/programming.rs','let ready = route.enable_ready(operation);','route is declared &mut impl RouteControl in drive.'),
 ('metal::interrupt::treaty::StopTimer::clock','server/src/cross/participation/funded.rs','ptr::eq(timer.clock(), timing.clock())','timer is declared &mut dyn StopTimer<Failure = StopFailure>.'),
 ('metal::interrupt::treaty::AbsoluteTimer::confirmed_deadline','server/src/cross/participation/funded.rs','match timer.confirmed_deadline() {','StopTimer extends AbsoluteTimer; timer is the same explicit dyn StopTimer parameter.'),
 ('metal::processor::Protection::is_outer','metal/src/processor/executor/local/resident/protection.rs','self.machine.is_outer()',"machine is declared crate::processor::Protection<'static>; the treaty Protection is a separate wrapper.")
]


def locate(root, file, needle, description):
    lines = (root / file).read_text().splitlines()
    found = [i + 1 for i, line in enumerate(lines) if needle in line]
    if not found: raise ValueError(f'missing witness {file}: {needle}')
    return {'file': file, 'line': found[0], 'snippet': lines[found[0] - 1].strip(),
            'reason': description, 'role': role(file)}


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('inventory', type=Path)
    ap.add_argument('references', type=Path)
    ap.add_argument('--root', type=Path, default=Path(__file__).resolve().parents[2])
    args = ap.parse_args()
    root = args.root
    all_data = json.loads(args.inventory.read_text())
    refs = json.loads(args.references.read_text())['references']
    rows = [r for r in all_data['definitions'] if r['source']['filename'].startswith(('metal/src/processor/','metal/src/chrono/','metal/src/interrupt/'))]
    witnesses = {key: [locate(root, *v) for v in data[3]] for key, data in FAMILIES.items()}
    for path, file, needle, reason in MANUAL_MEMBERS:
        proof = dict(locate(root, file, needle, reason), kind='manual_typed_member', qualified_path=path)
        found = [r for r in rows if path in r['public_paths']]
        if not found: raise ValueError('missing canonical member ' + path)
        for r in found: refs.setdefault(r['id'], []).append(proof)
    counts = Counter()
    statuses = Counter()
    role_counts = Counter()
    selected = []
    tsv = root / 'docs/metal-audit/processor-chrono-interrupt.tsv'
    columns = ['id','family','kind','name','source','owner','trait','member_kind','derived','declared_visibility','doc_hidden','definition_path','public_paths','targets','exposure','reference_status','reference_count','reference_roles','reference_examples']
    with tsv.open('w') as out:
        writer = csv.DictWriter(out, fieldnames=columns, delimiter='\t', lineterminator='\n')
        writer.writeheader()
        for row in rows:
            group = family(row); counts[group] += 1
            found = refs.get(row['id'], [])
            # Exclude a canonical definition's own declaration, while preserving
            # implementation bodies or expansion references at other locations.
            found = [v for v in found if not (v['file'] == row['source']['filename'] and v['line'] == row['source']['begin'][0] and v['kind'] not in ('manual_typed_member','trait_implementation','trait_member_implementation'))]
            roles = Counter(role(v['file']) for v in found)
            role_counts.update(roles.keys())
            if found:
                status = 'repository-reference' if any(k != 'Common Metal' for k in roles) else 'common-only-reference'
            elif row['context'].get('derived'):
                status = 'derived-contract;call-resolution-not-attempted'
            elif row['context'].get('member_kind'):
                status = 'member-unresolved;external-unassessed'
            elif row['kind'] == 'impl':
                status = 'impl-relation;implicit-usage-unresolved'
            else:
                status = 'no-resolved-reference;external-unassessed'
            statuses[status] += 1
            examples, represented = [], set()
            preference = {'manual_typed_member': 0,'trait_member_implementation':1,'trait_implementation':2,'qualified_path':3,'import':4,'reexport':5,'qualified_prefix':6}
            for ref in sorted(found, key=lambda v:(preference.get(v['kind'],10),v['file'],v['line'])):
                key = (role(ref['file']),ref['kind'])
                if key in represented: continue
                examples.append(f"{ref['file']}:{ref['line']} [{ref['kind']}]")
                represented.add(key)
                if len(examples) == 5: break
            writer.writerow({'id':row['id'],'family':group,'kind':row['kind'],'name':row['name'],
                'source':f"{row['source']['filename']}:{row['source']['begin'][0]}",
                'owner':row['context'].get('owner',''),'trait':row['context'].get('trait') or '',
                'member_kind':row['context'].get('member_kind',''),'derived':row['context'].get('derived',False),
                'declared_visibility':row['declared_visibility'],'doc_hidden':row['doc_hidden'],
                'definition_path':row['definition_path'],'public_paths':' | '.join(row['public_paths']),
                'targets':' | '.join(row['targets']),'exposure':' | '.join(row['exposure']),
                'reference_status':status,'reference_count':len(found),
                'reference_roles':' | '.join(f'{k}={v}' for k,v in sorted(roles.items())),
                'reference_examples':' | '.join(examples) or '(unresolved)'})
            selected.append((row,group,status,len(found)))
    reexports = [e for e in all_data['reexports'] if e['span']['filename'].startswith(('metal/src/processor/','metal/src/chrono/','metal/src/interrupt/'))]
    metadata = {'source_revision':REVISION,'definition_rows':len(rows),'reexport_edges':len(reexports),
                'families':dict(counts),'kinds':dict(Counter(r['kind'] for r in rows)),
                'by_target':{entry['target']:sum(entry['target'] in r['targets'] for r in rows)
                             for entry in all_data['inputs']},
                'reference_statuses':dict(statuses),'derived_rows':sum(bool(r['context'].get('derived')) for r in rows),
                'reference_roles_definition_counts':dict(role_counts),
                'domains':dict(Counter(r['source']['filename'].split('/')[2] for r in rows)),
                'inputs':all_data['inputs'],'manual_member_witnesses':[dict(path=p,**locate(root,f,n,why)) for p,f,n,why in MANUAL_MEMBERS],
                'family_witnesses':witnesses,'reexports':reexports}
    (root/'docs/metal-audit/processor-chrono-interrupt.json').write_text(json.dumps(metadata,ensure_ascii=False,indent=2)+'\n')
    md = ['# Processor, Chrono and Interrupt public-surface inventory','',
          f'Source baseline: `{REVISION}`. This report covers `{len(rows)}` canonical definition/member/implementation records and `{len(reexports)}` re-export edges across the four recorded rustdoc targets. The definitions are grouped by source owner; aliases are attached to the same record.', '',
          'The [complete TSV index](processor-chrono-interrupt.tsv) includes public methods, fields, variants, trait associated items, explicit local trait implementations and derived implementation records. [Metadata and alias edges](processor-chrono-interrupt.json) retain input hashes, counters and hand-checked witnesses. The raw rustdoc files are not committed.', '',
          '## What the counts establish','',
          '- Definition enumeration follows the shared rustdoc reachability walker, including signature-only local types and type-alias forwarding. It is broader than a module/enum name list.',
          '- Coverage is the union of the four recorded target configurations, not every possible future feature or cfg combination. Default-visibility enum/trait members and explicit trait impl records are retained because their contract is public through their owner.',
          '- Source references are conservative syntax evidence: exact qualified paths, lexically scoped imports/re-exports, and declared trait implementations. They do not establish that a branch ran or that every target activates the caller.',
          '- Receiver calls and field access require type resolution. The scanner never treats a matching `.read`, `.new`, `.clock` or field name as a resolved use. Selected members have separately reviewed typed witnesses.',
          '- `member-unresolved` and `no-resolved-reference` mean that this procedure did not resolve a reference. They do **not** prove that the item has no repository consumer. External consumers are unassessed; none of these rows authorizes deletion.',
          '- Family witnesses establish a real caller and owner for the family. They are not copied to every member as fictitious per-symbol call evidence. Derived traits and their generated members are listed separately from handwritten operations.', '',
          'This completes the stated mechanical definition inventory for these domains. It does **not** complete the per-member call graph or all of issue #661 acceptance.', '',
          '## Counts','', '| Record kind | Count |','| --- | ---: |']
    md += [f'| `{k}` | {v} |' for k,v in sorted(metadata['kinds'].items())]
    md += ['',f'Derived implementation/member records: **{metadata["derived_rows"]}**.', '', '| Reference status | Count |','| --- | ---: |']
    md += [f'| `{k}` | {v} |' for k,v in sorted(statuses.items())]
    md += ['', '| Source role with resolved syntax evidence | Definition records |','| --- | ---: |']
    md += [f'| {k} | {v} |' for k,v in sorted(role_counts.items())]
    md += ['', 'A definition may occur in more than one source role. An import, implementation or namespace prefix is recorded with its own evidence kind; none is silently relabeled as an executed call.']
    md += ['', '## Ownership and actual callers','']
    for key, data in FAMILIES.items():
        if not counts[key]: continue
        title, roles, explanation, _ = data
        md += [f'### {key} — {title}', '', f'**Roles:** {roles}. **Records:** {counts[key]}.', '', explanation, '']
        for proof in witnesses[key]:
            url=f'https://github.com/shuyra-arche/limen/blob/{REVISION}/{proof["file"]}#L{proof["line"]}'
            md += [f'- [{proof["file"]}:{proof["line"]}]({url}) — {proof["reason"]}']
        md += ['']
    md += ['## Member-level witnesses and unresolved cases','',
           'The following witnesses include an explicit receiver type in the surrounding code. They supplement the syntactic scanner; they do not imply that all similarly named members were resolved.', '',
           '| Member | Typed witness | Why this is the original type |','| --- | --- | --- |']
    for proof in metadata['manual_member_witnesses']:
        url=f'https://github.com/shuyra-arche/limen/blob/{REVISION}/{proof["file"]}#L{proof["line"]}'
        md += [f'| `{proof["path"]}` | [{proof["file"]}:{proof["line"]}]({url}) | {proof["reason"]} |']
    md += ['', '### Remaining decisions','',
           '1. `SupervisorRegisters::{comparison,set_comparison}` and the corresponding operation-table fields require a separate Sstc selection decision at this baseline. The replacement-line evidence does not cover the comparator. A later implementation must carry its own new baseline and tests.',
           '2. Public runtime methods such as `LocalExecution` operations need receiver-type resolution before any visibility reduction. Their Server family is established, so an unresolved member is especially not a removal candidate.',
           '3. Native entry/execution tables expose fields used by backend assembly and typed binding. Literal field-name search would lose ABI consumers; preserve those contracts until native uses are traced explicitly.',
           '4. Host unavailable implementations share public aliases with native implementations. Their separate rows reflect distinct definitions, not additional native capability.',
           '5. The source inventory includes tests, benches, Platform and independent Guest entrypoints. It does not inspect repositories outside this fixed source tree.', '',
           '## Reproduce without rebuilding','',
           'Use the four rustdoc JSON inputs identified in the metadata. The extractor and reference scanner are shared with the other domain reports.', '',
           '```sh',
           'python3 docs/metal-audit/memory-extract.py /path/to/api-after /tmp/metal-api.json',
           'python3 docs/metal-audit/references.py /tmp/metal-api.json --output /tmp/metal-references.json',
           'python3 docs/metal-audit/processor-chrono-interrupt.py /tmp/metal-api.json /tmp/metal-references.json',
           '```','',
           'No Cargo build or runtime test is part of this report generation.']
    (root/'docs/metal-audit/processor-chrono-interrupt.md').write_text('\n'.join(md)+'\n')
    print(json.dumps({'rows':len(rows),'families':dict(counts),'statuses':dict(statuses),'reexports':len(reexports)}))


if __name__ == '__main__': main()
