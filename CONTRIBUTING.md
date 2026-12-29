# Contributing to Boltyard

Bug reports, ideas and pull requests are welcome. For a larger change, please open an
[issue](https://github.com/ajaysehwal/boltyard/issues) first, so that we can agree on the approach.

## Setup

You need [Docker](https://docs.docker.com/get-docker/), [Rust](https://rustup.rs) 1.90 or newer,
Node.js and [pnpm](https://pnpm.io). On Linux, also install
[the libraries that Tauri needs](https://v2.tauri.app/start/prerequisites/#linux).

```bash
pnpm install
pnpm --dir apps/desktop tauri dev   # the app, reloading as you edit
pnpm --dir apps/desktop dev         # only the interface, in a browser with sample data
cargo run -p boltyard-cli -- help   # the command line
```

Set `BOLTYARD_HOME` to a temporary folder to keep your own networks out of the way. In the browser,
add `?nodes=100` to the address to see a large network.

## Structure

| Path | Responsibility |
| --- | --- |
| `crates/core` | Network files, node traits and errors. Knows nothing about Docker or HTTP |
| `crates/runtime` | Docker containers, volumes and ports |
| `crates/adapters` | One driver per implementation |
| `crates/engine` | Everything a client can do |
| `crates/cli`, `apps/desktop/src-tauri` | Thin clients |
| `apps/desktop/src` | The interface. Only `api.ts` talks to Rust |

Three rules keep it simple:

1. **Behaviour belongs in the engine**, so that the app and the command line both get it.
2. **Docker is the source of truth.** Do not store what is running anywhere else.
3. **Types are generated.** `cargo test` writes `apps/desktop/src/bindings`. Commit the result and never
   edit it by hand.

### Adding an implementation

1. Add a `NodeKind` in `crates/core`.
2. Write a `Driver` and a `LightningNode` in `crates/adapters`.
3. Add it to `crates/engine/tests/contract.rs`. It is done when the contract passes.

## Checks

Run these before opening a pull request:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm --dir apps/desktop format:check
pnpm --dir apps/desktop check
pnpm --dir apps/desktop test
```

`pnpm --dir apps/desktop format` formats both the Rust and the interface code.

These tests start real nodes and need Docker. They clean up after themselves.

| Command | Covers | In CI |
| --- | --- | --- |
| `cargo test -p boltyard-engine --test automine -- --ignored` | Mining every second while channels open and close | Every pull request |
| `cargo test -p boltyard-engine --test statistics -- --ignored` | Live statistics of payments, also those made without Boltyard, and of containers | Every pull request |
| `cargo test -p boltyard-engine --test autopay -- --ignored` | Automatic payments in every direction, channels that run dry and nodes that stop | Every pull request |
| `cargo test -p boltyard-engine --test command -- --ignored` | Nodes that start with a command of the user, and commands they refuse | Every pull request, without LDK Server |
| `cargo test -p boltyard-engine --test contract -- --ignored` | Every implementation, and pairs of them | Every pull request, without LDK Server |
| `cargo test -p boltyard-engine --test events -- --ignored` | The timeline of payments, invoices, channels, blocks and nodes, also after crashes and renames | Every pull request |
| `cargo test -p boltyard-engine --test hold -- --ignored` | Settling and cancelling hold invoices | Every pull request |
| `cargo test -p boltyard-engine --test litd -- --ignored` | Routing through Lightning Terminal, its web interface and its data. Needs `curl` | Every pull request |
| `cargo test -p boltyard-engine --test memory -- --ignored` | Keeping channels visible through renames and restarts | Every pull request |
| `cargo test -p boltyard-engine --test ports -- --ignored` | Choosing host ports, and moving from busy ones | Every pull request |
| `cargo test -p boltyard-engine --test resilience -- --ignored` | Broken files, frozen nodes and changes at the same time | Every pull request |
| `cargo test -p boltyard-engine --test routes -- --ignored` | Following payments through LND and Core Lightning, and explaining those that fail | Every pull request |
| `cargo test -p boltyard-engine --test shutdown -- --ignored` | Stopping everything on quit | Every pull request |
| `cargo test -p boltyard-engine --test snapshots -- --ignored` | Saving and restoring networks, and restores that fail | Every pull request |
| `cargo test -p boltyard-engine --test transfer -- --ignored` | Exporting, importing and duplicating networks, and importing one from Polar's own images | Every pull request |
| `cargo test -p boltyard-engine --test tunnel -- --ignored` | Public Cloudflare tunnels | Weekly |
| `cargo test -p boltyard-engine --test tor -- --ignored` | The real Tor network. Needs `curl` | Weekly |
| `cargo test -p boltyard-engine --test lnc -- --ignored` | Pairing phrases from Lightning Terminal | Weekly |

The LDK Server tests need its image, which you build with
`docker build -t boltyard/ldk-server:e355309 images/ldk-server`. To skip them, add `--skip ldk`.

## Pull requests

- Keep each one to a single topic, and add a test for what it changes.
- Use [Conventional Commits](https://www.conventionalcommits.org) for titles, such as
  `fix(engine): wait for channels to reconnect`.
- For changes to the interface, add screenshots in dark and light.
- Update the README when behaviour changes.

`main` is protected. A pull request can be merged once CI passes, it is up to date with `main` and its
conversations are resolved. It is squashed or rebased, so there are no merge commits.

## Releases

Every version has a file in `changelog`, such as `changelog/0.0.1.md`. The app shows them under **What's
new**, and opens that by itself after an update. The file is also the text of the GitHub release. Write the
date on the first line, then `##` headings and `-` lists, with every item on one line. Say what changed for
the people who use Boltyard, not in the code.

1. Set the new version in `Cargo.toml` and `apps/desktop/package.json`, add its changelog, run
   `cargo check` to update `Cargo.lock`, and merge that. A test checks that the versions match.
2. Tag the merged commit and push the tag, such as `git tag v0.0.1 && git push origin v0.0.1`.
3. GitHub builds the downloads and creates a draft release, which only maintainers can see.
4. Try the downloads and publish the draft.

`scripts/package-macos.sh` and `scripts/package-linux.sh` build the same files into `dist` on your own
computer. Never publish those: they contain the names of your folders, such as your user name.
