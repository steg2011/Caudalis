# Spec 034: Plans changed by hand, signs set by hand, and pages to manage it all

- Branch: ui/management-pages
- Status: In progress
- ADRs relied on: 0002 (an operator confirms), 0005 (the road decides), 0006 (slots), 0007 (plans), 0013 (blank), 0016, 0018

## Goal

An operator can change what the planner proposes before it is confirmed, change a plan that is in force without taking it off
the road first, and set any sign by hand. The interface gets pages with tables for signs, field processors, servers, plans,
alarms and the road, and the demonstration gets a page on which anything that the simulator can break is broken and repaired.

The owner asked for this on 26 December 2026.

## Out of scope

- Restarting a field processor, or changing its settings, from the interface. The field protocol has no message for it.
- Changing accounts, roles and versions of the road in the interface: spec 026, and the program `caudalis`.
- Lanes by place. No published dataset says how many lanes the freeway has where, so each road has one number (030 A7).
- Any change to INV-10. A person at the cabinet still comes before an operator in the centre.

## Assumptions

- **A1** An operator changes a proposal by saying what should be different, and the planner works it out again: the limit at the
  incident, how far before the incident that limit begins, and single signs. Extra lanes are closed by adding them to the
  blocked lanes of the incident. The answer is a new proposal, and only that can be confirmed (INV-18).
- **A2** A sign set by hand in a plan shows exactly that, or is left out of the plan. The rest of the plan does not move
  around it. If it leaves a drop of more than the largest step (`big_drop`), a blocked lane that no sign closes any more
  (`lane_left_open`), or a cross without an arrow before it (`no_merge_arrow`), the proposal says so and is confirmed only
  with a reason (spec 032).
- **A3** A sign that does not work cannot be set by hand in a plan. It is passed over like any other.
- **A4** To change a plan in force, the operator confirms another in its place. Its commands go out at once. Only when
  every sign has confirmed it are the claims of the plan before taken away. So no sign goes back to its usual value in
  between, and for that moment the stricter of the two shows (INV-11).
- **A5** If a sign does not confirm in time, or control passes to another node meanwhile, the plan before stays in force
  as well, and an alarm (`change_incomplete`) says so. That can only be too strict. An operator ends it by hand.
- **A6** The plan that is to go counts for conflicts (INV-20), because both are on the road for a moment. It does not
  count for the limits.
- **A7** While a change is only proposed, the incident stays recorded as it was.
- **A8** The node that confirmed a plan remembers how it was changed, until its tenure ends. After that the interface takes
  every sign that differs from a new calculation as set by hand, so that nothing an operator did is lost unnoticed.
- **A9** New messages only. No existing one changes: `AdjustIncident`, `Cabinets`, `Nodes`, and `caudalis.demo.v1`. The new kinds of
  warning are described at `AdjustIncident`.
- **A10** `GET /v1/cabinets` and `GET /v1/nodes` show what the node knows of field processors from their reports (INV-21) and of
  the other nodes from their messages. Neither asks anybody.
- **A11** Demonstration only: the interface is always connected to the node that is in control, or to one that runs if none is.
  In production, whatever leads the browser to a node does that.
- **A12** Demonstration only: `/demo/simulation` shows what can fail, and `PUT` and `DELETE` at `/demo/faults/{part}/{fault}` break and
  repair it, without a token as before (028 A8). The simulator has no database, so none can fail.
- **A13** Lanes are called lane 1, lane 2 and so on, lane 1 on the left as drivers see it, and only as many as the road has.
- **A14** The colours are those of the Government of South Australia, which its departments use: blue `#004B88`, red `#ED174C`,
  yellow `#FCAF17` and charcoal `#808285` (branding guidelines of the Department of the Premier and Cabinet, April 2024). Its logo is
  not used: that needs permission, and this is no government product.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-10 | An operator's value beats every plan. Unchanged, and now used from the interface |
| INV-11, INV-12 | Two plans for one incident share the signs while one takes the place of the other |
| INV-13 | A plan changed by hand is checked, and warned about where it breaks the rule |
| INV-17, INV-30 | What was changed by hand is an input of the planner like any other |
| INV-18, INV-32 | What is confirmed is the changed proposal, and nothing is sent before |
| INV-19 | The plan before goes only once the new one is confirmed by every sign |
| INV-20 | The plan that is to go counts for conflicts |

## Acceptance criteria

- [x] AC1 (INV-13, INV-17, INV-30): A limit of 60 at the incident gives 60, 80, 100, and one that begins further back moves the
  whole slow-down back. Two runs give identical bytes. Test: `crates/control/tests/adjusted.rs`.
- [x] AC2 (INV-13): A sign set by hand shows that value. A proposal warns of every drop that breaks the largest step, and of a
  lane that nothing closes any more. Same test.
- [x] AC3 (INV-20): Arrows against those of the plan that is to go are a conflict. Same test.
- [x] AC4 (INV-18, INV-19): A changed plan is sent whole, and the plan before is cleared only after every sign has confirmed.
  If one does not, it stays, with an alarm. Tests: `crates/core/tests/changes.rs`.
- [x] AC5 (INV-11, INV-12, INV-13): In the simulator no sign shows its usual value while a plan is changed, also when a cabinet is
  lost in the middle or control passes to another node. Tests: `crates/sim/tests/changes.rs`, and the random runs.
- [x] AC6: The API takes changes only from operators, refuses what a sign cannot show, and shows field processors and nodes.
  Test: `crates/api/tests/api.rs`.
- [x] AC7: In the demonstration an operator goes on working when the node in control is switched off, and every fault can be
  repaired. Test: `crates/demo/tests/demo.rs`.
- [x] AC8: A click on a lane gives that lane and the place. Test: `ui/src/geometry.test.ts`.
- [x] AC9: Somebody has done all of it in a browser.

## Plan

1. The planner and the core: changes to a proposal, and one plan in the place of another.
2. The API.
3. The demonstration: faults, and the node to talk to.
4. The interface.

## Handoff

- **Done:** all four steps. AC9 on 2026-12-26 in Chrome, 1500 pixels wide: a lane picked on the map and a second one added, 40
  changed to 60, the limit moved back by a place with signs, a sign left out, the plan changed while in force, a sign set by
  hand and released, the server in control switched off, the plan changed at the next one, everything repaired. Also control
  handed to site B, a field processor off, and every server off.
- **Found on the way:** an agent took a value that a sign had refused at a restart as shown. Mended apart, in pull request 43.
- **Not tried:** a real telephone (a window of its size was), a screen reader, several operators at once, and the handover button with a site that
  calculates something else.
- **Not there:** restarting a field processor from the interface. There is no message for that in the field protocol. The page
  shows it and releases its overrides.
- **Failing:** nothing.
- **For people to decide:** how many lanes the road has at each place. No published dataset says so, so it is one number for
  each carriageway (030 A7), and the map draws that many everywhere.
