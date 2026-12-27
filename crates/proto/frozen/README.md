# Frozen schema

A copy of `../proto` as it was in the previous release. `tests/compatible.rs` compares the
two, and the simulator uses it to play a node of that release.

Replace it when a release is made, and at no other time. There has been no release yet. This
is an earlier state of the schema of spec 004, without the fields that the review of spec 003
added, so that the simulator has a difference to play.

Corrected once, by decision of the owner on 2026-12-27: this copy had set aside number 6 of
`DeviceState`, which the schema has always given to `pending_output`. The copy was wrong, and
the comparison did not look at numbers that are set aside. It does now.
