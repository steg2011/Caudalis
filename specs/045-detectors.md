# Spec 045: Cameras that see incidents, and road loops

- Branch: `detectors/simulated`
- Status: Done
- ADRs relied on: 0010, 0016, 0017, 0023 (Proposed)

## Goal

Operators are told what incident detection cameras see and where the road loops measure congestion, on the alarm page and
on the map. From an alarm they make an incident with the place, the lanes and the kind filled in. Both are simulated: a
camera server that speaks OPC UA, as FLIR Cascade does, and units for road loops, as Excel Technology's XL-1000 are.

This is the detector measurement that the handover lists as 023.

## Out of scope

- **The formats of the makers.** FLIR says that Cascade has an OPC UA server (datasheet 24-0026-ITS, plugin 10-0185) and
  Excel says which formats the XL-1000 has, but neither has published what is in them. See A1 and A6.
- Pictures and video. Classes of vehicles by length.
- Changing a sign because of a detection. Queue protection stays in shadow (spec 006).
- One alarm for several cameras that see the same thing.
- A user name and password for the camera server. The client has a certificate.

## Assumptions

- A1. The names of nodes in the camera server are **ours**. OPC UA itself is real, on both sides. The client takes the
  names from its configuration, so another layout of the same shape needs no new program. **To do** when somebody has the document
  of plugin 10-0185: compare it. It may need another shape, such as OPC UA events.
- A2. A camera has one variable per kind of incident: the lanes in which it sees one. Empty is none, and 0 is a
  place without a lane, such as the shoulder. So a client that starts late or was cut off knows all by reading it once.
- A3. The kinds are those that FLIR names on its pages: collision, stopped vehicle, wrong-way driver, pedestrian, fallen
  object, fire, congestion, slow traffic.
- A4. The client only reads. So one runs at each site without a lease, and every node takes what it hears from any of them.
  The place of a camera is in the configuration of the client, not in the version of the road.
- A5. Priorities, **provisional**: critical for a wrong-way driver; high for a collision, a pedestrian, fire, a stopped vehicle and a
  fallen object; medium for congestion; low for slow traffic.
- A6. The line from a loop unit is **ours**: one line of text per lane and second, with a checksum. Only its parser
  has to change for a real unit.
- A7. The contract for plugins gets two new messages (ADR 0016 decided on the first): `Measured`, per lane and cycle, from a
  driver to its field processor; `Seen`, all cameras of an integration once a second, to the nodes.
- A8. A station measures only if all its lanes do. The sum of some lanes would look like light traffic.
- A9. Congestion, **provisional**: for two rounds of 10 s at most 40 km/h with vehicles, or none passes and the loops are covered for half of the time
  or more. It is over at 60 km/h or more, or with an empty road. Where the usual limit is low they are lower: two thirds of it, and five
  sixths. The thresholds change no sign. **Known limit:** they do not know of a plan, so where one shows 40 km/h, traffic that obeys is
  congestion, too.
- A10. A station that has never measured since a node started has no alarm, only a state on the page. Many
  roads have stations and no driver for them yet.
- A11. No camera and no loop of the motorways is published. They are `SYNTH-CAM-…` and `SYNTH-LOOP-…`: loops each 2 km of a carriageway
  from 1 km, cameras each 2 km from 2 km, never within 200 m of its end.

- A12. What cameras saw counts for 5 s after an integration last knew it. More than five detectors that fail together are one alarm.
- A13. "eXcel" in the request is Excel Technology of Brisbane, whose XL-1000 counts vehicles over loops.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-07 | Loops are a feature of a field processor. Signs go on without them |
| INV-21 | What detectors say is kept in memory at each node and in no event log |
| INV-30 | What is measured reaches the shadow algorithm as before |

## Acceptance criteria

- [x] AC1: what a simulated camera server is given reaches the client over OPC UA: incidents, their lanes, their end, and a camera that is off.
- [x] AC2: a client that starts late, or loses the server and finds it again, has the state of the server. While it has none, it says so.
- [x] AC3: the client and the server also talk signed and encrypted, and a client refuses a server that it does not trust.
- [x] AC4: a detection is an alarm at every node, with its place and priority. It ends when the camera sees nothing any more.
- [x] AC5: a camera, a camera server or a station that falls silent is an alarm; one cause is one alarm.
- [x] AC6: a damaged line from a loop unit is dropped, and lines that arrive in pieces are read (property test).
- [x] AC7 (INV-07): a field processor sums its lanes over a round. Without one of them the station measures nothing, and its signs go on.
- [x] AC8: congestion begins and ends as A9 says.
- [x] AC9: operators see cameras and loops in a table and on the map, and make an incident out of an alarm. Nothing is sent before they confirm.
- [x] AC10: in the demonstration somebody can make a camera see something, congest a loop, and switch either off.
- [x] AC11: a plugin may publish what it sees, and nothing else that is new. A driver may do the same for what it measures.

## Test plan

| Criterion | Test |
|---|---|
| AC1 to AC3 | `plugins/cascade/tests/cameras.rs`, with both sides over a real connection |
| AC4, AC5, AC8 | `crates/sim/tests/detectors.rs`, and the tests in `crates/core/src/detectors.rs` |
| AC6 | `plugins/road-loops/tests/lines.rs` |
| AC7 | the tests in `crates/fp-agent/src/loops.rs` |
| AC9 | `ui/src/detectors.test.ts`, and tried in a browser |
| AC10 | `somebody_tries_the_cameras` and `somebody_tries_the_loops` in `crates/demo/tests/demo.rs` |
| AC11 | `crates/integration/tests/tls.rs` |

## Handoff

- **Done:** everything above. No existing message changed.
- **Never tried with a product.** Both formats are stand-ins (A1, A6). Next is to compare them with the documents of the makers.
- **The demonstration** has a real OPC UA server and client on this machine, and the reader and the sums of the real driver without
  its connection.
- **Installation:** `deploy/README.md`, "Detectors". The rights on the buses have to be written again.
- **Failing or blocked:** nothing.
