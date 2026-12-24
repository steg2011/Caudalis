# Spec 018: Strengthening

- Branch: `m18/strengthen`
- Status: In progress
- ADRs relied on: 0002, 0003, 0004, 0007

## Goal

Nothing new. What is there is checked against the invariants from end to end, run with many more
seeds, tried with 5,000 field processors that all come back at once, and measured. What that finds is
put right.

## Out of scope

- New behaviour that no invariant asks for.
- Anything that waits for a decision: see `docs/review-queue.md`.

## Assumptions

- A1. The matrix is a file, `docs/coverage.md`, made from the names of the tests: a test that covers
  INV-NN has `inv_NN` in its name. A test compares the two, so that neither can be forgotten. It says for
  each invariant in which tier it is tested: in one crate, in simulation, against real servers.
- A2. Many seeds means 20,000 random runs in simulation, once, by hand: it takes about an hour. The
  number that `just sim` runs stays as it is.
- A3. The storm is played against real NATS servers and real nodes, with field processors that are the real
  sessions and links but have no signs behind them, in one program on one machine. It shows what a node
  and a bus server do then. What a network in the field adds is not in it. It is run by hand with
  `just storm`, because it takes the whole machine.
- A4. A lease store that has lost its data starts again at epoch 1, and every cabinet would refuse
  every command from then on (INV-05). So a node that asks for the lease says which epoch it has seen
  last, by its own log and tenures and by what it has read in the store about other holders, and the
  store never gives out one that is not higher. Nobody has
  to do anything then.
- A5. If a cabinet has seen a higher epoch all the same, it says so when it refuses a command. The node
  in control tells operators that, and does nothing else: a cabinet is less trusted than a node (ADR
  0004), and must not be able to take control away from it.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| all | Each has a row in the matrix. |
| INV-04 | The epoch goes on increasing though the lease store has forgotten it. |
| INV-05 | So a cabinet does not refuse the node in control. |
| INV-26 | Holds in the storm as well, for commands to field processors that are connected. |

## Acceptance criteria

- [ ] AC1: `docs/coverage.md` has every invariant with every test that covers it. An invariant that
  only some of its rule is tested for says what is missing.
- [x] AC2 (INV-04, INV-05): In simulation the lease store loses everything while a plan is in force. A node
  takes control under an epoch higher than all before, and its commands are carried out.
- [x] AC3 (INV-04): The model of the store and etcd give the same answers to requests that name an epoch.
- [x] AC4 (INV-05, INV-19): A node in control whose commands are refused because of their epoch raises an
  alarm, once in a tenure, and keeps control.
- [ ] AC5: 20,000 random runs keep every invariant. What they find is fixed and has its seed in a test.
- [ ] AC6 (INV-26): 5,000 field processors lose both sites at once and come back. The time until all are
  connected is measured, no node loses control or stops being ready because of it, and the canary
  is not interrupted for longer than 5 seconds after its own connection is back.
- [ ] AC7: The node in control, a field processor and the simulator have been profiled under load. What
  grows without end or takes an unreasonable share is fixed, or listed with its numbers.

## Plan

1. The epoch after a loss: `lease`, `etcd`, `core`, `sim`, the runbook (AC2, AC3, AC4).
2. The matrix (AC1).
3. The storm (AC6).
4. The profile, and what it finds (AC7).
5. Many seeds, last, on what the steps before have left (AC5).

## Handoff

- **Done:** step 1, the epoch after a loss. `just check` (491 passed) and `just integration` (40 passed).
- **Next:** a review of step 1 by a fresh agent, because it changes `crates/lease`, and then step 2. The run
  was ended here on purpose, so steps 2 to 5 have not been started.
- **Failing:** nothing.
- **Blocked:** the merge, until GitHub Actions runs.
- For step 4, seen while reading and not measured: each tick of the node in control looks at every command that
  it has sent in its tenure (`CommandDesk::on_tick`), and at every plan and override, deleted ones too; the event log
  is never trimmed; `Corridor` messages grow with it; an agent saves twice for each command.
- For step 5: 1,500 seeds (3,960 runs) were clean on `m15/field-hardening`. No long run was made after that.
