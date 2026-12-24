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
| "it worked out something else" | Never go around this. Put the old release or road back at that site, and find out what is different |
| "Can both reach the database?" | The two sites have not heard of the same road. Look at the way of each node to it |
| "runs road …, and … beside it runs …" | One node has not taken the version: [The road](road.md#a-version-is-refused) |

There is no switch to force it. In an emergency, stopping `caudalis-node` at both nodes in one site moves
control to the other within 5 seconds, whatever release and road run there. That is what happens when
a site fails.

Tried by: `a_swap_needs_to_know_every_node`, `inv_30_a_standby_with_another_answer_is_found_and_kept_out`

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
