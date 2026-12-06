# Server-seeded capture schedule: a checkable seed, not a proof of reality

Visual Proof Mode takes Frames at times the daemon alone used to choose (local jitter). A forked daemon could then pick times at will, and a reviewer could not tell whether a Frame was taken on schedule or staged. So the server issues each device a secret **Capture Nonce** in its heartbeat reply, rotated daily, and the daemon derives its scheduled times from it with one `traction-core` function: `interval = 60_000 + (u64::from_be_bytes(HMAC-SHA256(nonce, tₖ)[..8]) % 30_000)`, starting at the first 120 s boundary after the nonce was received. The server keeps every nonce it issued, so at submission it recomputes the schedule and flags a scheduled Frame whose `scheduled_at_ms` is not on it, or whose `captured_at_ms` is late (S3, Yellow, never Red alone). Without a nonce (a fresh install, or offline for more than 7 days) the daemon falls back to local jitter, recorded as `nonce_id: null` and shown, not flagged.

## What this proves, and what it does not

- It proves the device **knew the nonce** and **kept to its schedule**: the Frame's time was not picked by the user after the fact, and Frames cannot be backfilled at convenient moments, because every slot is fixed by a secret the user did not choose and the server can recompute.
- Frames are sealed into a Chain Link within about two minutes of their slot and the tip is anchored by the server on the next heartbeat. A slot's Frame therefore has to exist **in real time**: a screen cannot be staged afterwards.
- It does **not** prove the screen was real. A forked daemon also receives the nonce (the device must, to follow the schedule), so it can take Frames on schedule of a staged screen it prepared in advance. That fraud is in-the-moment work, not retroactive fabrication, and is what the Frames themselves (reviewed by a human and by Jev), the Three Clocks and the rest of the trust model are for.
- The nonce is a secret only against the user's *planning*, not against their device. It is held in memory and one owner-only data file, never in a bundle or a log, and removed with the account (`DELETE /v1/me`).

## Alternatives rejected

- **Local jitter only.** Nothing for the server to check; times are the daemon's word.
- **The server tells the daemon when to capture (push).** Needs an always-on connection and breaks offline work; a seed gives the same checkability with no new connection.
- **A per-slot signed token from the server.** Heavier and no stronger: a forked daemon obtains the tokens too.

## Consequences

- A heartbeat reply gains an optional `capture_nonce`; a device that never syncs, or whose server predates it, keeps working on local jitter.
- The schedule formula is a format: its vectors (`crates/traction-core/tests/capture_schedule_vectors.rs`) must not change without a new version.
- The nonce is rotated daily but old ones are kept for as long as Frames sealed under them can be submitted (`DELETE /v1/me` is the removal path).
