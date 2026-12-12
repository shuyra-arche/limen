# Native target runner

Cargo invokes `verify native --evidence-root <fresh-root> <image>` for each
selected executable. The Runner reads the image's bounded `.testenv`
description and the ELF/PE architecture. It constructs QEMU from those
inputs, without recognizing the test name or compiling the guest.

The exact QEMU version is checked. Ordinary success requires the dedicated
exit status 97 and settled child processes. The guest communicates assertion
failure through a distinct exit status. Ordinary firmware shutdown, panic,
timeout and reset are not success. Stdout is retained only as diagnostics.

Each image has its own fresh evidence directory with the platform and image
hash, firmware hashes, tool identity, and process output. The executor writes
`process.json` with the observed termination, execution error and cleanup
receipt. Only the native test boundary writes `result.json`, with a
`pass`, `fail`, `timeout` or `inconclusive` verdict and reason. Incomplete
execution or retirement evidence cannot become a pass. A reached deadline is
recorded as a timeout even if cleanup remains uncertain; inspect the process
receipt separately. Missing or malformed receipts are not successful runs.
Host observers own their assertions; a successful process exit alone is not
a guest verdict. UEFI variable files are copied before use. CI records the
checked-out source revision and compiler. No test changes the checked-out source.
Use a fresh evidence root for a repeated run.

Machine preparation resolves `QEMU_RISCV64`, `QEMU_AARCH64` or `QEMU_X86_64`
to one absolute executable path, using PATH for a bare name. An unset override
uses the ordinary `qemu-system-<architecture>` name; an invalid override fails.
Version checks and execution use that same resolved path. `tools.json` records
the path, version and binary SHA-256. Tool inputs must remain unchanged during
the run. The path is retained for diagnosis; comparison uses the binary
identity rather than its installation location.

Observers can use `verify native --input <value>` with a test image that
accepts a case name. Values contain 1 to 32 lowercase ASCII letters, digits
or hyphens. The runner records the value in `platform.json`. On SBI it passes
`limen.case=<value>` in the device tree boot arguments. On UEFI it writes
`LIMEN.IN` to the private ESP. The guest validates the name against its own
list and retains only an index before collection or ExitBootServices.
The linked image and its digest stay identical across cases.

On the headless AArch64 machines, QEMU advertises a zero boot-menu delay
to AAVMF. The actual firmware, private variables and EFI handoff remain
part of every run. The Host profiles optimize the SHA-256 dependencies used
to record firmware and image identities. They leave guest optimization
settings unchanged.

## Responsibilities

- `cargo` decodes Cargo's successful JSON build stream into native harness
  artifacts; both benchmark selection and the Host observers consume these
  actual build products.
- `platform` decodes and admits the executable's machine declaration without
  preparing firmware or starting a process.
- `machine` prepares the admitted QEMU command and its per-run boot material;
  ordinary native tests and Host-controlled observers use the same preparation.
  Its boot module owns SBI and UEFI launch differences.
- `process` owns the deadline, child lifecycle and retirement receipt.
- `qmp` owns the control connection and its shutdown receipt or observation error.
- `native` interprets the ordinary guest completion contract. Host observers
  interpret their own contracts, not a generic exit status.
- `bench` reuses native completion and checks a bounded set of distinct,
  complete measurement series; it stores measurements separately from the
  execution verdict.
- `evidence` supplies shared storage operations without deciding receipt meaning.

`--observe` additionally records QMP over an isolated Unix socket. This does
not turn an unexpected exit into success; a Host test may explicitly inspect
the terminal receipts for a negative test. `verify symbolize <elf> <serial>`
resolves observed terminal PCs without changing a verdict.

Linux execution uses isolated process groups and a deadline. Unexpected
descendants invalidate success. Semihosting is enabled for trusted guest
completion; never run an untrusted test image with this runner.

See [tests](../../server/tests/README.md) for Cargo commands and test ownership.

An externally controlled observation negotiates QMP without issuing its own
continue command. The supplied controller alone starts the paused machine and
is supervised by the same bounded process executor.

The `kernel-verification` package owns the executable and the shared Host
library. The `machine-observer` workspace member depends on that library;
it owns the integration roots that observe actual guests. The observed
architecture is derived from the selected guest target triple, not from
the Host ISA or a test name. The observation package is deliberately not
a default workspace member: ordinary Host tests need no installed emulator.
Target CI runs all its integration targets with native libtest.

Cargo's benchmark invocation selects `verify bench --evidence-root <fresh-root>
<image> --bench`. A completed guest with incomplete measurements is a failed
benchmark invocation, not a usable timing result. The raw serial transcript
and the native execution receipt remain available for investigation.

The independent Bench workflow selects the portable `kernel-guest` and
the actual ISA-specific image Package on all three architectures. Cargo's
`--benches --no-run --message-format=json-render-diagnostics` discovers the actual Bench
harness executables. `verify bench-set` requires a complete successful
artifact stream of Cargo Bench-kind, measurement-purpose images; Test-kind,
Test-purpose, malformed declarations and empty selections fail. Historical
selection evidence remains readable. The exact selected set is recorded in
`selection.json`, and individual failures do not stop other images.
Target CI selects the same ordinary image Packages using `--tests`, and
independently selects Module's separate build boundary. A target declares
one purpose; no feature selects between testing and measurement. The Runner
requires the requested purpose to match the compiled declaration before
preparing a machine.
The workflows share environment preparation but retain separate run receipts
and artifacts.

Benchmark CI runs automatically for changes to benchmark implementation,
benchmark entries, shared machine declarations, or shared execution infrastructure,
not ordinary Test-only entries, Kernel source changes or pushes. Select a revision manually to collect a performance baseline.

`summary.json` records descriptive statistics derived from the raw samples:
minimum, median, maximum, median absolute deviation, median normalized time
and aggregate throughput. No measurements or outliers are discarded.
`verify compare <baseline-artifact> <candidate-artifact>` accepts complete
Bench artifact roots. Shared execution context must match; workload identity
is local to the actual image's source dependencies in `workload.json`.
Incompatible individual series are explicitly reported without ratios.

Benchmark context schema 3 leaves QEMU identity to each execution's `tools.json`.
Comparison requires that per-run executable digest and refuses conflicting
context-level QEMU identities. Schema 2 artifacts retain their original raw
evidence, but must be collected again for comparison: their earlier shared
context digest does not establish which executable a QEMU override ran.
