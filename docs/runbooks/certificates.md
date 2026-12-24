# Certificates

Which there are, and where, is in [deploy/README.md](../../deploy/README.md#certificates).

`caudalis_certificate_expires_seconds` tells when those of nodes and agents expire, and the log warns once a
day in the last 14 days. **Nothing watches those of NATS, etcd, the databases, drivers, integrations and the authorities.**
Put them into a calendar.

## Renew one in time

1. Make the new certificate from the same authority, with the same names.
2. Put the key and the certificate in place of the old ones, both files one right after the other, with
   the same owner and mode.
3. Our own programs read them again for each new connection. A connection that is open goes on until it is
   closed. NATS reads them with `systemctl reload caudalis-nats`, and etcd by itself for each new
   connection.

**It worked if** `caudalis_certificate_expires_seconds` has the new time, within a minute.

Tried by: `a_link_uses_a_certificate_that_was_replaced`, `a_replaced_certificate_serves_the_next_connection`

## One has expired

**By itself.** Connections that are open often go on, and new ones fail. So it can stay hidden until the next
restart or cut of the network, and then a node or a cabinet is gone.

| Whose | What happens |
| --- | --- |
| `node` | The node loses the other nodes and the field processors. Another one takes over |
| `etcd-client` | The node gets no lease |
| `etcd` | This member is lost. **All at once, if all were made on the same day: nobody is in control** |
| `bus` | Everybody loses this bus |
| `field` | The cabinet hears no site. Its plans go after a minute |
| `agent`, `driver-…` | The signs of this cabinet are faulty |
| `api` | Consoles and `caudalis` do not trust the node |

**Do.** Renew it as above, and restart the program if it has given up.

Tried by: nobody has tried this with a certificate that ran out. That etcd turns away one that it does not
trust is tried by `inv_01_etcd_answers_only_whom_it_trusts`.

## A key has been stolen

There is no list of revoked certificates. What works is different for each:

- A node, field processor, integration or driver: take its name out of the configuration, so that
  `users.conf` no longer has it, and reload the bus. Then give the real one a new certificate **with another
  name**, or change the authority. A new certificate with the old name does not lock out the old one.
  Another name for a field processor means another field processor in the road, to which its signs move:
  two versions of the road. Changing the authority is less work.
- A node's key also opens the databases, whatever `users.conf` says, because every `node-…` may write there.
  Change the authority that the databases trust.
- `admin`, `api`, `bus` and the key of a database: change their authority. There is no list to take them
  from.
- etcd or `etcd-client`: whoever has it can take control away. Change the authority now.
- An operator's token: replace its line in `operators.conf`, and restart `caudalis-node`, first at the site that
  is not in control. The file is read only at the start, and **a node does not start with a mistake in it**,
  so see that the first one is ready before you go on. The administrator's token is also in the file that
  `cli.conf` names, and the probe's in `probe.token`.

Tried by: `inv_05_a_user_who_is_taken_out_is_out`, for the bus only.

## Change an authority

`ca.pem` may have several authorities, so nothing has to stop. For each kind:

1. Add the new authority to `ca.pem` everywhere, after the old one: nodes, field processors, both kinds of
   NATS, etcd, databases, probe, consoles and `caudalis`. Reload NATS and the databases, and **restart etcd,
   one member at a time, each only when all the others are well**. etcd reads its `ca.pem` only when it
   starts. Without the restart it turns away every certificate of step 2, its other members included, and
   then nobody is in control.
2. Replace every certificate by one from the new authority.
3. Take the old authority out of `ca.pem` everywhere, reload NATS, and restart etcd, one member at a time.

Only after step 3 is the old one worthless.

Tried by: nobody has tried this.
