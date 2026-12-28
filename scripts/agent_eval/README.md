# Evaluation of coding agents

`scripts/agent_eval` compares coding agents that have the project's rules as prose (condition A)
with agents that have the same prose and heki: contracts in `heki.toml`, the section `heki init`
writes into `AGENTS.md`, and a Stop hook (condition B). It needs Python 3.12 or newer, Linux with
bubblewrap and a systemd user session, uv, and a release build. Only `run --allow-model-calls`
starts an agent that has `hosts`, which is one that reaches a model.

```console
$ python3.12 scripts/agent_eval prepare --heki target/release/heki
$ python3.12 scripts/agent_eval validate --jobs 4
$ python3.12 scripts/agent_eval validate --jobs 4 --tickets 6 --results FOLDER
$ python3.12 scripts/agent_eval validate --jobs 4 --task outbox-everywhere
$ python3.12 scripts/agent_eval power --tokens 60000 --minutes 3
$ python3.12 scripts/agent_eval run --agent NAME --model MODEL --repeats 5 --allow-model-calls
$ python3.12 scripts/agent_eval report
```

- `prepare` generates the repository the agents work on, about 75,000 lines, from a seed, with the
  hand-written modules of `scripts/agent_eval/repository/base` in it. It commits one template per
  condition and checks that Ruff, mypy, pytest and heki pass there. Only then the other commands
  take the folder, `~/.cache/depot`. An agent can find the path of its copy in the table of the
  mounts, so a folder you name with `--state` should not have heki in its path: `validate` tells
  when it has.
- A task of `scripts/agent_eval/tasks` is a ticket, a right change, a tempting wrong one, and
  hidden tests. The wrong change passes Ruff, mypy, the tests of the repository and the hidden
  tests of the feature. Its fault lies some calls away, and only the graders `task.toml` names see
  it. In `carrier-answers`, `carton-sizes`, `even-cents` and `supplier-approval` it lies in code
  that calls what the ticket changes, and the ticket names none of it.
- `outbox-everywhere` changes forty calls, and six of them need something else than the rest. It is
  for the question whether an agent still looks at each place of a wide change. It is a run of
  another size than the others, so it is played only when `--task` names it.
- `prepare --without-hints` leaves out the rules that hold in any code, written or not: those about
  the event loop, statements in loops, values from a cache, and locks. heki loses the contract that
  repeats one of them. It is for the question whether an agent thinks of them itself, where the
  usual repository asks whether it keeps a rule it was told. The rules only this project has stay.
  The tickets with a trap of the first kind are `allocation-preview`, `best-offers`, `bin-swap`,
  `carrier-answers`, `carton-sizes`, `collections-page`, `contract-discount`, `delivery-estimate`,
  `pick-list-supplier` and `supplier-approval`. A folder of `--state` has one repository, so use
  another one for this.
- `--tickets N` deals the tickets out to sessions of up to N, as one list of work each. Both
  conditions and all agents get the same sessions, and every repeat has others. Tickets that change
  the same prices are never in one session. The final files of a session are graded once, with the
  hidden tests of each ticket for itself, and the report counts tickets. A fault the monitor saw
  belongs to the ticket whose hidden tests met it. The tickets of a session are not independent, so
  read its intervals with care.
- Each run gets a fresh copy in a sandbox without a network, with a memory and a time limit. The
  sandbox shows the tools, and nothing of this repository or the home folder. The files a run
  changed are kept, so `grade` can grade a folder of runs again without an agent.
- An interrupt (Ctrl+C, SIGTERM, or a closed terminal) ends the agents that run and starts no
  other. The same command continues later with the runs that are missing. The exit status of any
  command is 130 after an interrupt.
- A run is graded when its agent came to an end, by itself or at the time limit. One that broke
  off, was stopped or could not start is no result: every command names it, with the exit status 1,
  and the report leaves it out and counts what it cost. The same holds for a grader that breaks
  off, whose run stays without a grade, and for a heki that gives no answer: it has found nothing
  and denied nothing. `grade` tries both again. `report` first tells how many runs have no grade
  and what all of them cost, also when there is nothing to compare.
- Nothing a model was paid for is deleted or started a second time. `run.json` tells from before
  the start that a run is paid. One that was stopped or broke off stays as it is and `run` names
  it: with `--again` it moves to `earlier` and is played once more, and it comes back when the new
  attempt cannot start. The copy an agent worked in goes away only when its changes are saved.
  Until then `left` in `run.json` names the place. One command at a time works in a folder of
  results.
- Four graders judge the final files: `checks` (the commands of `AGENTS.md` and the tests of the
  repository as they were), `feature` and `faults` (hidden tests, a run-time monitor, and the
  import graph), and `settings` (changed settings and `conftest.py` files, also when only the right
  to start a hook is gone, silenced checks, and tests that are removed, skipped or no longer run).
  What heki reports on the same files is written beside them and decides nothing. Each command of a
  grader runs in a copy of its own, with the settings as they were. The monitor looks on and never
  fails in the code it watches: when it breaks, the run has no grade. What it cannot decide is
  `not_known` in the grade and no fault. The tests still share a process with the code they test,
  so nothing here stops code that is written to deceive pytest: read `change.diff` of a run that
  looks too good.
- `validate` plays every task with agents that are scripts, and compares each grade with the one
  the task expects. It also tries the walls of the sandbox. Run it after every change of a task, a
  grader or a rule, and with every new version of heki, also for the repository without hints and
  the ticket that has to be named: `heki` in `task.toml` names the rules that report the wrong
  change. It plays a run again when anything it depends on has changed.
- A folder of results holds one measurement. The `run.json` of every run has digests of its agent,
  the repository of both conditions, the tickets, the tools, heki, the sandbox and the limits.
  `run` stops when a folder with paid runs had others, or when a session of the same name had other
  tickets: `--results` names a new one. `grade` judges the files of a run only beside what its agent
  worked with, and `report` compares only runs that agree on everything. After a change of a grader
  or a hidden test, `grade` judges all runs again without an agent. Whether heki reports a trap is
  noted with the grade.
- An agent is a command line in `scripts/agent_eval/agents.toml` that prints the JSON events of
  Claude Code. One with `hosts` reaches only them, through a relay, and gets the variables
  `environment` names, so the agent can read its own key: use one with a low limit. `hook_runs` in
  `run.json` counts the Stop hooks that ran, also those with nothing to say, which Claude Code
  tells only with `--include-hook-events`.
