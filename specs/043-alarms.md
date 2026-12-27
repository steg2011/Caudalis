# Spec 043: The alarm page

- Branch: ui/alarms
- Status: Done
- ADRs relied on: 0005, 0007, 0008, 0016

## Goal

An operator sees at a glance what is wrong now, how urgent it is, where it is, and whether somebody has it in hand. The owner calls it one of the
pages on which operators spend most of their time. Until now the page was a list of the last 1,000 messages of one node.

## Out of scope

- What cameras and loops detect: spec 044 puts it on this page.
- Sending alarms elsewhere, by mail or telephone.
- Hiding an alarm for a while (shelving), and alarms for one operator only.

## Assumptions

- **A1** An alarm **stands** while something is wrong and **ends** by itself when it is not. Each node works out what stands from what it knows of the
  road, so every node has the same list, and one that takes over has it already. Some things only happen, such as a refused override. They are in the list as
  ended.
- **A2** An alarm leaves the list when it has ended **and** an operator has acknowledged it. So what happened while nobody looked is still there.
- **A3** To acknowledge says "I have seen it". It changes nothing on the road, so any node that serves operators takes it, whether in control or not. The
  nodes tell each other every 5 s, and at once when somebody acknowledges. If an alarm comes back after it was acknowledged, it is new.
- **A4** Acknowledgements are in memory only. If all nodes stop, what still stands is new again, which is the safe way round. That somebody
  acknowledged is in the history, with the name.
- **A5** PROVISIONAL priorities, for a person to decide. *Critical*: nobody is in control. *High*: people may be misled or nobody can act: a field
  processor or a node is silent, a plan is not on all its signs, nobody drives some signs. *Medium*: a sign is dark, silent or refuses, or is blank because
  nobody knows what it should show. *Low*: for information, such as a sign in the hands of somebody at its cabinet, or signs on another field processor.
- **A6** One cause is one alarm. If a field processor is silent its signs are named in that alarm and have none of their own.
- **A7** Something must have been right for 3 s before its alarm ends, so that one that flickers is not many.
- **A8** At most 500 ended alarms wait. After that the least urgent and oldest go.
- **A9** The page makes a sound for a new critical or high alarm only if the operator switched it on. It is kept in the browser.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-19 | A plan that is not on all its signs is an alarm as long as that is so |
| INV-21 | What stands is worked out from reports of field processors, and is kept nowhere |
| INV-24 | A node that is not ready gives no list, as before |

## Acceptance criteria

- [x] **AC1** A silent field processor, a dark sign, a silent node and an incomplete plan each stand while it is so, and end by themselves after it.
- [x] **AC2** One that has ended stays until somebody acknowledges it. One that was acknowledged and comes back is new.
- [x] **AC3** An acknowledgement at one node is known at the others, and after a change of control.
- [x] **AC4** Signs of a silent field processor have no alarm of their own.
- [x] **AC5** Only an operator may acknowledge, and the history has who did.
- [x] **AC6** Every kind has a section in the runbook.
- [x] **AC7** The page shows the most urgent first, filters by priority and by words, leads to the place on the map, and acknowledges one or all that are
  shown. Every other page shows how many are new.

## Test plan

| Criterion | Test |
|---|---|
| AC1 to AC4 | `crates/sim/tests/alarms.rs`, and the tests in `crates/core/src/alarms.rs` |
| AC5 | `an_operator_acknowledges_an_alarm` in `crates/api/tests/api.rs` |
| AC6 | `inv_14_19_every_alarm_is_explained` in `crates/cli/tests/runbooks.rs` |
| AC7 | `ui/src/alarms.test.ts`, and tried in a browser |

## Handoff

- **Done:** everything above. `crates/core/src/alarms.rs` keeps the list, `crates/core/src/site/standing.rs` works out what is wrong, and
  `ui/src/Alarms.tsx` is the page.
- **No existing message changed.** `caudalis/alarm/v1` is new, and so is the bus subject `node.NODE.alarms`. The rights for it are written by
  `caudalis-node bus-users`: write them again on every bus when this release is installed. Until then nodes do not tell each other what was acknowledged.
- **The history** has when an alarm began, ended and was acknowledged. Only the node in control writes the first two. The tab "History" of the
  page has them only since that node started. The database has the rest, and no page reads it yet.
- **Next:** spec 044 adds what detectors see.
- **Failing or blocked:** nothing.
