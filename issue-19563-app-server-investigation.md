# Issue #19563 App-Server Investigation

## Summary

This patch adds public app-server regression coverage for the symptom shared by
#19563, #19690, and #20317: terminal target threads being treated as if they are
still streaming/resumable.

The public app-server boundary is behaving correctly after a completed,
interrupted, or system-error turn. Repeated `thread/read -> thread/resume ->
thread/unsubscribe` cycles from a second connection keep the thread terminal, do
not return an `inProgress` turn snapshot, and do not issue extra `/responses`
model requests.

The remaining CPU loop is in private Desktop renderer state, not app-server
lifecycle handling. The installed Desktop bundle shows the heartbeat automation
path repeatedly re-enters resume because terminal resumed threads are marked as
streaming/owner, later unsubscribed by inactive-owner cleanup, and reset to
`needs_resume`.

## Refreshed Issue State

Refreshed with `gh issue view` on 2026-05-06.

- [#19563](https://github.com/openai/codex/issues/19563) is open. The clean
  repro remains more than four heartbeat automations with `target_thread_id`.
  The latest relevant update on 2026-05-04 reports a regression in Desktop
  `26.429.30905` after an earlier report that `26.429.20946` looked fixed.
- [#19690](https://github.com/openai/codex/issues/19690) is open. It shares the
  suspicious terminal-turn restore symptom, but through normal conversation
  restore rather than the heartbeat automation trigger.
- [#20317](https://github.com/openai/codex/issues/20317) is open. It appears
  related to Desktop restore/resume state as well, especially path mismatch
  handling, but it is not the same narrow heartbeat CPU-loop repro.

I also re-read the directly linked/duplicate issues called out by these threads:
#10952, #16271, #19516, #18333, #19568, #19011, #19362, and the first-level
issues linked from those where staff comments appeared relevant.

I also checked GitHub's structured relationship/timeline data:

- #19563 has no formal GitHub sub-issues and no parent issue.
- Timeline cross-references add several related automation/restore/UI-state
  reports, including #16994, #17840, #17893, #19703, #19969, #20517, #20754,
  #20781, and #21360.
- #20754 reinforces the intended terminal UI behavior: once the underlying task
  is complete and persisted, Desktop should stop showing thinking/running.
- #20781 reinforces the Desktop stream-state fix shape: completed resumed
  threads should not remain in `streamingConversations`, should not trigger
  repeated full snapshots, and should not drive idle CPU.
- #20517 is a separate Windows path-canonicalization/running-thread overlap
  issue. It does not change the terminal-thread app-server contract covered by
  this patch.

OpenAI-staff signal from that reread:

- No OpenAI-staff comments currently appear on #19563, #19690, #20317, #19516,
  #19568, or #19011.
- The additional timeline-linked issues have no implementation-defining
  OpenAI-staff comments. #19703 has a collaborator request for `/feedback` logs,
  which does not change the intended behavior.
- #18333 has an OpenAI collaborator comment saying that broader Desktop
  MCP/session slowdown "will get fixed"; it does not define the
  `thread/resume` contract for terminal target threads.
- #19318 has an OpenAI collaborator comment saying cross-provider resume is by
  design unsupported. That means the #20317/#19362 archive/provider family
  should not be interpreted as requiring app-server to resume across
  incompatible providers.

Public framing should stay narrow: these issues share the pattern of Desktop
treating completed, interrupted, or failed target threads as streaming/resumable,
but the public app-server regression only proves the server contract. The
production Desktop bundle is the evidence for the likely client-side stream
ownership bug.

## Public Repo Patch

Added regression coverage:

- `codex-rs/app-server/tests/suite/v2/thread_resume_unsubscribe_regression.rs`
- `codex-rs/app-server/tests/suite/v2/mod.rs`

The regression module covers three terminal cases:

- Five completed target threads: repeated read/resume/unsubscribe keeps every
  thread at `ThreadStatus::Idle` with latest turn `TurnStatus::Completed`.
- Interrupted turn: repeated read/resume/unsubscribe keeps `ThreadStatus::Idle`
  and latest turn `TurnStatus::Interrupted`.
- System-error turn: repeated read/resume/unsubscribe keeps
  `ThreadStatus::SystemError` and a terminal latest turn.

In v2 app-server, a failed Responses API turn is represented at the thread
boundary as `ThreadStatus::SystemError`; the turn itself remains terminal
(`TurnStatus::Failed` in the normal failed SSE path). That is why the second
regression asserts `SystemError` for the thread and accepts a terminal failed
turn shape rather than expecting a separate failed thread status.

All three tests assert:

- A background/automation websocket connection can repeat the issue pattern.
- `thread/read` and `thread/resume` never return an `InProgress` turn snapshot.
- `thread/unsubscribe` reports `Unsubscribed` during the cycle and
  `NotSubscribed` after the final extra unsubscribe.
- The mock responses server sees no extra `/responses` requests beyond the
  original terminal turns, proving the resume/unsubscribe cycle does not restart
  model work.

Clippy cleanup from `just fix -p codex-app-server` also touched:

- `codex-rs/app-server/src/outgoing_message.rs`
- `codex-rs/app-server/tests/suite/v2/connection_handling_websocket.rs`

## Verification

Run from `codex-rs`:

```sh
cargo test -p codex-app-server thread_resume_unsubscribe_regression
cargo test -p codex-app-server thread_resume
cargo test -p codex-app-server thread_unsubscribe
just fmt
just fix -p codex-app-server
```

Observed results:

- `cargo test -p codex-app-server thread_resume_interrupted_thread_stays_idle_after_thread_unsubscribe_cycles`:
  passed, 1 test.
- `cargo test -p codex-app-server thread_resume`: passed, 33 tests on the
  current worktree.
- `cargo test -p codex-app-server thread_unsubscribe`: passed, 6 tests on the
  current worktree.
- `cargo test -p codex-app-server thread_resume_unsubscribe_regression`: passed,
  3 tests on the current worktree, including the five-completed-target repro
  shape and the cross-platform interrupted-turn regression.
- `just fmt`: passed.
- `just fix -p codex-app-server`: passed.

Per repo guidance, tests were not rerun after the final `fmt`/`fix` pass.

## PR-Ready Summary

Suggested title:

```text
Add app-server regression for terminal thread resume/unsubscribe cycles
```

Suggested body:

```md
## Summary

- Adds a v2 app-server websocket regression for Desktop-style background
  `thread/read -> thread/resume -> thread/unsubscribe` cycles against terminal
  threads.
- Covers five completed target threads, interrupted target threads, and failed
  Responses API turns surfaced as `ThreadStatus::SystemError`.
- Confirms app-server keeps terminal loaded threads terminal and does not issue
  additional `/responses` model requests during repeated resume/unsubscribe
  cycles.

## Findings

The public app-server boundary behaves correctly for this repro. The installed
Desktop bundle points to the remaining loop being in renderer resume/stream
ownership state: terminal `thread/resume` results are marked as streaming owner,
inactive-owner cleanup later unsubscribes them, and unsubscribe resets them to
`needs_resume`, which makes heartbeat hydration resume the same terminal target
again.

This PR does not apply the Desktop fix because the private Desktop renderer
source is not in this repository. It locks the app-server contract and documents
the client-side patch shape needed in the private source.

## Test Plan

- `cargo test -p codex-app-server thread_resume`
- `cargo test -p codex-app-server thread_unsubscribe`
- `cargo test -p codex-app-server thread_resume_unsubscribe_regression`
- `just fmt`
- `just fix -p codex-app-server`
```

## Desktop Investigation

The installed app inspected was `/Applications/Codex.app`, version
`26.429.61741`. The regression report in #19563 mentioned Desktop
`26.429.30905`, so this was checked against a newer installed build.

The production renderer bundle has these relevant behaviors:

1. Heartbeat automations with active target threads are collected by target
   thread id.
2. The heartbeat controller hydrates those threads with `thread/read`.
3. A renderer watch resumes target threads when the conversation is missing,
   `resumeState == "needs_resume"`, or stream role is missing.
4. The resume success path sends `thread/resume`, stores the returned
   `thread.status`, then unconditionally marks the conversation as streaming
   and sets stream role to `owner`.
5. The inactive-owner cleanup tracks conversations where stream role is
   `owner`, resume state is `resumed`, and there is no active view.
6. Completed/system-error terminal turns are not kept loaded by the inactive
   cleanup, so over the inactive-owner cap or after TTL they are unsubscribed.
7. Unsubscribe clears stream ownership and sets `resumeState = "needs_resume"`.
8. The heartbeat watch sees that state and resumes the terminal target again.

That creates the loop:

```text
heartbeat target -> thread/read -> thread/resume -> marked streaming/owner
-> inactive-owner cleanup -> thread/unsubscribe -> needs_resume
-> heartbeat target resumes again
```

The public regression proves app-server does not promote these terminal threads
back to active and does not issue extra model requests. The incorrect state
transition is Desktop-side stream ownership for terminal resume results.

### Remote App-Server Validation Boundary

The original plan called out using the public remote app-server path where
possible. I checked the public support surface:

- `codex` TUI has a `--remote ws://host:port` option for connecting to a remote
  app-server websocket.
- `codex app-server` documents `--listen ws://IP:PORT` as experimental and notes
  that loopback websocket listeners are appropriate for localhost and SSH
  port-forwarding workflows.
- The remote client initializes over websocket and can carry large
  `thread/resume` histories.
- The installed Desktop bundle contains the private heartbeat hydration path
  `hydrate-background-threads -> hydrateBackgroundThreads`, but the patchable
  Desktop bridge/scheduler source is not present in this public repo.

So the public websocket harness is the right public boundary for this patch: it
models multiple clients connected to the same loaded app-server process and
asserts the app-server contract directly. A full five-heartbeat Desktop
validation still requires the private Desktop renderer/automation source or a
test harness that can drive the installed app's private automation scheduler.

### Source Availability Check

The private Desktop renderer source needed for the final fix was not available
in this workspace during the investigation.

Checked:

- Public repo workspace: no Desktop renderer source containing
  `maybe_resume_success`, `inactive_thread_unsubscribed`,
  `hydrateBackgroundThreads`, `markConversationStreaming`, or the heartbeat
  resume state machine.
- Installed app bundle: production JavaScript was available after extracting
  `app.asar`, but source maps and TypeScript source were not present.
- Local reconstructed project view: generated from the production bundle under
  `/Users/pz/w/codex-issues/codex-app-internal-api-2026-05-06/reconstructed-project/`.
  This gave cleaner artifact paths such as
  `src/renderer/app-server/manager.js` and `src/renderer/app-entry.js`, but it
  is still reconstructed bundle output, not patchable private source.
- Additional local checkout `/Users/pz/.openclaw/workspace/codex`: no matching
  Desktop state-machine symbols or source files.
- Broader bounded home-directory file-name search outside `/Users/pz/w`: no
  patchable `app-server-manager` or Codex Desktop renderer source found.
- GitHub code/PR search under OpenAI-owned repositories found no public source
  or public PR containing `maybe_resume_success`, `markConversationStreaming`,
  or the related stream-ownership symbols.

Because of that, the public repo can only carry the app-server regression
contract and this investigation note. The actual behavior fix must be applied
in the private Desktop renderer source that owns resume/stream role state.

### Desktop Bundle Evidence

The installed production bundle was formatted locally for inspection. The
symbol names are minified, but the method names and log names are intact enough
to establish the state transition.

Local evidence artifacts:

- Raw bundle:
  `/Users/pz/w/codex-issues/codex-app-internal-api-2026-05-06/raw-js-chunks/webview/assets/app-server-manager-signals-DBUY-BE0.js`
- Pretty bundle:
  `/Users/pz/w/codex-issues/codex-app-internal-api-2026-05-06/reconstructed/pretty/webview/assets/app-server-manager-signals-DBUY-BE0.pretty.js`
- Reconstructed manager artifact:
  `/Users/pz/w/codex-issues/codex-app-internal-api-2026-05-06/reconstructed-project/src/renderer/app-server/manager.js`
- Reconstructed heartbeat watcher artifact:
  `/Users/pz/w/codex-issues/codex-app-internal-api-2026-05-06/reconstructed-project/src/renderer/app-entry.js`
- The bundle advertises
  `sourceMappingURL=app-server-manager-signals-DBUY-BE0.js.map`, but the source
  map was not present in the extracted app artifacts.

The class is minified as `vh`, but its construction path throws
`AppServerRequestClient hostId ... does not match AppServerManager hostId ...`
and the default manager accessor throws `Missing default AppServerManager`.
That makes the private source target more precise: the Desktop
`AppServerManager` implementation in the app-server-manager-signals source
chunk.

The heartbeat watcher entry point was also visible in the pretty `index`
bundle. In the installed build it collects active heartbeat automations with a
non-empty `targetThreadId`, sends those ids through `hydrate-background-threads`,
and then resumes targets whose conversation is missing, `needs_resume`, or lacks
a stream role. That provides the upstream edge from the `>4` heartbeat trigger
to the `AppServerManager` resume-success path.

Resume success marks every resumed thread as streaming owner, regardless of
whether the returned thread is active or terminal:

```js
e.markConversationStreaming(t);
e.setConversationStreamRole(t, { role: `owner` });
e.broadcastConversationSnapshot(t);

R.info(`maybe_resume_success`, {
  safe: {
    conversationId: t,
    latestTurnStatus: N?.status ?? null,
    markedStreaming: !0,
  },
});
```

Inactive cleanup only keeps genuinely active or in-progress conversations
loaded:

```js
shouldKeepConversationLoaded(e) {
  return e.threadRuntimeStatus?.type === `active`
    ? !0
    : e.turns.at(-1)?.status === `inProgress` && nf(e) == null;
}
```

The cleanup path only targets resumed owner streams, then resets unsubscribed
conversations back to `needs_resume`:

```js
if (t == null || t.resumeState !== `resumed` || n !== `owner`) {
  return;
}

let n = await this.requestClient.sendRequest(`thread/unsubscribe`, {
  threadId: e,
});

this.options.updateConversationState(e, (e) => {
  e.resumeState = `needs_resume`;
  e.threadRuntimeStatus = n;
});
this.clearConversationStreamOwnership(e);
```

The later resume decision re-enters if the conversation is missing, marked
`needs_resume`, or has no stream role:

```js
needsResume(e) {
  let t = this.conversations.get(e);
  return !t || t.resumeState === `needs_resume` || this.getStreamRole(e) == null;
}
```

### Why This Identifies The Private Source

This does not identify the exact private TypeScript file path. The installed
bundle was compiled without source maps, so the handoff patch uses
source-equivalent paths and names inferred from reconstructed artifacts. It does
identify the private source unit that needs changing: the source that emits the
`maybe_resume_success` log and owns Desktop's conversation stream-role state.

The reasoning is:

- The issue log sequence names `maybe_resume_success` and shows terminal turns
  being reported with `markedStreaming: true`.
- The installed Desktop bundle contains that same log call in the resume-success
  path.
- Immediately before that log, the same function unconditionally calls
  `markConversationStreaming`, sets the stream role to `owner`, and broadcasts a
  snapshot.
- The installed heartbeat watcher sends heartbeat `targetThreadId` values to
  `hydrate-background-threads`, then resumes targets whose conversation is
  missing, `needs_resume`, or has no stream role.
- The app-server regression added here proves the public server keeps completed,
  interrupted, and system-error threads terminal and does not create additional
  model requests through repeated `thread/read -> thread/resume ->
  thread/unsubscribe` cycles.
- The same Desktop bundle then shows why the loop repeats: inactive-owner
  cleanup unsubscribes resumed owner streams and resets them to `needs_resume`;
  the resume predicate later re-enters when a conversation is `needs_resume` or
  lacks a stream role.

Given those facts, the public app-server is a boundary to protect with tests,
but the behavior fix belongs in the private Desktop source that corresponds to
the bundle's resume-success/stream-ownership state machine. The intended fix is
to make that source mark a resumed conversation as streaming owner only when the
server reports an active thread, or the latest turn is actually `inProgress`.
Terminal turns should hydrate normally without becoming stream owners.

### Minimal Causal Trace

For a completed heartbeat target thread, the reconstructed Desktop state machine
forms this loop:

1. Heartbeat watcher observes an active heartbeat automation with a
   `targetThreadId`.
2. It calls `hydrate-background-threads`, then checks whether the target needs
   resume.
3. A target needs resume when its conversation is missing, its `resumeState` is
   `needs_resume`, or it has no stream role.
4. `AppServerManager` calls `thread/resume`.
5. Public app-server returns the target as terminal: completed targets remain
   `ThreadStatus::Idle` with latest turn `TurnStatus::Completed`.
6. Desktop resume-success state still unconditionally calls
   `markConversationStreaming`, assigns stream role `owner`, and logs
   `maybe_resume_success ... latestTurnStatus=completed markedStreaming=true`.
7. Inactive-owner cleanup sees a resumed owner stream that is neither active nor
   latest-turn `inProgress`, so it is eligible for cleanup.
8. Cleanup calls `thread/unsubscribe`, clears stream ownership, and changes the
   conversation back to `resumeState=needs_resume`.
9. The heartbeat watcher re-evaluates the same target and resumes it again
   because `resumeState=needs_resume` or stream role is missing.

The public regression proves step 5: app-server does not promote terminal
threads to active/in-progress and does not issue extra model requests. The
installed Desktop bundle proves steps 1-4 and 6-9. That is why a public
app-server lifecycle patch is not appropriate unless this regression starts
failing; the behavior fix is the Desktop step that incorrectly converts a
terminal resume result into stream-owner state.

## Private Desktop Patch Sketch

This source was not available in the public repo or installed app source maps.
The handoff patch sketch is in `issue-19563-private-desktop-patch.patch`.
Names should be adjusted to match the real private source file, but the logic is
the minimal intended fix: terminal resume results should not become streaming
owners.

## Expected Behavior After Desktop Fix

Terminal heartbeat target threads may still be hydrated and resumed for metadata,
but they should not become streaming owners. Without the owner stream role, the
inactive-owner cleanup should not unsubscribe them, and the heartbeat watcher
should not repeatedly re-resume them.

Live running turns should still become streaming owners, and legitimate resume
flows for active or in-progress work should continue to stream normally.

## Remaining Work

Apply and verify the Desktop patch in the private renderer source. A good
Desktop-side regression would create multiple active heartbeat automations whose
target threads are already completed, interrupted, or system-error, then assert
that the request log does not sustain a repeated
`thread/read -> thread/resume -> thread/unsubscribe` cycle for those targets.

## Completion Audit

Objective audited: prove the issue cause and confidently fix it.

Prompt-to-artifact checklist:

- Refresh #19563, #19690, and #20317:
  `Refreshed Issue State` records the `gh issue view` reread on 2026-05-06,
  including the May 4 regression report for Desktop `26.429.30905`.
- Re-read linked issues and OpenAI-staff comments:
  `Refreshed Issue State` records direct/duplicate issue rereads, structured
  relationship checks, timeline-linked issues, and the absence of
  implementation-defining OpenAI-staff comments for the main three issues.
- Keep public framing precise:
  `Summary` and `Refreshed Issue State` state that the shared symptom is
  terminal turns being treated as streaming/resumable, while root cause evidence
  comes from tests and the Desktop bundle, not assumption.
- Verify public app-server first:
  `codex-rs/app-server/tests/suite/v2/thread_resume_unsubscribe_regression.rs`
  models a loaded app-server with an owner websocket and a background
  automation websocket.
- Model the clean #19563 shape:
  `thread_resume_five_completed_threads_stay_idle_after_unsubscribe_cycles`
  creates five completed target threads and cycles them from the background
  connection.
- Cover #19690 terminal restore behavior:
  `thread_resume_interrupted_thread_stays_idle_after_thread_unsubscribe_cycles`
  verifies interrupted terminal turns do not become active/in-progress through
  resume/unsubscribe cycling.
- Cover failed/system-error terminal behavior:
  `thread_resume_system_error_after_thread_unsubscribe_cycles` verifies the
  system-error thread boundary remains terminal and does not restart work.
- Assert no active/in-progress snapshots:
  `assert_thread_with_terminal_turn` rejects any returned `TurnStatus::InProgress`.
- Assert unsubscribe cleanup:
  `assert_terminal_read_resume_unsubscribe_cycles` requires `Unsubscribed` on
  each cycle and `NotSubscribed` on the final extra unsubscribe.
- Assert no extra model requests:
  `assert_responses_request_count_remains` checks the mock `/responses` request
  count is unchanged after the resume/unsubscribe cycles.
- Run scoped public tests:
  `Verification` records current passing results for
  `thread_resume_unsubscribe_regression`, `thread_resume`, and
  `thread_unsubscribe`.
- Run Rust format/lint:
  `Verification` records passing `just fmt` and `just fix -p codex-app-server`.
- Avoid forcing a public lifecycle fix when regression passes:
  no app-server lifecycle code was changed; only regression coverage plus
  `just fix` clippy cleanups are present.
- Identify the private Desktop source area:
  `Desktop Bundle Evidence` names the extracted/reconstructed artifacts and the
  `AppServerManager` resume-success path that emits `maybe_resume_success`.
- Provide a private patch handoff:
  `issue-19563-private-desktop-patch.patch` sketches the targeted private
  source change: only mark resumed conversations streaming owner when the
  server reports an active thread or latest turn `inProgress`.

Satisfied in this public repo:

- Issue state refreshed for #19563, #19690, and #20317 on 2026-05-06.
- Public framing kept narrow: the shared symptom is terminal threads being
  treated as streaming/resumable; the server-side regression proves the
  app-server contract but does not claim the public server is the root cause.
- v2 websocket regression added for a second background connection repeatedly
  performing `thread/read -> thread/resume -> thread/unsubscribe` on a terminal
  loaded thread.
- Five completed target threads case covered with `ThreadStatus::Idle` and
  `TurnStatus::Completed`, matching #19563's clean `>4` heartbeat target shape.
- Interrupted target thread case covered with `ThreadStatus::Idle` and
  `TurnStatus::Interrupted`, matching #19690's expected terminal-turn behavior.
- Failed Responses API turn case covered with `ThreadStatus::SystemError` and a
  terminal latest turn.
- Repeated cycles assert no `TurnStatus::InProgress` snapshot is returned.
- Repeated cycles assert no extra `/responses` requests are issued beyond the
  original terminal turn requests.
- Final extra unsubscribe asserts `ThreadUnsubscribeStatus::NotSubscribed`,
  covering stale subscriber cleanup.
- Scoped app-server tests and formatting/lint commands passed.
- Public app-server patch is present as normal repo edits, so it can be
  committed directly from this worktree.
- Private Desktop handoff patch sketch is split out into
  `issue-19563-private-desktop-patch.patch`.

Not satisfied in this public repo:

- The Desktop renderer fix is not applied, because the private source that owns
  `maybe_resume_success`, stream ownership, inactive-owner cleanup, and
  heartbeat hydration was not available locally.
- End-to-end Desktop validation with five heartbeat automations is not run,
  because the patchable Desktop source and test harness are not present.

Confidence statement:

The public app-server is covered by regression tests and should not need a
lifecycle fix for this repro. The installed Desktop bundle provides the direct
state-machine evidence for the remaining loop, and the private patch sketch
targets that state transition only: terminal resume results should not become
streaming owners.
