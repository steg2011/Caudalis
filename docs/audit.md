# Audit of the tests of the invariants

Made from 2026-12-24 on by a session of Claude Code that had not written the code. For each invariant in
`docs/invariants.md`: which tests hold it, whether they fail when the rule is broken, and what is missing.
`docs/coverage.md` has every test by name.

## How it was done

Each test was read. Then the rule was broken on purpose in the code, one line at a time, and the tests of the
crates that depend on it were run: first those of the crates and the simulation, then, for the adapter of etcd and
the programs, those against real etcd and NATS. The link between an agent and its sign drivers came last, after reading
it had shown a defect. A break that no test notices is a gap in the tests, unless it changes
nothing that anybody can see.

**119 lines were broken. The tests noticed 104, notice 11 more since this audit, and 4 breaks change nothing.** Three
of the 104 were tried only when the new tests were there. The eleven were these:

- Five in code that only the programs use, against real servers. The simulator has wiring of its own around the same
  rules, so it cannot see a program that forgets to ask them.
- Three in the link to the sign drivers.
- One in the order of the slots, and one in the reason given for a malformed event.
- One that made a test wait for ever instead of failing.

Two rules were really broken, and both are repaired: an epoch could be given out twice after a loss of the lease store
(findings 1 and 2), and a command could be acknowledged while the sign showed something else (finding 8).

## Verdict for each invariant

"Breaks" counts the lines broken on purpose. "Weakest" is the break that the fewest tests noticed.

| ID | Breaks | Verdict | Weakest, and what is missing |
| --- | --- | --- | --- |
| INV-01 | 3 | Holds | 47 tests notice a store that gives a held lease away. The checker of the simulator looks at it in every run. |
| INV-02 | 11 | Holds | Two breaks were noticed by a single test each: a late reply that counts from its arrival (`inv_01_02_04_one_authority_at_a_time`), and a core that sends without asking whether it still may (`inv_02_nothing_is_issued_without_a_valid_lease`). Both are the test that is meant to. |
| INV-03 | 1 | Holds | |
| INV-04 | 6 | **Was broken** | Findings 1, 2 and 9. |
| INV-05 | 5 | Holds, but see findings 1 and 12 | An agent that does not remember a higher epoch is noticed only by the reference test, `inv_05_06_07_09_match_the_reference`. |
| INV-06 | 3 | Holds | |
| INV-07 | 3 | Holds | |
| INV-08 | 3 | Holds | Finding 13. |
| INV-09 | 0 | Holds | Has one break in common with INV-05: nothing else keeps two epochs apart. The checker of the simulator looks at it in every run. |
| INV-10 | 20 | **Was broken** | For a moment, after a sign driver had hung. Findings 3 and 8. |
| INV-11 | 3 | Holds | Lanes are held by the reference test alone, `inv_10_11_12_15_31_match_the_reference`. It is thorough: 256 random histories, compared with rules written down a second time. |
| INV-12 | 2 | **Was broken** | The same moment: a command could be acknowledged while the sign showed something else. Finding 8. |
| INV-13 | 4 | Holds since spec 019, but for 019 A11 | At the time of the audit: a sign that a plan skipped because it was dark shows its default when it comes back, for example 100 between 80 and 60, until an operator answers the alarm (003 A16). This is known, and the alarm is tested. The rule in the table has no such exception: the owner has to say whether the rule or the behaviour is right. |
| INV-14 | 5 | Holds | |
| INV-15 | 3 | Holds | |
| INV-16 | 7 | Holds | In the program it was not tested before finding 14. That maintenance at the cabinet survives the hold time is held by one test, `inv_16_loss_of_both_sites`. |
| INV-17 | 1 | Holds | Golden files, and the lints for `crates/control`, which have a test of their own. |
| INV-18 | 4 | Holds | |
| INV-19 | 3 | Holds | |
| INV-20 | 3 | Holds | A conflict that is confirmed without an explicit yes is noticed by one test, `conflicts_need_an_explicit_yes`. |
| INV-21 | 6 | Holds | In the program it was not tested before finding 12. |
| INV-22 | 3 | Holds | |
| INV-23 | 2 | Holds | |
| INV-24 | 5 | Holds | |
| INV-25 | 2 | Holds since this audit | Finding 4. |
| INV-26 | 1 | Holds in simulation and in Docker | Never measured on real machines. |
| INV-27 | 1 | Holds | |
| INV-28 | 3 | Holds | A handover that begins before the other site has every event is noticed by one test, `inv_28_no_handover_to_a_site_that_is_gone_or_behind`. |
| INV-29 | 0 | **In part only** | The rule asks for the binaries of the previous release. There is none, so messages are cut down to an earlier schema (004 A16). The first release has to be kept, and tested against. |
| INV-30 | 2 | Holds | That the gate needs a number of steps is held by one test. |
| INV-31 | 2 | Holds | That a tie goes to the nearer incident is held by the reference test alone. |
| INV-32 | 2 | Holds | |

## Findings

1. **An epoch without events was given out twice** (INV-04, INV-05). Repaired in pull request 22. After the
   lease store had lost its data, a node asked for an epoch above all that its event log told of. A holder that
   only probed, or only ran the algorithm, had written nothing. If it was gone too, its epoch was given out again.
   A test with this history got the epochs 1, 2, 3, 4, 1. The test that was there gave an operator's
   command first, which wrote an event and hid it.
2. **The epoch of a plugin's lease began again at 1** after the same loss (INV-04). The SDK tells plugins to have a
   system outside compare it. Repaired in pull request 22.
3. **Nothing tested the order of the two lowest slots** (INV-10). With local fallback put above the algorithm,
   every test passed. The agent never has both occupied, so no sign was wrong. There is a test of the
   whole order now.
4. **The reason given for a malformed event was not tested** (INV-25). With the last try left out, the event was set
   aside one step later, and operators were told that it stops the process, which it does not. The test
   now looks at the reason.
5. **INV-13 has an exception that the rule does not name**: a sign that was skipped and comes back. For the owner.
6. **INV-29 cannot be tested as it is written** until there is a release to keep. For the owner.
7. The lab called its database healthy too early, which failed one run of CI. Repaired in pull request 20.
8. **A late answer of a sign driver counted for a newer command** (INV-10, INV-12). Repaired in pull request 25.
   While a driver hung, the agent could take a sign to be right, and acknowledge a command for it, though it showed
   something else, for about a second. The test of the link neither behaved like the agent nor looked at what is said
   on the way. Three breaks passed unnoticed for the same reason.
9. **Nothing tested what a lease that changes hands meanwhile does to the epoch** (INV-04). A node reads the store
   and then takes the lease. If another node takes it and gives it up in between, the lease is free as before, but
   its epoch is used. The adapter of etcd compares for that, and rightly. With the comparison left out, every test
   passed, and two nodes would have commanded with the same epoch. There is a test now that holds a request up at
   each step.
10. **A test that hangs held up everything.** With INV-24 broken, one test waited for ever. Tests are now stopped
   after five minutes, which is more than any of them takes.
11. **Nobody was told that a member of the lease store was gone** while the others had a quorum. That was known, and
   a metric tells it since pull request 26.
12. **Nothing tested that a node asks its gateway who may speak for a sign** (INV-05, INV-21). The gateway has the check
   and tests for it, and the simulator uses it, but the program could have left it out: a cabinet that somebody has broken into
   could then report on the signs of all others, and nobody would have noticed. The program was right. A test does
   now what such a cabinet could do, with replies, reports and measurements.
13. **A field processor that is gone could have counted as connected for ever** in the metrics. The program was right here
   too, and a test looks at it now.
14. **Nothing tested that the program of a field processor notices that both sites are gone** (INV-16). The scenario for
   it cut the links just after it had started the program again, before that had connected. So the outage began with the
   start, and the loss of a connection was never tried. The program was right. The scenario waits for the
   connections first now.

Looked at and left alone:

- The property test of the lease manager has no store that revokes late, or extends every lease when its leader
  changes. The simulator has both, in its model of etcd.
- An epoch of 2^64 - 1 could not be raised any more. Only an event that is corrupt and yet passes every check
  could bring one, from a node that is trusted.
- If every node restarts and the lease store has lost its data as well, only the cabinets know of an epoch
  without events. The alarm `epoch_refused` tells of it, and the runbook says what to do.

## Every break

Found by: how many tests noticed. "Real" were run against etcd and NATS in Docker.

| ID | What was broken | In | Tests that noticed |
| --- | --- | --- | --- |
| INV-01 | acquire while held | `lease/memory.rs` | 47 |
| INV-01 | plugin names node lease | `node/plugin_lease.rs` | 1 |
| INV-01 | etcd no holder check | `etcd/lib.rs` | none, and rightly: whoever takes the lease changes the epoch key too, which is compared as well (real) |
| INV-02 | no fence margin | `lease/manager.rs` | 4 |
| INV-02 | fence ignored | `lease/manager.rs` | 12 |
| INV-02 | late reply accepted | `lease/manager.rs` | 1 |
| INV-02 | desk ignores authority | `core/commander.rs` | 1 |
| INV-02 | release keeps commanding | `lease/manager.rs` | 9 |
| INV-02 | late reply unmatched id | `lease/manager.rs` | 2 |
| INV-02 | send after fence | `host/bus.rs` | 1 |
| INV-02 | etcd holder without lease | `etcd/lib.rs` | 5 (real) |
| INV-02 | etcd renew blind | `etcd/lib.rs` | 1 (real) |
| INV-02 | node authority by late reply | `node/host.rs` | 10 (real) |
| INV-02 | node dispatch unfenced | `node/host.rs` | 1 (real) |
| INV-03 | gateway forwards incomplete | `gateway/lib.rs` | 2 |
| INV-04 | epoch not raised | `lease/memory.rs` | 26 |
| INV-04 | above ignored | `lease/memory.rs` | 3 |
| INV-04 | log epoch not told | `core/site.rs` | 1 |
| INV-04 | manager forgets seen | `lease/manager.rs` | 2 |
| INV-04 | etcd above ignored | `etcd/lib.rs` | 2 (real) |
| INV-04 | etcd no epoch check | `etcd/lib.rs` | none at first, 1 now. Finding 9 (real) |
| INV-05 | stale epoch ok | `fp-agent/acceptance.rs` | 6 |
| INV-05 | epoch off by one | `fp-agent/acceptance.rs` | 6 |
| INV-05 | highest not raised | `fp-agent/agent.rs` | 1 |
| INV-05 | highest not restored | `fp-agent/agent.rs` | 3 |
| INV-05 | rejected epoch not saved | `fp-agent/agent.rs` | 3 |
| INV-06 | duplicate applied | `fp-agent/acceptance.rs` | 43 |
| INV-06 | older sequence applied | `fp-agent/acceptance.rs` | 5 |
| INV-06 | sequence off by one | `fp-agent/acceptance.rs` | 7 |
| INV-07 | expiry ignored | `fp-agent/acceptance.rs` | 6 |
| INV-07 | expiry boundary | `fp-agent/acceptance.rs` | 3 |
| INV-07 | validity default | `core/commands.rs` | 9 |
| INV-08 | one gateway only | `core/commander.rs` | 7 |
| INV-08 | old session ends new | `gateway/lib.rs` | 2 |
| INV-08 | node sessions never end | `node/host.rs` | none at first, 1 now. Finding 13 (real) |
| INV-10 | operator below plan | `fp-agent/slots.rs` | 8 |
| INV-10 | algorithm above plan | `fp-agent/slots.rs` | 3 |
| INV-10 | fallback above algorithm | `fp-agent/slots.rs` | none at first, 1 now. Finding 3 |
| INV-10 | maintenance lowest | `fp-agent/slots.rs` | 5 |
| INV-10 | answer is due | `fp-agent/driver_link.rs` | 1 |
| INV-10 | correct while asked | `fp-agent/driver_link.rs` | none at first, 2 now. Finding 8 |
| INV-10 | healthy when down | `fp-agent/driver_link.rs` | 1 |
| INV-10 | healthy when wrong | `fp-agent/driver_link.rs` | 4 |
| INV-10 | late answer counts | `fp-agent/driver_link.rs` | 1 |
| INV-10 | lost never | `fp-agent/driver_link.rs` | 4 |
| INV-10 | no answer believed | `fp-agent/driver_link.rs` | none at first, 1 now. Finding 8 |
| INV-10 | no pause | `fp-agent/driver_link.rs` | 1, by never ending |
| INV-10 | other agent answer | `fp-agent/driver_link.rs` | 1 |
| INV-10 | patience not doubled | `fp-agent/driver_link.rs` | 1 |
| INV-10 | refused correction counts | `fp-agent/driver_link.rs` | 5 |
| INV-10 | shown not due | `fp-agent/driver_link.rs` | 2 |
| INV-10 | silent ignored | `fp-agent/driver_link.rs` | 1 |
| INV-10 | stale status counts | `fp-agent/driver_link.rs` | none at first, 1 now. Finding 8 |
| INV-10 | status while asked | `fp-agent/driver_link.rs` | none, and rightly: the answer that the agent waits for replaces what the status said |
| INV-10 | two corrections | `fp-agent/driver_link.rs` | none, and rightly: both callers have seen to it already |
| INV-11 | highest speed | `fp-agent/slots.rs` | 2 |
| INV-11 | open beats arrow | `fp-agent/slots.rs` | 1 |
| INV-11 | closed not strongest | `fp-agent/slots.rs` | 1 |
| INV-12 | release leaves claim | `fp-agent/agent.rs` | 8 |
| INV-12 | release clears all plans | `fp-agent/agent.rs` | 3 |
| INV-13 | step too large | `control/plan.rs` | 17 |
| INV-13 | skipped sign advances | `control/plan.rs` | 3 |
| INV-13 | speed queue order | `control/speed.rs` | 5 |
| INV-13 | speed step too large | `control/speed.rs` | 4 |
| INV-14 | core drops rejection | `core/site.rs` | 3 |
| INV-14 | partial shown as applied | `core/site.rs` | 8 |
| INV-14 | agent says applied | `fp-agent/agent.rs` | 12 |
| INV-14 | refused claim kept | `fp-agent/agent.rs` | 4 |
| INV-14 | expired ack settles | `core/commands.rs` | 1 |
| INV-15 | restart forgets slots | `fp-agent/agent.rs` | 23 |
| INV-15 | pending dropped | `fp-agent/agent.rs` | 14 |
| INV-15 | show before save | `fp-agent/agent.rs` | 13 |
| INV-16 | no fallback | `fp-agent/agent.rs` | 3 |
| INV-16 | hold never expires | `fp-agent/agent.rs` | 9 |
| INV-16 | hold cleared with one site | `fp-agent/agent.rs` | 5 |
| INV-16 | hold keeps operator | `fp-agent/agent.rs` | 5 |
| INV-16 | maintenance cleared | `fp-agent/agent.rs` | 1 |
| INV-16 | session never dead | `fp-agent/session.rs` | 3 |
| INV-16 | agent not told of loss | `fp-agent/host.rs` | none at first, 1 now. Finding 14 (real) |
| INV-17 | active ignored | `control/plan.rs` | 6 |
| INV-18 | values changed after confirm | `core/site.rs` | 1 |
| INV-18 | lower serial counts | `core/course.rs` | none, and rightly: what a node knows is never older than what it runs |
| INV-18 | staged unknown holder | `core/site.rs` | 1 |
| INV-18 | staged while in control | `core/site.rs` | 2 |
| INV-19 | no timeout alarm | `core/site.rs` | 5 |
| INV-19 | one sign per dispatch | `core/site.rs` | 21 |
| INV-19 | late ack forgotten | `core/commands.rs` | 4 |
| INV-20 | opposing unflagged | `control/plan.rs` | 4 |
| INV-20 | conflicts not refused | `core/site.rs` | 1 |
| INV-20 | accepts empty | `core/site.rs` | 1 |
| INV-21 | older report wins | `core/live.rs` | 5 |
| INV-21 | ack for any device | `gateway/lib.rs` | 3 |
| INV-21 | foreign report kept | `gateway/lib.rs` | 1 |
| INV-21 | node ack unchecked | `node/host.rs` | none at first, 1 now. Finding 12 (real) |
| INV-21 | node report unfiltered | `node/host.rs` | none at first, 1 now. Finding 12 (real) |
| INV-21 | node telemetry unfiltered | `node/host.rs` | 1 now. Finding 12 (real) |
| INV-22 | deletion can lose | `core/projection.rs` | 3 |
| INV-22 | confirm closed incident | `core/site.rs` | 1 |
| INV-22 | propose closed incident | `core/site.rs` | 2 |
| INV-23 | no comparison | `core/replica.rs` | 3 |
| INV-23 | last write wins by arrival | `core/projection.rs` | 4 |
| INV-24 | ready at once | `core/replica.rs` | 10 |
| INV-24 | acquires when not ready | `core/site.rs` | 2 |
| INV-24 | serves when not ready | `core/site.rs` | 1, of the operator API, `inv_24_a_node_that_is_not_ready_serves_nobody` |
| INV-24 | api serves unready | `api/routes.rs` | 2 |
| INV-24 | no wait for peer answer | `core/replica.rs` | 10 |
| INV-25 | never set aside | `core/replica.rs` | none at first, 1 now. Finding 4 |
| INV-25 | crash count not kept | `core/replica.rs` | 4 |
| INV-26 | slow takeover | `lease/manager.rs` | 5 |
| INV-27 | eager takeover | `lease/manager.rs` | 3 |
| INV-28 | reservation ignored | `lease/manager.rs` | 7 |
| INV-28 | handover before level | `core/site.rs` | 1 |
| INV-28 | handover to anybody | `core/site.rs` | 1 |
| INV-30 | gate ignores mismatch | `core/shadow.rs` | 3 |
| INV-30 | gate needs no steps | `core/shadow.rs` | 1 |
| INV-31 | lowest priority text | `fp-agent/slots.rs` | 2 |
| INV-31 | farther wins | `fp-agent/slots.rs` | 1 |
| INV-32 | propose sends | `core/site.rs` | 2 |
| INV-32 | role ignored | `api/routes.rs` | 1 |
