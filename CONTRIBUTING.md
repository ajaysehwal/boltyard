# Contributing to Boltyard

[Report a bug](#report-a-bug) · [Run locally](#run-locally) · [Architecture](#architecture) · [Checks](#checks) · [Pull requests](#pull-requests)

For a small fix, open a pull request directly. For a larger change, start an
[issue](https://github.com/ajaysehwal/boltyard/issues) with the workflow you want to improve
and a concrete example.

## Report a bug

Check the [known limits](docs/troubleshooting.md#known-limits) and search existing issues first.
In a [new issue](https://github.com/ajaysehwal/boltyard/issues/new), include the following.

- Boltyard version or commit, OS, CPU architecture and Docker version.
- Template, node implementations and versions, plus the shortest steps to reproduce.
- Expected and actual results, including any relevant error message.

Remove credentials, payment secrets, QR codes and pairing phrases from logs and screenshots.
Never attach a network export, snapshot or private key.

## Run locally

Fork the repository, clone your fork and work from the repository root on a branch based on `main`.
Install [Rust](https://rustup.rs) 1.90+ with rustfmt and Clippy. For the desktop app,
install Node.js and [pnpm](https://pnpm.io) (CI uses Node.js 26 and pnpm 12.30.1).
On Linux install [Tauri’s prerequisites](https://v2.tauri.app/start/prerequisites/#linux).

```bash
pnpm install --frozen-lockfile
pnpm --dir apps/desktop dev
```

Open the printed URL for a browser preview with sample data. Append `?nodes=100` to test a large network.
For real networks, start [Docker](https://docs.docker.com/get-docker/) and verify `docker ps` works.

```bash
export BOLTYARD_HOME="$(mktemp -d)"
cargo run -p boltyard-cli --locked -- help
pnpm --dir apps/desktop tauri dev
```

The temporary directory keeps test files separate for this shell. Docker is still shared.
Use unique network names and remove test networks before discarding their files.

## Architecture

```mermaid
flowchart LR
  app["Desktop app<br/>Tauri, React"] --> engine
  cli["Command line"] --> engine
  engine["Engine<br/>networks, channels, payments"] --> adapters["Adapters<br/>one driver per implementation"]
  engine --> runtime["Runtime<br/>containers, volumes, ports"]
  runtime --> docker[("Docker")]
  adapters -- "RPC and REST on 127.0.0.1" --> docker
```

| Path | Responsibility |
| --- | --- |
| `crates/core` | Network files, node traits and errors. Knows nothing about Docker or HTTP |
| `crates/runtime` | Docker containers, volumes and ports |
| `crates/adapters` | One driver per implementation |
| `crates/engine` | Everything a client can do |
| `crates/cli`, `apps/desktop/src-tauri` | Thin clients |
| `apps/desktop/src` | The interface. Only `api.ts` talks to Rust |

### Design rules

1. **Behaviour belongs in the engine**, so that the app and the command line both get it.
2. **Docker is the source of truth.** Do not store what is running anywhere else.
3. **Types are generated.** `cargo test --workspace` writes `apps/desktop/src/bindings`. Commit the result and never
   edit it by hand.

### Adding an implementation

1. Add a `NodeKind` in `crates/core`.
2. Write a `Driver` and a `LightningNode` in `crates/adapters`.
3. Add it to `crates/engine/tests/contract.rs`. It is done when the contract passes.

## Checks

For documentation changes, preview the Markdown, follow relative links and try changed examples.
For code changes, run the checks from [CI](.github/workflows/ci.yml) in the repository root.

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
pnpm --dir apps/desktop format:check
pnpm --dir apps/desktop build
pnpm --dir apps/desktop test
```

`pnpm --dir apps/desktop format` formats Rust and frontend code. The desktop build runs TypeScript checks.

### Docker integration tests

Run the suite closest to your change. These tests start real nodes and clean up after themselves.

```bash
cargo test -p boltyard-engine --locked --test routes -- --ignored
```

Replace `routes` with a suite from [the engine tests](crates/engine/tests).

| Area | Suites |
| --- | --- |
| Payments and routing | `routes`, `hold`, `offers`, `autopay`, `statistics` |
| Network setup and data | `templates`, `automine`, `snapshots`, `transfer`, `memory` |
| Node behavior | `command`, `contract`, `litd`, `ports`, `resilience`, `shutdown` |
| External services ([weekly](.github/workflows/network.yml)) | `tor`, `tunnel`, `lnc` |

For `command` and `contract`, [build the LDK Server image](docs/configuration.md#ldk-server)
or append `--skip ldk` after `--ignored` as CI does. The `litd` and `tor` suites require `curl`.
The weekly tests use external services, including public tunnels.

## Testing the Cashu mint

Use Node 24 or newer and Docker. Install the test wallet in a temporary directory, separate from
the desktop app. The script creates and removes its own regtest network. It pays both an LND and a
Core Lightning mint, spends the ecash after restarting the network, then restores a snapshot and
checks that the matching wallet state works again.

```bash
cargo build --locked -p boltyard-cli
wallet=$(mktemp -d)
npm install --prefix "$wallet" --ignore-scripts @cashu/cashu-ts@4.15.0
cp scripts/test-cashu.mjs "$wallet/"
node "$wallet/test-cashu.mjs" "$PWD/target/debug/boltyard"
```

## Pull requests

- [ ] Keep the change focused and explain how to verify it.
- [ ] Use a [Conventional Commit](https://www.conventionalcommits.org) title such as `fix(engine): wait for channels to reconnect`.
- [ ] Add tests for changed behavior and list the checks you ran.
- [ ] Include regenerated bindings if the API changed.
- [ ] Include light and dark screenshots for interface changes.
- [ ] Update the [README](README.md) or the relevant [guide](README.md#guides) for user-facing changes.

Keep your branch current with `main` and resolve review conversations. Once CI passes,
maintainers squash or rebase the pull request.

## Releases for maintainers

Every version has a file in `changelog`, such as `changelog/0.0.1.md`. The app shows them under **What's
new**, and opens that by itself after an update. Write the date on the first line, one sentence about the
release, then `-` lists under **Highlights**, **Improvements**, **Fixes** and **Upgrading**, with every item on
one line. Describe the change from a user’s perspective. A picture only shows on GitHub.

The GitHub release has the same text, with the downloads below it. `scripts/release-notes.sh 0.0.6` prints it.

1. Set the new version in `Cargo.toml` and `apps/desktop/package.json`, add its changelog, run
   `cargo check` to update `Cargo.lock`, and merge that. A test checks that the versions match.
2. Tag the merged commit and push the tag, such as `git tag v0.0.1 && git push origin v0.0.1`.
3. GitHub builds the downloads and creates a draft release, which only maintainers can see.
4. Try the downloads and publish the draft.

`scripts/package-macos.sh` and `scripts/package-linux.sh` build the same files into `dist` on your own
computer. Never publish those: they contain the names of your folders, such as your user name.
