# The road

How to change it is in [deploy/README.md](../../deploy/README.md#versions-of-the-road). This is for when
that goes wrong.

## A version is refused

**By itself.** The node goes on with the last version that worked, raises
[road_refused](alarms.md#road_refused), and `caudalis status` says "does not run road".

**Do.** By what it says:

- It cannot read it: the file was added with a newer release than the one that runs here. Upgrade first.
- It stopped twice while it tried it: that is a fault in the program or in the version. Keep the journal
  and go on with `caudalis config revert`.
- A device has moved to another field processor: that takes two versions, one without it and one with it.

If it was not the version's fault, `caudalis config stage` with the same number has it tried again.

Tried by: `inv_15_18_the_road_changes_one_site_after_the_other`

## The new road is wrong

`caudalis config revert` takes it back at both sites, one step only. If it is already in control, every
node goes back at once, plans and overrides stay as they are, and the algorithms go on with the old
road. If only the other site has it, control has never seen it: add a better one and stage that.

**It worked if** `caudalis status` shows the old version everywhere.

Tried by: `inv_15_18_the_road_changes_one_site_after_the_other`

## A sign was taken off the road and still shows something

An operator or a plan has set it before. It can still be released, but not set. The status lists it under
`kept`. Release the override or clear the plan.

Tried by: `a_sign_off_the_road_can_only_be_released`
