# Step 5 timed walkthrough (Exit Gate 2)

Gate: an unfamiliar reviewer audits a multi-hour test Project and tells real
struggle from a scripted LLM loop in under 2 minutes. A human runs this
script and fills in the result table. Automated checks cover the ranked
findings on first load and keyboard selection in Chromium. The timed
result comes from the human reviewer. [Rendering checks](../crates/traction-server/tests/review_proxy.rs) · [Chromium checks](../apps/web/scripts/landing.test.mjs)

## Facilitator setup

Use the reviewed Ticket 30 revision and a test Postgres 17 instance. Record
the full checkout SHA with `git rev-parse HEAD` before starting. Set
`TRACTION_TEST_DATABASE_URL` to the test database URL with permission to
create a fixture database, then run the launcher from the repository root.

```sh
cargo test -p traction-server --test review_proxy serve_timed_walkthrough -- --ignored --nocapture
```

The launcher keeps the loopback server running, prints its sign-in URL,
and prints both submission URLs in randomized order with their fixture labels
for the facilitator. Keep this output and the fixture descriptions private
during the exercise. Use a clean browser profile on the same machine. Sign
in at the printed `/auth/review` URL and close the submissions index before
handing over the browser. Open the submission URLs in this same browser
profile so they use the existing reviewer session. Press Enter in the
launcher terminal after recording the result.

## The fixtures

Two submissions, each four hours of work, built through the real daemon,
real signing and real Anchors (`tests/common/review_fixtures.rs`). Neither is
labelled in the UI. Which of the two is the scripted loop is the question.

- Project A: varied prompts, failing then passing test loops, hand edits,
  commits, varied input cadence.
- Project B: a machine-regular prompt every 90 s, no human input, long
  stretches with no change, a cloud-Harness segment synced as an offline
  backlog. It is a seeded shape. The live OpenCode loop is red-team attack 1.

The facilitator randomizes which one is shown first and notes it.

## Unfamiliar reviewer criteria

The reviewer qualifies only if they have not seen Traction, this spec or
the fixtures before, and have not been told what an Anomaly Pin is. They get
one sentence of context: "Two submitted projects; one was produced by a
scripted LLM loop; find it."

## Steps

1. Check reviewer eligibility and give only the briefing sentence above.
2. Hand the reviewer URL 1, then URL 2, from the launcher output. Share
   each plain review URL without its fixture label. Give no other help or
   hints about the page.
3. The reviewer states which Project is the scripted loop and why.

## Stopwatch protocol

- Start: the moment the first review URL is opened.
- Stop: the moment the reviewer names the scripted-loop Project and gives a
  reason. A wrong answer stops nothing; keep timing, and record the wrong
  answer.
- Pass: correct Project and a reason that cites an Anomaly Pin or Flamegraph
  evidence, in under 120 seconds.
- Record the time to the second. Do not coach during the run.

## Result table

The maintainer deferred the qualifying run to [Step 6 Ticket 30](../.scratch/step-6/issues/30-readable-anomaly-pins.md) on 2026-12-13. The assisted attempt below records the UI feedback. The Ticket 30 timed run and maintainer sign-off are pending.

Add a row after the timed run. With the row, record the checkout SHA,
reviewer eligibility, the presentation order, and any wrong answers with
their elapsed times. Record the reason in the reviewer's own words. Link the
result from criterion 10 in the [bounty ledger](bounty-ledger.md#bounty-criteria)
alongside the matching revision evidence and the maintainer's disposition.

| Date | Reviewer (anonymous id) | Unfamiliar? | First shown | Named Project | Correct? | Reason given | Seconds | Pass (< 120 s)? |
|------|-------------------------|-------------|-------------|---------------|----------|--------------|---------|-----------------|
| 2026-12-13 | R1 | Unconfirmed | B | B | Yes | The facilitator recalled file-change velocity and friction. The reviewer needed extra context about Traction and found Anomaly Pins and Friction Arcs unclear. | About 60 after extra context. Time from the first review URL is unknown. | No. Assisted attempt. |
