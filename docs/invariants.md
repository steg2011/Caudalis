# Invariants

Each rule below must be covered by at least one automated test. Specs cite these IDs in
their acceptance criteria. Changing or removing an invariant needs human sign-off and an
ADR update.

Parameters marked *(config)* are settings. Where no default is given, the default is
still to be chosen.

## Control authority

| ID | Rule | How it is tested |
|---|---|---|
| INV-01 | At most one node holds the control lease for a scope at any time. | Simulation with partitions and clock skew; history check on the lease store. |
| INV-02 | A node that cannot renew its lease stops transmitting commands before any other node can acquire it. | Simulation: cut the holder off from quorum and assert no command leaves it after the self-fence deadline. |
| INV-03 | Every command carries an epoch, a per-device sequence number, an expiry and a source class. | Contract test on the protobuf schema; gateway rejects anything missing a field. |
| INV-04 | Every lease takeover increments the epoch. | Simulation: repeated takeovers, assert strictly increasing epochs. |

## Field processor command handling

| ID | Rule | How it is tested |
|---|---|---|
| INV-05 | A command with an epoch lower than the highest epoch seen is rejected. | Property test over arbitrary command interleavings. |
| INV-06 | Within an epoch, a command whose sequence number is at or below the last applied for that device is not applied. A duplicate is acknowledged as already applied. | Property test with duplicated, reordered and dropped messages. |
| INV-07 | A command past its expiry is rejected. Commands are valid for 10 seconds by default *(config)*. | Unit test with a virtual clock. |
| INV-08 | A valid command is accepted from either site's session. | Simulation: active site loses its route to the cabinet; command arrives through the other site. |
| INV-09 | Commands applied at a field processor never interleave two epochs: once epoch N+1 is applied, nothing from epoch N is. | History check over simulation runs. |

## Outputs, slots and claims

| ID | Rule | How it is tested |
|---|---|---|
| INV-10 | A device output equals the value in its highest-priority occupied slot: local maintenance, then operator, then response plan, then algorithm, then local fallback. | Property test over arbitrary slot writes and releases. |
| INV-11 | With several speed or lane claims in the response plan slot, the most restrictive applies: closed, then a merge arrow, then the lowest speed, then open (ADR 0018). | Property test; result must not depend on arrival order. |
| INV-12 | Removing a claim leaves exactly the value implied by the remaining claims and slots. | Property test: add and remove claims in random order, compare with a recomputed reference. |
| INV-13 | Once every active plan is fully acknowledged, speeds on consecutive lit signs in the direction of travel never drop by more than the maximum step, which is configured per corridor and defaults to 20 km/h. A blank sign is not counted as a speed. | Property test on plan composition, including overlapping plans. History check at the end of every simulation run. |
| INV-14 | A controller rejection, such as a blocked permissive frame, is reported against the plan ID and the plan is shown as partially applied. | Simulated controller that rejects a frame. |
| INV-15 | A field processor restart never changes what a device displays. Active claims are restored from disk. | Simulation: kill and restart the agent mid-plan. |
| INV-16 | With both sites unreachable, the field processor moves the algorithm slot to local fallback after its timeout *(config)*. It holds operator and plan claims for the claim hold time *(config)*, then clears them and blanks each device. | Simulation: cut both sessions and advance the virtual clock past each timeout. |
| INV-31 | When several plans claim the same message sign, the text from the highest-priority plan is shown. A tie goes to the nearer incident. | Property test over arbitrary plan priorities and distances; result must not depend on arrival order. |
| INV-33 | A sign shows blank, and never its default, when the platform does not know what it should show: when a plan that skipped it is still active and it comes back, until a plan that knows it is confirmed or that plan ends; when the claim hold has ended; and when its field processor starts with no saved state, until a site gives it a value (ADR 0013). | Simulation of each of the three cases; every display in every simulation run is compared with a model of the rule. |

## Response plans

| ID | Rule | How it is tested |
|---|---|---|
| INV-17 | Plan computation is a pure function of the event, the road model version, the active plans and device availability. The same inputs give the same output. | Golden-file tests; repeated runs compared byte for byte. |
| INV-18 | A confirmed plan contains explicit per-device values. No site recomputes after confirmation. | Integration test: change the road model after confirmation and assert the transmitted values are unchanged. |
| INV-19 | All commands of a plan are dispatched together. A plan not fully acknowledged within the plan timeout *(config)* raises an alarm naming the signs that have not confirmed. | Simulation with dropped and delayed acknowledgements. |
| INV-20 | A proposal that would conflict with an active plan, such as opposing merge arrows, is flagged at compute time. | Golden-file tests for known conflict cases. |
| INV-32 | An automatically detected incident produces a proposal only. No command reaches a device until an operator confirms. | Simulation: inject a detection and assert no command is sent before a confirmation event. |

## State and replication

| ID | Rule | How it is tested |
|---|---|---|
| INV-21 | Live device state at a site is derived only from field processor reports. | Code review rule plus a test that a site with an empty database rebuilds live state from snapshots. |
| INV-22 | A deleted operator entity never reappears after replication or reconciliation. | Simulation: delete at one site during a partition, heal, compare. |
| INV-23 | Once replication has quiesced, the standby's projection equals the active site's. | Hash comparison per corridor at the end of every simulation run. |
| INV-24 | A returning node does not compete for the lease or accept operator sessions until it has caught up. | Simulation: restart a node behind the log and assert the readiness gate. |
| INV-25 | A malformed event cannot crash-loop a consumer. It is dead-lettered after a fixed number of attempts *(config)*. | Inject a poison event at both sites. |

## Availability

| ID | Rule | How it is tested |
|---|---|---|
| INV-26 | Any single failure of a node, a site, the witness or the inter-site link interrupts control for no more than 5 seconds. | Scenario suite with timing assertions. |
| INV-27 | Loss of the witness alone, or of the inter-site link alone, does not change the lease holder. | Scenario suite. |
| INV-28 | A planned handover completes in under 1 second. | Scenario suite with timing assertions. |
| INV-29 | A core at version N interoperates with a field processor at N-1 and with a peer site at N-1. | Mixed-version test run against the previous release's binaries. |

## Determinism

| ID | Rule | How it is tested |
|---|---|---|
| INV-30 | Control algorithms read no wall clock, perform no I/O and iterate no unordered collection. The same event sequence gives byte-identical output. | Lint rule on the control crates; replay test comparing two runs; shadow comparison between sites. |
