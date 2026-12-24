# Spec 010: Identities, TLS and scoped credentials

- Branch: `m10/identities`
- Status: Done
- ADRs relied on: 0002, 0004, 0010

## Goal

Nobody without a certificate from the installation's own authorities can say anything on a bus,
to the lease store or as an operator's server. A field processor can speak only for itself, and a
plugin only for its own devices or its own lease.

## Out of scope

- A certificate authority for production, enrolment, keys in a TPM (ADR 0004). The files are the
  same whoever makes them.
- Who may sign plugins, and how operators prove who they are. Both are open questions.
- Alarms before a certificate runs out (M16).

## Assumptions

- A1. Every program, server and plugin has a certificate and key of its own in PEM files. Who it
  is stands in the certificate as a DNS name, because NATS can take a user from there:
  `node-a1`, `field-fp1`, `driver-sample`, `plugin-opc-ua`. A server's certificate has the names
  and addresses under which others reach it.
- A2. A file `ca.pem` lists the authorities that a program trusts, and nothing else is trusted,
  not even the authorities of the operating system. Each site has an authority of its own, and
  every file lists both (architecture: the sites share no issuing path). An authority that is
  taken over can therefore speak as anybody until it is taken off the lists.
- A3. Only TLS 1.3, on the bus, to etcd and for the operator API.
- A4. The rights on a bus are written out by our own programs from the configuration that says
  what exists: `caudalis-node bus-users node.conf` for the bus of a node, and `caudalis-fp-agent
  bus-users fp-agent.conf` for that of a cabinet. The server includes that file, and must be told
  to read it again when it changes.
- A5. Taking a field processor out of the configuration takes away its rights, whatever its
  certificate says. There are no revocation lists.
- A6. A program reads its files again for each new connection, so a certificate can be replaced
  while it runs. A server that is reloaded, and an existing connection, go on as they were.
- A7. Every program needs a line `tls CA CERTIFICATE KEY` or a line `no-tls` that says it does
  without. Drivers have variables for the same. A node takes `no-tls` only in a lab. The field processor agent cannot know, so it warns.
- A8. The operator API serves TLS with the certificate of the line `api-tls CERTIFICATE KEY`.
  Without it, it serves only the loopback interface, or a lab. Operators prove themselves with
  their token as before (spec 008).
- A9. The members of etcd ask everybody for a certificate, each other included. Who has one may
  do everything there, so only nodes and the witness get one that etcd accepts: etcd trusts an
  authority of its own.
- A10. `scripts/dev-ca.sh` makes the authorities and certificates of a development installation
  with `openssl`. Its keys are not protected, so it is not for production.
- A11. The gateway checks as before that a field processor speaks only of devices wired to it
  (spec 001). The bus now proves which field processor it is.
- A12. The cryptography is that of `ring`, which the bus client and the API use already. It has no
  post-quantum key exchange, and `rustls` marks it as deprecated for that. What we protect is who
  may speak now, not secrets for decades. `aws-lc-rs` would replace it in one place, and needs
  more tools for the ARM64 build.

## Invariants touched

| ID | How this spec touches it |
|---|---|
| INV-01 | Nobody else can take or break the lease |
| INV-05 | Nobody else can send a command, or raise the epoch that a field processor has seen |
| INV-21 | A state report comes from the field processor that it names |

## Acceptance criteria

- [x] AC1 (INV-05, INV-21): on a real NATS server with the users that `bus-users` writes: without
  a certificate, with one of another authority, or with one for a user who does not exist, nobody
  connects. A field processor cannot publish or subscribe as another, nor on any subject of
  nodes and plugins. Every subject that a program uses is allowed to it.
  Test: `integration inv_05_21_each_user_of_the_bus_has_its_own_rights`,
  `a_bus_without_users_does_not_start`, `inv_05_a_user_who_is_taken_out_is_out`. Every scenario of
  `just integration` and `just lab-test` fails if a bus refuses one of our programs something.
- [x] AC2: the same for a cabinet: a driver cannot speak for another driver's devices, nor
  subscribe to what they are told.
  Test: `integration a_driver_has_only_its_own_signs`.
- [x] AC3 (INV-01): an integration cannot ask for, or listen to, another one's lease. etcd refuses
  everybody without a certificate of its authority.
  Test: `integration inv_05_21_each_user_of_the_bus_has_its_own_rights`,
  `inv_01_etcd_answers_only_whom_it_trusts`.
- [x] AC4: a client does not talk to a server that cannot prove its name, nor to one with TLS 1.2.
  Test: `integration a_client_believes_only_the_right_server`.
- [x] AC5: programs refuse to start without TLS as A7 and A8 say.
  Test: `noded config::tests`, `fp-agent config::tests`, `host
  the_variables_belong_together`, `sample-sign a_driver_does_not_go_without_tls_by_itself`, `api
  tests/tls.rs`.
- [x] AC6: a certificate that is replaced is used for the next connection.
  Test: `integration a_link_uses_a_certificate_that_was_replaced`,
  `inv_01_etcd_answers_only_whom_it_trusts`, `api a_replaced_certificate_serves_the_next_connection`.
- [x] AC7: the lab runs with TLS everywhere, and `just lab-test` passes as before.
  Test: `integration inv_15_26_the_lab_plays_outages`.

## Plan

1. `scripts/dev-ca.sh`.
2. `host`: TLS settings, links and the `bus-users` text (AC1, AC2, AC4, AC6).
3. `etcd`, `api`, the programs and the SDK (AC3, AC5).
4. The lab and the units (AC7).

## Handoff

- **Merged** into `main` with pull request 11, as 6f6819c.
- **Done:** all of the plan.
- **Reviewed** by a fresh agent. Fixed: a bus with an empty file of users let every certificate in;
  a broken certificate of the operating system cut a program off from every bus; the NATS
  version in the units had a known hole (CVE-2026-33249) and was not the one in the tests; bad
  files and refused subjects were not in the log; a driver went without TLS if nobody said so;
  two tests of expired certificates passed for another reason; nothing tested strangers on a
  cabinet's bus, TLS 1.2 at our servers, or the rights of the programs in the lab.
- **Next:** nothing here.
- **Failing:** nothing.
- **Blocked:** nothing.
