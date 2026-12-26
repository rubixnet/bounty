# Traction

Traction is an [AGPLv3](LICENSE) time tracker for people who build projects with AI.
Its local daemon separates Human Active Time from Agent Compute Time. It includes
Adapters for Claude Code, OpenCode and Codex CLI/Desktop.

## Build an integration

A community Adapter runs outside the daemon and reports individual Harness
lifecycle events. From the repository root, preview a synthetic event with
[Python](scripts/community_adapter_example.py) or [Node.js](examples/community-adapter/adapter.mjs).
Neither command starts tracking, reads a token or sends anything.

```sh
python3 -B scripts/community_adapter_example.py
node examples/community-adapter/adapter.mjs
```

Use `py -3` in place of `python3` on Windows. [v0.1.0](https://github.com/rubixnet/bounty/releases/tag/v0.1.0)
predates this API. Check an installed CLI with `traction ingest --help` and look
for `usage: traction ingest` (exit 1 on this revision).

In a **disposable VM only**, use Node.js 22.13+ to test delivery from this checkout
with the default Cargo target directory.

```sh
cargo build --locked -p traction-daemon --bin traction-daemon
node examples/community-adapter/adapter.mjs --fixture source
```

With an ingest-capable `traction` on the VM's PATH, run
`node examples/community-adapter/adapter.mjs --fixture installed` instead.
Both modes start a temporary daemon and check that two identical requests
produce one stored event.

Read the [Open Traction Ingestion Spec](docs/open-ingestion.md) for supported
signals and privacy rules. [Propose an Adapter by pull request](CONTRIBUTING.md).
