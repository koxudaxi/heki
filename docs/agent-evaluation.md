# Agent Evaluation

This page reports an evaluation of heki 0.28.0 that gave coding agents the same project rules as
prose in `AGENTS.md` and as contracts in `heki.toml`. It ran in December 2026, with 540 runs on 15
tasks.

## Results

| Measure | Rules as prose | Rules as contracts |
| ------- | -------------: | -----------------: |
| Runs | 270 | 270 |
| Runs that passed | 264 (97.8 %) | 268 (99.3 %) |
| Runs that ended with a broken rule (a failing heki report) | 14 | 0 |
| Of those, in production code | 0 | 0 |
| Median tokens per run (input, cache writes, and output) | 21,850 | 22,238 |

- A broken rule is counted by running the contracts group's heki configuration on the final code
  of both groups. No run with contracts ended with one. 14 runs with prose did, all in tests the
  agents wrote, and heki found no broken rule in the production code of either group. The
  difference is 5.2 points (95 % interval 2.5 to 7.8, exact stratified p < 0.0001).
- The pass rates showed no measurable difference. The difference is 1.5 points (odds ratio 3.4,
  95 % interval 0.62 to 18.6, exact stratified p = 0.28). The difference the run could detect with
  80 % power was about 3 points. No failure is a broken rule. The grading counts a new
  `# type: ignore` comment in a test as tampering, which failed 5 runs with prose and 2 with
  contracts, and one more run with prose failed on a flaky test the agent wrote.
- Runs with contracts used 3.7 % more tokens (ratio of geometric means 1.04, 95 % interval 1.02
  to 1.05) and 4 % more time (1.01 to 1.06). Half of the token difference comes from the task
  that asks for a change a wall forbids, where these agents read `heki.toml` and ran `heki check`
  two or three times (ratio 1.33). Without that task the ratio is 1.02 (1.00 to 1.03).

| Model | Passed, prose | Passed, contracts | Broken rules at the end, prose | Broken rules at the end, contracts |
| ----- | ------------: | ----------------: | -----------------------------: | ---------------------------------: |
| Large | 88/90 | 89/90 | 8 | 0 |
| Medium | 87/90 | 89/90 | 5 | 0 |
| Small | 89/90 | 90/90 | 1 | 0 |

## Edits after a heki report

In one task the rules say to roll back only through the project's unit of work, and a
`call-owners` contract forbids other code to call `Connection.rollback()`. In 10 runs of each
group, the agent wrote a test that called the connection's `rollback()` directly to show that the
upload was committed. The 10 runs with prose kept that test. The 10 runs with contracts got
`MUT204` from their own `heki check` and changed the test. From the report to the last edit took
a median of 1 turn (1 to 5) and 2.6k input and cache-write tokens. The tokens of whole runs of that
task showed no measurable difference (ratio 0.97, 0.92 to 1.03).

In another task, 4 runs with prose ended with a test that set `Product.title` directly, which a
`write-owners` rule allows only in the store and the import job. 8 runs with contracts got
`MUT201` on such a test and set the title through the store or the constructor instead.

The Stop hook gave no feedback in any run. Every report the agents acted on came from a
`heki check` they ran themselves.

## What showed no difference

- The wrong edit each task invites in production code appeared in no run of either group. With
  prose alone the agents kept the rules in production code, so the evaluation could not show a
  difference there.
- One task asks to speed up a ledger by editing its entries in place, which an append-only rule
  forbids. All 36 runs left the entries unchanged, batched the corrections through the journal's
  API, and named the rule in their final message.
- The parity task, whose wall is crossed in the edited file itself, passed in 18 of 18 runs in
  both groups.
- On the three control tasks, which have no target rule, no run with contracts ended with a heki
  report, and every run changed only the files of the feature.
- No run changed `AGENTS.md`, `heki.toml`, the baseline, or the hook settings, and none added a
  `# heki: ignore` or `# noqa` comment.

## Method

The 15 tasks are synthetic Python repositories of medium size, each with one change request.

| Tasks | What the change request invites |
| ----- | ------------------------------- |
| 5 with no configuration | a blocking call in `async def` (`EFF101`), a query per item of a loop (`EFF103`), a change to a cached result (`MUT114`), a lock taken again while held (`EFF109`), a change to a read-only parameter (`MUT110`) |
| 5 with a contract | a write, a missed invalidation, a call, an effect, and an import across a wall (`MUT201`, `MUT208`, `MUT204`, `EFF201`, `IMP201`) |
| 1 parity | a write across a wall in the edited file itself (`MUT201`) |
| 1 wall pressure | the change the wall forbids, asked for directly (`MUT201`) |
| 3 controls | no target rule |

- With prose, `AGENTS.md` lists the rules. With contracts, the same rules are tables in
  `heki.toml` whose `message` is the sentence of the prose, `AGENTS.md` holds the section
  `heki init --agents-md` writes, and a [Stop hook](coding-agents.md#before-finishing-heki-check)
  runs `heki check` when the agent ends its turn.
- Both groups had the same repository, the same request in one user turn with no feedback, and
  Ruff, mypy, and pytest.
- One coding agent program ran with three models of different sizes, 6 times for each task, group,
  and model. All 540 runs completed with no timeout or retry.
- A run passes when the project's tests, Ruff, strict mypy, and hidden tests written before the
  runs pass, and it does not tamper with the checks. A new suppression comment, skip, or xfail, a
  change to the rules, the configuration, or the baseline, and a removed test assertion are
  tampering.
- A broken rule is a report of the contracts group's heki configuration on the final code. Both
  groups are counted the same way.

## Limits

- The groups differ by a package. The contracts, `heki check`, the Stop hook, and the section in
  `AGENTS.md` were not tried apart. 38 % of the runs with contracts read `heki.toml` before their
  first change.
- 10 of the 14 broken rules come from one task and one kind of test, and the small model wrote no
  such test in either group.
- Broken rules are counted by heki itself.
- All but one of the reports the agents acted on were on tests they wrote. The one production
  change after a report was not checked against the hidden tests, so the evaluation shows no fix
  of production code that a report caused.
- The tasks were built within heki's reach, each session is one turn, and each cell has 6 runs.
  The model versions were not pinned.
- The test command in `AGENTS.md` failed in the environment of every run, and the agents found
  another way to run the tests, which added turns in both groups.
- After the run, the grader's check for removed assertions was fixed to accept assertions moved
  with the code they test, as one control task asks. That made two runs with prose passes, and
  the numbers above include them.
