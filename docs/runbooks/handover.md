# Handover

`caudalis handover b` gives control to site b, within a second. It is used each month, for work on a
site, and for a new release or road, whose steps are in
[deploy/README.md](../../deploy/README.md#upgrades). Before it, `caudalis status` should say "nothing is
wrong".

Tried by: `inv_28_planned_handover`, `inv_28_30_an_upgrade_goes_from_one_site_to_the_other`

## It is refused

The answer says why. Nothing has changed.

| It says | Do |
| --- | --- |
| "does not answer, but could take control" | Bring that node back, or take it out of `cli.conf` if it is off for good |
| "is not ready to take over" | [A node](nodes.md#a-node-is-gone) |
| "has repeated 40 of 360 steps" | Wait. All of them take an hour |
| "has not worked beside release … yet", "has measured the same … in 40 of 360 steps" | The same: wait |
| "would set other limits now than the node in control, or lacks its measurements" | Try again after a minute. If it stays, its detectors or its bus do not deliver |
| "no node at site b is ready to take over" | [A node](nodes.md#a-node-is-gone) |
| "it worked out something else" | Put the old release or road back at that site, and find out what is different. If it is meant to be: [below](#a-change-that-is-meant) |
| "knows no override" | The node in control has the release before. Its gate cannot be passed: upgrade without the change first |
| "Can both reach the database?" | The two sites have not heard of the same road. Look at the way of each node to it |
| "runs road …, and … beside it runs …" | One node has not taken the version: [The road](road.md#a-version-is-refused) |

The node in control asks the gate itself, so the operator API gives the same answer. In an emergency, stopping `caudalis-node` at both nodes in one site moves
control to the other within 5 seconds, whatever release and road run there. That is what happens when
a site fails.

Tried by: `a_swap_needs_to_know_every_node`, `inv_30_a_standby_with_another_answer_is_found_and_kept_out`

## A change that is meant

A release may change an algorithm on purpose. Then its results differ, and the gate stays shut for ever.
An administrator may go past that, for one handover:

1. Read which corridors differ: `caudalis upgrade` names them. They must be those that the change is about,
   and no others.
2. Ask the traffic engineer who wanted the change whether the limits that the new release sets are right.
3. `caudalis handover b --override "new thresholds, approved by the traffic engineer"`.

This covers different results and nothing else. A node that is not ready, does not answer or has not repeated
enough steps keeps control where it is, whatever the reason. The next handover needs a reason of its own.
`caudalis history events` has who did it, when, why, between which releases and in which corridors.

If the road does something that nobody wanted, [go back](#back-after-an-upgrade) at once.

Tried by: `inv_28_30_a_release_that_differs_needs_an_override`,
`an_override_covers_different_results_and_nothing_else`, `an_override_leaves_a_trace`

## It is called off

The node in control waits until a node at the other site has every event. If that takes too long, it
goes on itself and raises [handover_failed](alarms.md#handover_failed). `caudalis_log_behind_seconds` at
the other site tells why. Try again once it is 0.

Tried by: `inv_28_handover_called_off`, `inv_28_a_handover_that_is_called_off_is_told`

## The answer was lost

If the program could not hear how it ended, it says so and what it knows. It may have happened.
`caudalis status` has the truth. Handing over once more to the same site changes nothing if control is
already there.

## Back after an upgrade

`caudalis handover a`, where the old release still runs. It is not compared and needs only one node there
that is ready. This works for as long as that site stays as it was. `caudalis upgrade` says beforehand whether
the way back is open. If it is shut, it names the reason: most often no node there is ready.

After it, put the old release back at site b as well, and report what was wrong.

Tried by: `inv_28_30_an_upgrade_goes_from_one_site_to_the_other`
