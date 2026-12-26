# Contributing to Traction

## Propose a community Adapter

Start with the [local examples](docs/open-ingestion.md#try-the-examples).
Open a pull request with a short proposal in the description and a small,
reviewable change, such as a documented signal mapping and a synthetic fixture.
Keep third-party code outside the daemon. The [v1 contract](docs/open-ingestion.md#community-identity)
already provides the identity, transport and validation.

### Proposal checklist

- [ ] Name the maintainer, host, versions, operating systems and Adapter namespace.
- [ ] Map each observed host callback to a Traction Event. Identify missing signals,
      failure and cancellation paths, and potential duplicates with built-in Adapters.
- [ ] List every retained field, where it goes and how long it lives. Explain how
      raw text, credentials and user identifiers stay out of events and logs.
- [ ] Describe explicit opt-in, Device Pause, disabling and uninstalling the Adapter.
- [ ] Explain offline behavior, delivery timeouts, retry limits, duplicate handling
      and what happens when the daemon refuses a request.
- [ ] Give reproducible test commands, host and Traction revisions, results and
      untested platforms. Use synthetic data only. Include a retry, pause, stopped
      daemon and a rejection that never echoes its input.
- [ ] State the code and fixture licenses. Contributions here fall under [AGPLv3](LICENSE).

### Unimplemented example proposal

**Local Tutor 0.1** is a fictional editor assistant. A volunteer maintainer
would test its Linux desktop helper under `org.example.local-tutor`. After
opt-in, session-open and session-close callbacks would map to `SESSION_START`
and `SESSION_END` for a local model. It exposes no turn boundaries. The helper
would keep a random session key in memory until close and send only the required
fields plus the selected Project folder. It would drop unavailable or refused
events, respect Device Pause and keep no backlog. Disable the extension to
detach its callbacks or remove it to uninstall. Code and synthetic fixtures
would use AGPLv3. There is no implementation or test evidence yet.
