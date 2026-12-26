# Spec 039: The RTA sign driver, and simulated signs behind it

- Branch: `rta/sign-driver`
- Status: In progress
- ADRs relied on: 0010, 0013, 0017, 0018, 0020

## Goal

Drive real message signs, lane use signs and variable speed signs over the RTA protocol (TSI-SP-003 issue 5.0), and have a
simulated controller of each kind to try it on. The demonstration drives all its signs this way.

"TSI" below is TSI-SP-003 issue 5.0. Its text is not in this repository (ADR 0017).

## Out of scope

- The extensions of VicRoads (TCS 060), serial lines, and TLS to a controller. The protocol has no encryption.
- Messages of several frames, plans in the controller, dimming, and its fault log. The driver neither uses nor changes them.
- Setting the clock of a controller.
- NTCIP 1203.

## Assumptions

- A1. The driver runs in the cabinet, beside the controllers, and reaches each over TCP, with the packets of TSI 3.3 as they
  are. TSI 2.1 leaves the wrapping open, so a real controller or terminal server may want something else.
- A2. One controller has one or more signs, each alone in its group. Showing something on a group with several signs would
  change them all, and no two signs are driven as one (spec 035).
- A3. The driver shows stored frames: it stores a frame if the controller does not have it, and then displays it. It has a
  range of frame numbers of its own, set per controller, and touches no others. It never changes a frame that a sign shows.
- A4. Speeds, crosses and arrows are drawn by the driver as pixels, in the size of the sign, because the document has no
  frame numbers with a fixed meaning. Speeds have the red ring on. A cross is red, "open" is a green arrow down, merge
  arrows and numbers have the usual colour of the sign. **To confirm** with whoever approves the faces: many authorities
  prescribe the pixels.
- A5. A message sign takes text. The document does not say how characters fall on lines, so the driver sends full lines, padded with
  blanks, and takes it that a sign fills its lines from the top left. **To confirm** on a real sign.
- A6. Blank is a stored frame without a lit pixel, not frame 0: that one shows the plan of the controller, if it has
  one (TSI 3.6.3.15). A sign that says it shows frame 0 is not blank on purpose, so its display counts as unknown (ADR 0013).
- A7. A sign counts as shown only when the controller says so in its next status (TSI 3.6.3.7), not when it acknowledges the
  command.
- A8. A sign is faulty if it or its controller reports a fault that may keep a driver from reading it, or is disabled. Batteries,
  temperature, doors, a single LED, a past reset and a past silence are logged only. The list is in
  `plugins/rta-sign/src/codes.rs`.
- A9. An exchange that gets no answer after all its tries ends the session, because nobody knows then which number comes next.
  The next one opens another. No command does harm if it is carried out twice.
- A10. The seed offset and password offset of each controller (TSI 3.4.1) are secrets. They are in the driver's configuration
  file, which only its user may read, and never in a log.
- A11. When it starts, the driver changes no display. It asks each controller for the frame that it shows, and so knows what is on the sign
  (INV-15). It then stores the faces that are missing, a few at a time, so that a change of speed needs no more than one command.
- A12. The simulated controllers were written by another agent, who had the document and not the driver. So where both
  agree, two readings agree. That is less than a real controller.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-10 | What the driver reports comes from the controller, not from what it was asked |
| INV-14 | A refusal of the controller reaches the operator with its reason |
| INV-15 | A restart of the driver changes no display |
| INV-33 | Blank is a frame of its own |

## Acceptance criteria

- [x] AC1: packets, checksums and passwords match the examples of the document.
  Test: `rta-sign the_examples_of_the_document`.
- [x] AC2 (INV-10, INV-33): every speed, lane state, text and blank is shown by a simulated sign of each kind, and is read back as
  what it is, also by a driver that has just started.
  Test: `rta-sign inv_10_33_every_face_is_shown_and_read_back`.
- [x] AC3 (INV-15): a driver that starts changes no display.
  Test: `rta-sign inv_15_a_start_changes_no_display`.
- [x] AC4 (INV-14): whatever the controller refuses is refused with a reason, and the sign keeps what it showed.
  Test: `rta-sign inv_14_a_refusal_has_a_reason`.
- [x] AC5 (INV-10): with bytes lost, damaged and repeated, an accepted value is on the sign, and once the line is good again every
  sign can be driven.
  Test: `rta-sign inv_10_a_bad_line_tells_no_lie` (property test).
- [x] AC6: a controller that restarts, or is gone, makes its signs faulty and not known, and they come back by themselves.
  Test: `rta-sign a_controller_that_restarts`.
- [x] AC7: over TCP and in processes of their own, the driver passes the conformance check with a sign of each kind.
  Test: `rta-sign the_driver_in_a_process_of_its_own` (needs Docker), and `the_driver_keeps_to_the_contract_with_…` over a wire in
  memory without it.
- [x] AC8: the demonstration shows its plans on simulated controllers over this protocol, and the simulator page shows
  the picture on each sign.
  Test: `demo the_signs_speak_the_rta_protocol`.

## Plan

1. The simulated controllers, `crates/rta-controller`.
2. The driver, `plugins/rta-sign`, against the examples and then the simulated controllers.
3. The program, the conformance check, the build for ARM64.
4. The demonstration.

## Handoff

- **Done:** all steps. The driver has never driven a real controller.
- **Next:** nothing that this spec asks for. To confirm on a real sign: A1, A4, A5, A8.
- **Failing:** nothing.
- **Blocked:** the extensions of VicRoads, because TCS 060 could not be had.

What the document leaves open, and how the simulated controllers read it. A real one may differ at each:

- Which number a packet confirms: TSI 3.3.2.1 and the example in 3.5 differ. Both sides follow the example.
- A list of fewer than six entries ends with a zero (3.6.3.13). The driver sends no such lists.
- Whether a stored frame may be written again while a sign shows it is only said for high resolution (3.6.3.30). The simulated ones
  refuse it, and the driver never does it.
- How text falls on lines, and which fonts and colours a sign has. The simulated ones have fonts 0 and 1.
- How the checksum of 3.6.3.7 over everything stored is made. The driver does not use it.

Two tests were added because the driver could be broken without any test noticing:
`inv_10_an_acknowledgement_is_not_a_display` and `inv_10_a_frame_without_an_answer_is_unknown`.
