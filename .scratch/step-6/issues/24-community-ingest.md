# 24 — Ingest a community Adapter event

**What to build:** Let a third-party Adapter submit a valid content-free event through the public HTTP contract or `traction ingest`.

**Blocked by:** 23 — [Publish a reproducible tracker comparison](23-comparison.md)

**Status:** ready-for-agent

**Scope:** [Step 6 spec](../spec.md#web-privacy-and-expansion). Work one ticket at a time in the same checkout. Run Cargo invocations serially.

## Acceptance criteria

- [ ] Publish versioned field definitions, a working community Adapter example, accepted source/identity rules, authentication, size limits and stable error responses. Define a legitimate identity for a community Adapter, accounting for the current closed Harness vocabulary.
- [ ] Drive the packaged CLI with an example event and submit the equivalent event through loopback HTTP. Show real daemon routing and persistence, including idempotency for a repeated event ID.
- [ ] Retain shared core validation, bearer token, Host/Origin checks, Unix socket contract, reserved-source restrictions and the daemon-only file watcher. Reject raw-content/unknown fields and external file mutations. Keep CLI errors value-free.
- [ ] Document compatibility for existing Adapters, offline behavior and how future integrations can use the spec. This ticket ships the contract and example only.
