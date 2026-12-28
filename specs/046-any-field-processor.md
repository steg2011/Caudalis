# Spec 046: Signs on any field processor, and pages that show it

- Branch: signs/any-field-processor
- Status: Done, waits for a review
- ADRs relied on: 0024 (Proposed), 0022, 0021, 0016

## Goal

Every sign on the network finds a field processor when its own is off, and an administrator can move signs to any of them. The pages show what each sign is, can be
sorted by every column, and make a sign that an operator has set stand out. The map stays readable with many devices.

The owner asked for this on 28 December 2026.

## Out of scope

- A serial line in a real driver. The RTA and NTCIP drivers speak over IP. A serial sign is one that is not `shared`.
- Moving signs to even out the load.
- Maker, model and firmware of a sign. No driver asks for them yet.

## Assumptions

- **A1** In the demonstration one sign in ten is on a serial line, and does not move. Signs over the lanes at one place have one controller, so they are serial
  together. Which ones is made up: every tenth controller of each field processor along the road. All other signs can be on any field processor.
- **A2** The preferred field processor is the one an administrator chose, or else the one of the installation. It keeps room for its devices while they are away.
- **A3** A move is refused for a sign that is wired, or if the field processor is not heard, cannot drive it or is full, or while somebody at a cabinet has the sign
  in hand. The others of the same request move.
- **A4** PROVISIONAL: a controller that has not answered for 30 s is tried from elsewhere, from three field processors at most.
- **A5** A field processor tells what signs it has every 20 s, and at once when whether one answers has changed.
- **A6** Any table is sorted by a click on a heading, the other way round by a second one. Numbers within names count as numbers: VSS9 is before VSS10.
- **A7** Speed signs that act together are one sign on the map at every zoom, where the first one stands. If they differ all the same, because of a fault or because
  an operator has set only one, the most urgent is told: the sign is marked and its panel shows each.
- **A8** What the map shows can be chosen: speed, lane and message signs, cameras, loops, and only those with something on them. An incident is always there, and so are the
  signs of a plan that somebody looks at, signs that an operator has set, and a detector that reports something. The browser remembers it.
- **A9** An operator override has one mark everywhere, a hand on magenta: on the sign on the map, in the tables, and as a count at the top of each page that
  leads to the list.

- **A10** Signs on one controller are on the same field processor: they fail over, go back and are moved together. The driver tells which they are.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-05, INV-06, INV-08 | A device moves by the same rights and terms as before |
| INV-18 | A move by an administrator takes what the sign shows along, and changes no plan |
| INV-21 | The log has what is preferred, never who has a device |
| INV-23 | The new entry is in the projection like every other |

## Acceptance criteria

- [x] **AC1** INV-05: any field processor with room takes the shared signs of one that is off, and all of them if there is room in all (simulation).
- [x] **AC2** INV-18: an administrator moves a sign with a plan on it. It shows the same all the time, stays there through a change of control, and goes back there after a failure (simulation).
- [x] **AC3** A move that cannot be done is refused with the reason. Only an administrator may ask.
- [x] **AC4** A sign that its field processor cannot reach goes to one that can. A dead one is tried three times and then stays (simulation).
- [x] **AC5** Protocol, address, size and connection of every sign come from the driver, and are at `GET /v1/signs`.
- [x] **AC6** In the demonstration, with any one field processor off, every sign that is not serial has a holder again.
- [x] **AC7** The pages: details and moving on the page of signs, sorting in every table, one symbol for signs that act together, the filter of the map, the mark of an override.

## Test plan

| Criterion | Test |
|---|---|
| AC1, AC2, AC4 | `crates/sim/tests/sharing.rs`, `crates/core/src/holders.rs` |
| AC3, AC5 | `crates/api/tests/api.rs`, `crates/plugin-sdk/tests/` and those of the drivers |
| AC6 | `crates/demo/src/site.rs` |
| AC7 | `ui/src/*.test.ts`, and tried in a browser |

## Handoff

- **Done:** all of it. Tried in a browser with the demonstration: `fp1` off, and all 59 of its signs on the network had another field processor after 90 s.
- **Next:** a review of ADR 0024. Upgrade the nodes first, and write `users.conf` of all buses again.
- **Failing:** nothing known.
- **Approved by the owner on 28 December 2026:** the new kind of entry, `Placement`, in the existing message `Event` of the log.
