# ADR 0004: Field processors dial in to both sites over NATS with protobuf

- Status: Accepted
- Date: 2026-12-24

## Context

The link between the core and the field processors must be lightweight, encrypted and
tolerant of poor WAN links. Commands flow from server to field, but that does not require
the server to open the connection.

## Decision

- The field processor opens and keeps a session to a field gateway at each site.
- Transport is NATS over TLS 1.3 with mutual certificate authentication.
- Payloads are protobuf. Every message type is defined in `crates/proto`.
- Each unit has its own identity: a short-lived certificate from a private CA, with the
  key in a TPM where the hardware has one.
- The gateway tier sits in a DMZ and authorises each device per subject.
- The same bus is used inside each site, so there is one protocol end to end.

## Consequences

- One hardened listener per site, in place of a listener on every roadside cabinet. It
  also works through NAT and cellular links.
- The lower-trust zone initiates into the core, so per-device and per-subject
  authorisation at the gateway is mandatory.
- A VPN underlay is allowed as a second layer, not as a substitute for per-device identity.
- The platform is tied to NATS at the field interface.

## Alternatives rejected

- **MQTT 5 over TLS.** An open standard that third parties could implement, at the cost of
  an extra broker tier. NATS was confirmed on 24 December 2026. If an open field interface
  is needed later, add an MQTT 5 bridge at the gateway and leave the core link as it is.
- **gRPC bidirectional streaming.** Strongly typed, but session management and
  store-and-forward would have to be built.
- **Raw QUIC.** Good on lossy links, but more to build and UDP is sometimes filtered.
- **CoAP or LwM2M.** Aimed at constrained microcontrollers, not Linux field processors.
- **OPC UA as the core link.** Too heavy. It belongs in a plugin (ADR 0010).
- **Server-initiated connections.** Need every field processor reachable by address and a
  listener in every cabinet.
