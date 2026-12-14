# Local installation and reproducible measurements

These procedures complement `sh scripts/verify.sh`. They do not replace
independent review or checks against the exact merged commit.

## Install from the Git tree

On Linux, with the toolchain and locked dependencies already in Cargo's cache:

```sh
sh scripts/check_install.sh <commit>
```

The check extracts only tracked files. It builds from that tree without a
neighboring checkout or GitHub credentials in the process environment,
installs `north` and `northd` into the same temporary prefix, and exercises
both executables with explicit selection, ICR, and local state. It removes
temporary files on completion. The state check also uses a temporary directory
under a private HOME. The CLI and daemon are verified together: the foreground
command finds the daemon installed alongside the CLI.

This does not verify bootstrapping from an empty cache or remove the need for
authorized access to the private ICR source. It is not a release artifact: the
check uses a test build, Linux, a local cache, and a simulated provider.
Distribution, license inventory, and additional platforms are separate gates.

## Serial CLI and daemon measurements

Build before measuring and record the commit, configuration, and build profile.
Do not measure while builds, other tests, or disk activity could skew the
sample. Both processes use a local SSE provider.

```sh
cargo build --release --workspace --locked
python3 tests/benchmark_foreground.py --samples 100 --delay-ms 0
python3 tests/benchmark_foreground.py --samples 100 --delay-ms 50
```

Vary the simulated provider's delay to distinguish its latency. Do not
subtract percentiles to estimate North's overhead. The raw intervals are CLI
startup to POST receipt, POST receipt to just before the first text write,
that point to the first stdout, and the point just before the final SSE block
write to when the parent observes the CLI exit. Total time and time to first
token are recorded separately. The first interval combines process startup,
RAEP, admission, writes, and SDK activity. It does not isolate any of them.

The JSON report includes executable and lockfile hashes, platform and sample
source, peak daemon memory, SQLite size and integrity, error counts and
denominators, and separate nearest-rank percentiles for each phase. A cold run
restarts the daemon and database, not the OS cache. Each warm sample still
launches another CLI and connection. Rates use the accumulated time of
successful serial calls and do not measure throughput under saturation.
To reproduce a failure, start with `--samples 2 --target target/debug` after
`cargo build --workspace --locked`. The test sends no data to a live provider,
does not estimate monetary cost, and does not establish concurrent load or
recovery under saturation. Those claims need separate tests.

## Admission under saturation (partial W17)

```sh
cargo build --workspace --locked
python3 -B tests/saturation_foreground.py --target target/debug
```

The fixture holds both requests at the local SSE provider without sending
response bytes. With two slots occupied, the third CLI invocation must exit
without text before the provider is released. On release, both executions finish
and a fourth request makes progress on the same daemon. There are three POSTs
and three completed SQLite executions, not four. The third invocation returns
the generic RAEP error `BackendFailure`, not a dedicated saturation category.
This checks capacity enforcement and progress for this Linux slice. It does not
measure maximum throughput, fairness, concurrent memory use, or recovery after
failure.
