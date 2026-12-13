# 30. Explain Anomaly Pins and complete the timed reviewer walkthrough

**Status** Scheduled after [Ticket 29](29-criteria-ledger.md)

During the assisted Step 5 walkthrough, the reviewer reported using file-change
activity to compare the submissions and struggled to understand the pins.
The two pages showed four findings and one finding, both with Yellow Triage.
The distinction was buried in internal labels such as
`impossible_offline_cloud_session` and `engine_reason`.

On 2026-12-13 the maintainer moved this UI work and the qualifying walkthrough
to the last Step 6 ticket. The walkthrough and sign-off are human steps.

## What to build

Show a plain-language title and a short explanation for each Anomaly Pin on the
submission review page. A reviewer should be able to tell what Traction observed,
why it matters, and which part of the timeline to inspect.

Suggested intro copy for the pin list.

> Traction found activity or build details worth checking. Findings are listed
> in priority order. Select a finding to see its time range on the timeline.

| Finding | Suggested title | Suggested description |
| --- | --- | --- |
| `impossible_offline_cloud_session` | Cloud AI time marked offline | Traction recorded cloud AI activity during this period, which the server marked as offline. Check the activity around this time. |
| `zero_change_stretch` | Activity without file changes | Traction recorded activity during this stretch without any recorded file changes or commits. |
| `offline_buffered` | Activity synced later | This activity was uploaded later in a batch. Manual work and local AI can legitimately happen offline. |
| `self_built` | Build signature unavailable | Traction could not verify a CI build signature for the daemon that collected this activity. This finding calls for a routine spot check. |

## Acceptance criteria

- [ ] Show the total as “1 finding” or “4 findings”, with an empty state for zero.
  Make each `#1`, `#2`, and subsequent number visibly a rank within that
  submission. Show the severity and duration in text.
- [ ] Render the title and description on first load. Use the reason code to
  explain generic `engine_reason` pins. Give unknown codes a readable fallback
  and make exact codes available in technical details.
- [ ] Preserve the review session boundary, audit data, ranking, and Triage
  behavior. Keep pin selection keyboard-accessible and verify that it moves
  the Flamegraph to the associated interval.
- [ ] Extend the existing rendering checks using both walkthrough fixtures.
  Verify that the four-finding submission explains its cloud-offline and
  zero-change findings at the top, and the one-finding submission explains build
  provenance. Cover the empty state and unknown-code fallback.
- [ ] Run the timed walkthrough with a fresh, unfamiliar reviewer after the UI
  change. Use the existing briefing and stopwatch rules and enter the result
  in the walkthrough table.
- [ ] Update the bounty ledger with the passing walkthrough, the final release
  revision, and verification evidence for that revision. Rerun any release
  checks affected by the UI change and obtain final human sign-off.

## References

- [Reviewer UI and pin navigation](../../step-5/issues/10-flamegraph-pins-and-frame-scrubber-ui.md)
- [Step 5 timed walkthrough](../../../docs/walkthrough-step-5.md)
- [Anomaly Pin definition](../../../GLOSSARY.md)
