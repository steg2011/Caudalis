# Spec 040: The NTCIP 1203 sign driver, and simulated signs behind it

- Branch: `ntcip/sign-driver`
- Status: Done, not tried on a real sign
- ADRs relied on: 0010, 0013, 0017, 0018

## Goal

Drive real message signs, lane use signs and variable speed signs over NTCIP 1203, and have a simulated sign of each kind to try it
on, as spec 039 does for the RTA protocol.

"DMS" below is NTCIP 1203 version v03 (v03.05 of 2014). Its text is not in this repository (ADR 0017).

## Out of scope

- SNMP version 3, traps, STMP, serial lines, and any encryption. The community name goes over the line as it is.
- Schedules, brightness, beacons, pixel service, fonts, pages, and the messages for a power loss. The driver neither uses nor changes them.
- Signs of drums, bulbs or fixed messages (DMS 5.2.2 `bos` and `cms`).
- The detailed objects of a fault. The driver reads the summary only.

## Assumptions

- A1. The sign answers SNMP version 1 (RFC 1157) over UDP. That is what the document's own procedures use. The profile NTCIP 2301
  was not at hand, so its details are not checked. **To confirm** on a real sign.
- A2. One address is one sign. The driver runs in the cabinet, beside the signs.
- A3. Speeds, crosses and arrows are graphics that the driver draws (DMS 5.12), in the classic colours. The red ring is part of the
  picture, because the standard has no ring. So such a sign must have a full matrix, room for graphics, and colours. **To confirm**
  with whoever approves the faces, as for 039 A4. A sign of one colour is refused, and the driver says why.
- A4. A message sign takes text in MULTI (DMS 6), a line of the text on a line of the sign, in the middle both ways, in the sign's
  usual font. The sign itself checks whether the text fits (DMS 4.3.5), and its reason reaches the operator.
- A5. The driver has rows of its own for messages and for graphics, set for each sign, and touches no others. The number of a graphic is
  the number of its row.
- A6. What a sign shows is read from the copy that it keeps of the active message (DMS 5.6.8.1, `currentBuffer`), and never taken from an
  acknowledgement. A picture is named there with the checksum of its pixels (DMS 6.4.8), which the sign has checked, so a driver that has just started
  knows what is on the sign without having shown it.
- A7. The driver activates with the highest priority, for ever, and gives its messages the middle priority (DMS 5.6.8.8). So it can always replace what
  is shown, and so can somebody at the sign. **To confirm.**
- A8. The driver ends no message by itself when the platform is silent. The field processor agent does that (INV-16). It does not change what the
  sign does after a loss of power or of the line, which its owner has set.
- A9. A sign that is switched to local control is not healthy, because it refuses commands. The driver never overrides that switch (DMS 4.3.3).
- A10. A sign is faulty if its summary (DMS 5.11.2.1.1) tells of a fault of power, lamps, controller, rotor or critical temperature, or if more than one pixel in a
  hundred has failed. Doors, humidity, light sensors, attached devices, climate, and a message that was refused before are logged only. Which faults
  count is still **to confirm** on a real sign. A faulty sign may not show what it is told, so it shows nothing: blank is the safe state of every sign (spec
  043, A4, by the owner). The driver makes such a sign blank when it sees the fault, without being asked. It takes no value for it but blank: any other is
  refused with the name of the fault and with what became of the sign, also the value that the sign showed before. Once the sign is blank nothing more is
  sent that changes it, so the field processor agent, which asks again for what the sign should show, changes nothing on the road. The driver asks the sign
  how it is before anything else, so a fault that has just gone refuses nothing, and the agent's next request is carried out. A sign that could not be made
  blank is tried again after 30 s. One in local control is not touched (A9).
- A11. A request without an answer is sent again with the same number. Each does no harm if it is carried out twice.
- A12. The contract of drivers leaves 200 ms for a value. A face that is prepared takes three exchanges, and a new text up to eleven. A sign that takes
  longer than about 12 ms for each cannot show a new text at the first attempt. The operator gets a refusal, the driver goes on where it stopped, and the
  text is on the sign when the platform asks again. **To measure** on a real sign.
- A13. The community name counts as a secret, though the protocol does not protect it. It is in the driver's configuration file and never in a log.
- A14. The simulated signs were written by another agent, who had the document and not the driver.
- A15. A value that is to be shown now goes before what the driver prepares. It stores faces and messages one exchange at a time, and its thread looks for
  a request after each. Before each there is the question how the sign is, as there always was. So a value waits behind one question and one exchange, and
  not behind 400 ms of storing, and has the 200 ms of A12. A sign with nothing on it is ready later than before, with about twice the datagrams, because
  every exchange has a question before it. **To measure** on a real sign.
- A16. One missed answer is not a silent sign. A sign is silent, and the driver forgets what it knew to be stored on it, when four requests in a row had no
  answer, each for the whole of `answer-within`. They need not be of one call. If the time is up before the fourth, the sign is said to need more time,
  nothing is forgotten, and the count goes on with the next request. An answer ends it. The question twice a second has 400 ms, and `answer-within` is 150 ms
  at most, so each question has room for two whole requests or more. A sign that is gone is therefore silent after two questions, a little more than a
  second, and after one if `answer-within` is below 100 ms. Once it is silent, a value for it is refused because the sign does not answer, and not for lack of time.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-10 | What the driver reports comes from the sign, not from what it was asked |
| INV-14 | A refusal of the sign reaches the operator with its reason |
| INV-15 | A restart of the driver changes no display |
| INV-33 | Blank is asked for as such, and is read back as such |

## Acceptance criteria

- [x] AC1: checksums, graphic IDs and activation codes match the examples of the document.
  Test: `ntcip-dms the_examples_of_the_document`.
- [x] AC2 (INV-10, INV-33): every speed, lane state, text and blank is shown by a simulated sign of each kind, and is read back as
  what it is, also by a driver that has just started.
  Test: `ntcip-dms inv_10_33_every_face_is_shown_and_read_back`.
- [x] AC3 (INV-15): a driver that starts changes no display.
  Test: `ntcip-dms inv_15_a_start_changes_no_display`.
- [x] AC4 (INV-14): whatever the sign refuses is refused with a reason, and the sign keeps what it showed. In local control too.
  Test: `ntcip-dms inv_14_a_refusal_has_a_reason`.
- [x] AC5 (INV-10): with datagrams lost, damaged, repeated and late, an accepted value is on the sign, and once the line is good again the
  sign can be driven.
  Test: `ntcip-dms inv_10_a_bad_line_tells_no_lie` (property test).
- [x] AC6: a sign that restarts, or is gone, is faulty and not known, and comes back by itself.
  Test: `ntcip-dms a_sign_that_restarts`.
- [x] AC7: over UDP and in processes of their own, the driver passes the conformance check with a sign of each kind.
  Test: `ntcip-dms the_driver_in_a_process_of_its_own` (needs Docker), and the same over a wire in memory without it.
- [x] AC8: the demonstration can run its signs over this protocol instead of the RTA protocol, and the simulator page shows the picture on
  each and the last messages.
  Test: `demo the_signs_speak_ntcip`, `demo the_signs_speak_both_protocols`.

## Plan

1. What both drivers need goes from `plugins/rta-sign` to the plugin SDK: a thread for each controller, the pixels of the faces, and the lines of a text.
2. The simulated signs, `crates/ntcip-controller`.
3. The driver, `plugins/ntcip-dms`, against the examples and then the simulated signs.
4. The program, the conformance check, the build for ARM64, the files for a cabinet.
5. The demonstration.

## Handoff

- **Done:** all steps. The driver has never driven a real sign.
- **Next:** nothing that this spec asks for. To confirm on a real sign: A1, A3, A4, A7, A10 (which faults count), A12, A15.
- **Failing:** nothing.
- **Blocked:** nothing.

`just demo 127.0.0.1:8080 ntcip` has every sign of the demonstration speak NTCIP, `rta` none, and `mixed`, the default, the message signs
only.

What the tests against signs of another hand found, and is corrected:

- A picture in 24 bits has blue first (DMS 5.12.7). The driver had red first, so that a red ring was blue on a sign of full colour.
- Running out of time was taken for silence, and the driver began again from nothing. A slow sign never got a new text.
- If the row of a face had an old picture that was still on the sign, the driver stored the new one in a spare row, and then asked for the old one.

What the owner decided after the audit, and is done. No person has reviewed the changes:

- A faulty sign takes no new value except blank (A10). Before, the value was carried out and answered without a refusal.
  Test: `ntcip-dms inv_14_a_faulty_sign_is_blank_and_takes_nothing_else`, `a_faulty_sign_in_local_control_is_left_alone`.
- A value does not wait behind what is prepared (A15). Before, the driver stored faces for up to 400 ms at a time.
  Test: `ntcip-dms preparation_holds_up_a_value_for_one_exchange_only`.
- One missed answer is not a silent sign (A16). Before, a request that ran out of time after one attempt had the driver forget all that was on the sign.
  Test: `ntcip-dms one_missed_answer_is_not_a_silent_sign`, `ntcip-dms a_sign_that_is_gone_is_silent_after_two_questions`.

For the owner to confirm: the count of A16 goes from one call to the next, because three requests of 150 ms do not fit into one question and such a sign
would never be silent otherwise. The demonstration prepares its signs with one call for each question, so there a face may now be stored only when it is first
shown. `crates/demo` was not changed, and its tests pass.

What the document leaves open, and how the simulated signs read it. A real one may differ at each:

- The document does not give the order of octets in `dmsSupportedMultiTags`. The driver does not read it.
- `[jp]` after text on the same line is refused. An example in DMS 6.4.11.1 has it. The driver writes it first.
- A set of an object that can only be read gives `noSuchName`, as in RFC 1157.
- In a table of graphics the object identifiers in the comments lack a number that the definitions have. Both sides use the definitions.
- The simulated signs have no beacon and no pixel service, so nothing has tried how the driver switches these off.
