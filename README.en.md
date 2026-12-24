<p align="center">
  <img src="assets/deep-icon-256.png" alt="Deep icon" width="180">
</p>

# Deep

**A verifiable, low-injection programming language for DeepSeek Harness and similar agent workflows, with model safety at its core.**

Deep is not "another Rust". It makes the questions that matter when an agent edits real code part of the language and the toolchain:

- The model changed a function — **what makes the change acceptable?**
- The change is wrong — **can we roll back one function instead of the whole tree?**
- It says "proved" — **was that proved, refuted, or only unknown?**
- A `Text` value, an argument, a log field — **can it ever become code?**
- Can this release and its acceptance record **still be replayed later**?

Deep answers with: a small pure-function language, frozen interfaces and contracts, function-level versions, explicit proof verdicts, dual-backend verification, replayable evidence, and one offline binary.

> **Independent project.** Deep is not an official DeepSeek product.

[中文说明](README.md) · [Design rationale](DESIGN.md) · [Language](LANGUAGE.md) · [Proofs](PROOF.md) · [Guarantees](GUARANTEES.md) · [Threat model](THREAT_MODEL.md) · [Maintenance](MAINTENANCE.md) · [Results](RESULTS.md)

## Why Deep

Agents can write a lot of code today. Writing fast is not the same as being safe to let an agent change a real project. General-purpose languages leave verification, acceptance, rollback and evidence outside the language, so every model edit becomes a manual risk review: did the tests pass? Is the contract still there? Which function should be rolled back? Is last week's conclusion still reproducible? If a log line contains `"); } fn pwned() ...`, is it data or code?

Deep turns these into language facts:

1. **Agent-native, not bolted on.** A function is the smallest change unit. Interfaces, types, contracts and acceptance modules are frozen; a change replaces only a function body and is written into content-addressed history only after acceptance. Agents do not need to reinstall an environment: one command runs, verifies or rolls back.
2. **Model safety at the core.** Treat model-generated changes as untrusted input: verdicts must be honest (`proved` / `refuted` / `unknown` are distinct), failed candidates are never published, two backends are cross-checked, evidence is replayable. At the same time the tool has a minimal capability surface — no network, no telemetry, no remote policy or content review, no `eval`/plugins/FFI/shell, the only child process is itself, and data never becomes code. See [THREAT_MODEL.md](THREAT_MODEL.md) and [GUARANTEES.md](GUARANTEES.md).
3. **Built for long-term maintenance.** One dependency (`dynasmrt`, vendored offline); receipts only gain fields; formats and the evidence marker evolve explicitly; every release runs a fixed test, record, benchmark, demo and documentation checklist. No external registry, model service or build grid is required.
4. **We learned from Rattle without copying it.** We respect formal verification and actually tested Anthropic's Rattle (AnTT + Rattle): it shows how far verification can go, but its dependently-typed proof writing, multi-hour bootstrap, large trusted base and single-vendor preview shape make it unsuitable as an everyday agent-change substrate. Deep borrows its strengths (explicit threat model, counterexamples and next-step diagnostics, cache-trust disclosure, Rust-like surface) and rejects its proof-writing burden, FFI/unsafe surface and bootstrap model. See [DESIGN.md](DESIGN.md) and the [Rattle test notes](experiment/rattle/COMPARISON.md).

## 0.12.0 — first public release

- **Honest `prove` verdicts**: top-level `proved` and `verdict`; an unproven result is `ok:false`, exit code 1 by default, with the full `static_proof`, counterexample and `suggestion`. `--advisory` only keeps exit code 0 for report-only queries and never changes `proved`.
- **Actionable errors**: `let mut` hints for immutable assignment, available fields for record constructors, return-type hints for `?`, available members for unknown fields/methods.
- **Function tail expressions**: `fn add(a: i64, b: i64) -> i64 { a + b }`; nested blocks still require explicit `return`.
- **Mechanical low-injection guarantees**: `deep guarantees` adds `eval/plugins/ffi/shell/code_from_data:false`; a hostile `Text` payload test shows it cannot inject or invoke a function.
- **Maintenance contracts**: [THREAT_MODEL.md](THREAT_MODEL.md) and [MAINTENANCE.md](MAINTENANCE.md); "unknown is not a proof" is now part of receipt semantics.

## Quick start

Windows x64. Download `Deep-0.12.0-Windows-x64.zip` from Releases and extract it to a writable directory:

```powershell
.\TypedDemo.cmd test
.\deep.exe --version
.\deep.exe --compact guarantees
```

No Rust or Python installation is needed for the demo. To build from source:

```powershell
cargo build --release --offline
cargo test --offline
```

Rust 1.89+ and a MinGW `x86_64-pc-windows-gnu` linker are required; dependencies are vendored. See [MAINTENANCE.md](MAINTENANCE.md). The bundled `deep.exe` is the binary for this release; SHA-256 `92e522d65a376209bfa8dd6aa283f75b8ccb8f4f91dcc652e8490efc32ff60c4`.

## A piece of Deep

```rust
mod billing;

fn pages(rows: i64) -> i64
    requires rows >= 0 && rows <= 10000;
    ensures result * 10 >= rows && result * 10 < rows + 10;
{
    if rows == 0 { return 0; }
    return (rows + 9) / 10;
}
```

```text
$ deep prove billing.deep pages
{"ok":true,"proved":true,"verdict":"proved","static_proof":{...}}

$ deep prove billing.deep by_two
{"ok":false,"proved":false,"verdict":"unknown","code":"E_PROOF",
 "message":"static proof is not established","static_proof":{...}}

$ deep --advisory prove billing.deep by_two    # report-only, exit code 0
```

The surface is a small Rust-like dialect (`mod`, `pub`, `struct`, `i64`/`bool`/`String`, `let mut`, brace constructors, block comments, tail expressions). No pointers, borrows or lifetimes, and you do not write proof terms. What Deep actually provides is the closed loop: contracts, function bodies, dependencies, tests, evidence and history.

## Core capabilities

| Capability | What it does |
|---|---|
| Function-level releases | `init` freezes interfaces/types/contracts/acceptance; `patch`/`merge` replace only a body; `rollback` restores one function; failed candidates never move HEAD |
| Static proofs | `prove` gives `proved` / `refuted` / `unknown` for supported scalar contracts; unknown never pretends to be success |
| Acceptance and evidence | Dual-backend execution (VM + native JIT), frozen tests, bounded sweeps/properties; evidence records inputs and checkpoints; `audit` re-runs and compares |
| Workspaces | Versioned records/`Option`/`Result`/`Text` exports; `ws invoke` calls parameterized package functions; `--select` trims receipts |
| Agent interface | Single-line JSON/JSONL, `ws serve`, `--select`, `--compact`, error codes with `hint`/`suggestion` |
| Local and low-injection | Single exe, offline, no network/telemetry/remote policy, no eval/plugins/FFI/shell, only child process is itself, data never code |

## What "safety" means here

Deep's safety has two layers and **does not** include model alignment or content moderation:

- **Safety of model-generated changes**: honest verdicts, frozen acceptance, dual backends, evidence, rollback, injection tests. Model edits can be rejected and replayed inside Deep's core.
- **Safety of the environment/tool**: no network/telemetry, no remote policy or content review, no dynamic loading/execution, minimal dependencies, only writes where the command says, local keys. It does not vouch for the OS, host, or a compromised binary.
- **Not promised**: no formal proof of Deep's own implementation; `static_proof` covers only a scalar fragment; `unknown` is not a proof; no general termination/resource/side-channel proof; it does not replace model safety or alignment research. See [THREAT_MODEL.md](THREAT_MODEL.md).

## Verification status (0.12.0)

- Release and Debug test suites: **167** tests each pass.
- 0.7.0/0.8.0 workspace upgrades pass; 0.9.0–0.12.0 share `evidence:1`; mutual audit between 0.11.0 and 0.12.0 passes.
- v0 state `dcf7cb5c0e304923b3a7cb40ac6790f73ccbafaceabb1b3a2350da69e77173e8`; v3 state `2fdabe3edd7a4faf259e2f491ef5716c57e2d81803d5af8de0f0da659ef09caa`; example lock `d2a2e3928af14cbd97c54cd8fd9eaea41d28d946c7b15ea7ff5fadc3d0b9fa41`.
- Five demos and `ws_owner.ps1` (59 commands / 30 rejections; 66/32 with an old-workspace upgrade) pass.
- Agent cost medians: `guarantees` 9.2 ms/623 B, `try-patch` 30.8 ms/275 B, `patch` 54.0 ms/852 B, `init` 95.9 ms/837 B; `ws serve` 20.4 ms/line.
- Details, methods and logs: [RESULTS.md](RESULTS.md) and [measurements](measurements/).

## Docs

[Design](DESIGN.md) · [Language](LANGUAGE.md) · [Data types](DATA.md) · [Proofs](PROOF.md) · [Verification](VERIFICATION.md) · [Ports](PORTS.md) · [Workspaces](WORKSPACE.md) · [Owner](OWNER.md) · [Workspace Owner](WORKSPACE_OWNER.md) · [Applications](APPLICATIONS.md) · [Guarantees](GUARANTEES.md) · [Threat model](THREAT_MODEL.md) · [Maintenance](MAINTENANCE.md) · [Cache](CACHE.md) · [JIT](JIT.md) · [Server](SERVER.md) · [History index](INDEX.md) · [Handoff](HANDOFF.md) · [Results](RESULTS.md) · [Changelog](CHANGELOG.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)

## Status, scope and license

Deep is early: Windows x64, a pure-function core, a narrow scalar static-proof fragment; no network, file I/O, FFI, `unsafe`, closures, traits, generic functions or async. It is not full Rust and does not aim to be. It is for verifiable business rules that benefit from function-level evolution, not general systems programming.

The project icon is in [assets/deep-icon.png](assets/deep-icon.png); multiple sizes and the Windows `.ico` are in `assets/`.

MIT licensed, see [LICENSE](LICENSE).
