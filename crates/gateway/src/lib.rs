//! Field gateway, the tier between a site's core and its field processors (ADR 0004).
//!
//! What belongs here: field processor sessions, per-device authorisation, the check that a
//! command is complete before it leaves the site, and relaying reports back to the core.
//!
//! What does not: control authority. A gateway delivers for whichever site holds the lease
//! and never decides whether a command is current. The field processor does.
