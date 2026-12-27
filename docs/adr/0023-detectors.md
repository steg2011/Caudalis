# ADR 0023: Cameras and road loops tell operators, and change no sign

- Status: Proposed
- Date: 2026-12-27
- Extends: ADR 0010 (plugins), ADR 0016 (a measurement message in the plugin contract), ADR 0017 (what has no published dataset is synthetic)

## Context

The owner asked on 27 December 2026 for simulated detectors: incident detection cameras of FLIR Cascade over OPC UA, and road loops by
"eXcel", which we take to be the XL-1000 of Excel Technology. FLIR says that Cascade can have an OPC UA server, and Excel which formats its unit has.
Neither has published what is in them.

## Decision

- **Detections and congestion are alarms.** An operator can make an incident of one, with its place, lanes and kind filled in, and confirms the
  plan as always (ADR 0007). Nothing that a detector says changes a sign.
- **Cameras come to the sites, loops to field processors.** A camera server sees a whole network, so its integration talks to the nodes. A
  loop unit is in a cabinet, so its driver talks to the field processor there, as drivers for signs do.
- **The integration only reads, so it has no lease.** It tells every node all that its cameras see, once a second. One may run at each site. A node believes
  whichever of them knows.
- **A camera that is not heard is not calm.** If the server or the integration is silent, what its cameras saw is not shown any more and an alarm says
  that nobody knows.
- **A station counts only if all its lanes do.** The sum of the others would look like light traffic.
- **The formats are stand-ins, and named so.** OPC UA is real on both sides. The names of its nodes are in a configuration file and are ours, and so is the
  line format of the loops.
- **The library for OPC UA is `async-opcua`** (MPL-2.0), in the integration and the simulated server only. No program of a node or a field processor
  has it.

## Alternatives

- *A plan proposed by itself after a detection.* Possible later. How often these cameras are wrong here is not known, and a list of proposals
  that nobody asked for is one more thing to clear.
- *OPC UA in the node.* A fault in the largest protocol of all would then be a fault in the control path.
- *OPC UA events instead of variables.* A client that was cut off would have to ask for what it missed. With variables it reads the
  state. If Cascade has only events, the integration has to change, and the messages to the nodes do not.
- *Modbus or REST,* which Cascade has too. The owner asked for OPC UA.

## Consequences

- Somebody with the documents of the makers has to compare both formats before anything is connected.
- Two cameras that see the same thing are two alarms.
- The place of an alarm is that of the camera, and what it sees may be some hundred metres away.
