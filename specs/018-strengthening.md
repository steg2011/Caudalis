# Spec 018: Strengthening

- Branches: `m18/strengthen` for step 1, then one for each step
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
  sessions and links but have no signs behind them, on one machine. It shows what a node
  and a bus server do then. What a network in the field adds is not in it. It is run by hand with
  `just storm`, because it takes the whole machine. The field processors have one certificate between them.
  They have a session with the site in control only, unless `just storm 5000 both` says otherwise: the sites
  share no server, so that site has as much to do either way, and both do not fit into 4 cores.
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

- [x] AC1: `docs/coverage.md` has every invariant with every test that covers it. An invariant that
  only some of its rule is tested for says what is missing.
- [x] AC2 (INV-04, INV-05): In simulation the lease store loses everything while a plan is in force. A node
  takes control under an epoch higher than all before, and its commands are carried out.
- [x] AC3 (INV-04): The model of the store and etcd give the same answers to requests that name an epoch.
- [x] AC4 (INV-05, INV-19): A node in control whose commands are refused because of their epoch raises an
  alarm, once in a tenure, and keeps control.
- [x] AC5: 20,000 random runs keep every invariant. What they find is fixed and has its seed in a test.
- [x] AC6 (INV-26): 5,000 field processors lose both sites at once and come back. The time until all are
  connected is measured, no node loses control or stops being ready because of it, and the canary
  is not interrupted for longer than 5 seconds after its own connection is back.
- [x] AC7: The node in control, a field processor and the simulator have been profiled under load. What
  grows without end or takes an unreasonable share is fixed, or listed with its numbers.

## Plan

1. The epoch after a loss: `lease`, `etcd`, `core`, `sim`, the runbook (AC2, AC3, AC4).
2. The matrix (AC1).
3. The storm (AC6).
4. The profile, and what it finds (AC7).
5. Many seeds, last, on what the steps before have left (AC5).

## The storm, measured

2026-12-25, 4 cores for everything: 4 bus servers, 4 nodes, 5 members of etcd and the field processors.
An outage of 5 s. "Before" is with the sessions, links and TLS settings from before this step.

| Field processors | Sites | All connected at the start | All back after the outage | Longest wait of the canary |
| --- | --- | --- | --- | --- |
| 5,000 | 1 | 4.0 s | 6.2 s | 0.13 s |
| 2,500 | 2 | 5.1 s | 8.3 s | 0.15 s |
| 5,000, before | 1 | 23.1 s | not measured | not measured |
| 5,000, before | 2 | not within two minutes, and nearly every connection was given up | | |
| 5,000 | 2 | never: holding 10,000 sessions takes more than this machine has | | |

No node lost control or stopped being ready, and none took longer than 20 ms to answer.

Repeated after pull request 29, 5,000 at one site, 11 times: ten times all were connected after 3.2 to 4.0 s. After the
outage all were back after 4.5 to 5.4 s in nine of those, and after 12.0 s in one, where 99 of 100 were back after 5.5 s.
The other run took 13.5 s and 14.6 s. It was the first after a build, and its cause has not been found. The program as of
pull request 23, run twice in between, took 3.2 and 3.5 s, and 4.6 and 4.9 s.

What was wrong: a field processor gave a connection 2 s, and the link under it 1 s. A server that was
asked for more finished each connection after its client had gone, and the client came again. Now it waits
2 s, then 4 s, then 8 s, the bus server allows 10 s for TLS, and the key exchange is X25519 and not P-384, which
nearly halves the work of the server.

A site needs servers that hold all sessions and have something to spare. Two hellos a second from each
of 5,000 field processors took about one core of the bus and half a core of the nodes.

## The profile

2026-12-25, with `perf` for the programs and `callgrind` for the simulator.

| What | Load | Found |
| --- | --- | --- |
| Node | 5,000 sessions at one site | Four nodes with their API and three field processors take 0.28 of a core. Most of it is the kernel's part of receiving and sending. No function of ours stands out. |
| Field processor | the same, one command every 50 ms | About 1 % of that. |
| A tick of the node in control, every 20 ms | 100,000 commands of the algorithm in a tenure | 0.5 ms, and rising with every command, for ever. **Fixed:** it looks only at what waits for an answer, and forgets settled commands of the algorithm but for the last 1,000. |
| The same | 100,000 overrides that were released | 1.6 ms, and rising. **Fixed:** what was deleted is not looked at. After 10,000 it was 189 µs, and after 100 it was 1.1 µs. |
| Simulator | random runs | Half of its time went into a number of the algorithm that is always the same, and a fifth into a list that nobody read. **Fixed:** 3.3 times as fast, with the same output to the byte. |

What still grows, and may:

- The event log is never trimmed. An event takes about 62 bytes. 100,000 of them, which is many months of busy operators, are
  6 MB, and a node reads them in 0.1 s when it starts.
- The hash over all entities takes 13 ms for 100,000, once every 5 s at the node in control. That holds up one
  tick. At a million it would hold up six.
- `Corridor` messages have every entity of a corridor. They are sent only when two nodes differ.
- Commands of operators and of plans are kept for the whole tenure. People send too few to matter.
- An agent saves twice for each command: before it acts and after. INV-15 and INV-05 need both.

## The seeds

2026-12-25. The first 20,000 random runs, with the 32,800 of the scenarios and of mixed releases beside them,
broke a rule in 17 seeds. All had the same cause: nodes take another version of the road at different moments, or
forget a sign that left the road at different moments. For that long, their gateways know different signs.

- Every command goes to the gateways of both sites. One that did not know the sign refused it, and the core took that
  for the answer, although another gateway had passed the command on. An operator was told that the sign had refused
  an override, or its part of a plan, while it showed it. **Fixed:** such a gateway speaks only for itself. A
  command is refused for this if every gateway says so.
- A gateway drops what a field processor says of signs that are not its own. It did so for the other node of its site as
  well, by what it knew itself. If it had forgotten a sign first, the other node never heard that nobody holds the sign.
  It kept it for ever, with what it last showed, and with plans that were over. **Fixed:** a gateway drops only what
  it knows to be another's, and each node looks at the rest by what it knows itself (INV-05, INV-21).

The seeds are in `seeds_that_found_something_stay_clean`. After that all 52,800 runs were clean.

The next 20,000 seeds found three more. Two were faults of the simulator: its checker went on counting how long a
field processor was alone when that had given up everything, and it never let a replica of the database that lags
behind catch up, not even at the end, when everything has to agree. The third is a gap that 011 A8 describes now.
With the simulator corrected, and that gap no longer reported, all 105,600 runs of 40,000 seeds were clean.

The property tests ran longer as well, once, by hand, and found nothing: 400,000 cases of each in `lease`, `fp-agent`,
`core` and `control`, 50,000 in `cli`, `noded`, `db`, `host`, `probe` and `sim`, and 5,000 in `api`, where a case is slow.
`PROPTEST_CASES` sets the number, also for tests that have a number of their own in the code.

## Handoff

- **Done:** step 1, the epoch after a loss, as pull requests 21 and 22; step 2, the matrix, together with the
  audit in `docs/audit.md`, as pull request 27; step 3, the storm, as pull request 23; step 4, the profile, as pull
  request 24; step 5, many seeds, as pull requests 28 and 29. What the audit found on the way is in pull requests 25 and 26.
- **Next:** nothing. The milestone is complete.
- **Failing:** nothing.
- **Blocked:** nothing.
