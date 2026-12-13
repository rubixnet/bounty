# Step 5 timed walkthrough (Exit Gate 2)

Gate: an unfamiliar reviewer audits a multi-hour test Project and tells real
struggle from a scripted LLM loop in under 2 minutes. A human runs this
script and fills in the result table. The automated proxy test
(`crates/traction-server/tests/review_proxy.rs`) only checks that the
scripted loop's top Anomaly Pin is on screen at first load; it does not
replace this timing.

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

1. The facilitator starts both fixtures' server and signs the reviewer in
   at `/auth/review`.
2. Hand the reviewer the review URL of the first submission
   (`/review/submissions/<id>`), then the second. No other help, no hints
   about the page.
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

The maintainer deferred the qualifying run to [Step 6 Ticket 30](../.scratch/step-6/issues/30-readable-anomaly-pins.md) on 2026-12-13. The assisted attempt below records the UI feedback. A fresh reviewer and a timed pass are required for final sign-off.

| Date | Reviewer (anonymous id) | Unfamiliar? | First shown | Named Project | Correct? | Reason given | Seconds | Pass (< 120 s)? |
|------|-------------------------|-------------|-------------|---------------|----------|--------------|---------|-----------------|
| 2026-12-13 | R1 | Unconfirmed | B | B | Yes | The facilitator recalled file-change velocity and friction. The reviewer needed extra context about Traction and found Anomaly Pins and Friction Arcs unclear. | About 60 after extra context. Time from the first review URL is unknown. | No. Assisted attempt. |
