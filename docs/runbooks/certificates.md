# Certificates

Which there are, and where, is in [deploy/README.md](../../deploy/README.md#certificates).

`caudalis_certificate_expires_seconds` tells when those of nodes and agents expire, and the log warns once a
day in the last 14 days. **Nothing watches those of NATS, etcd, the databases and the authorities.**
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

Tried by: `inv_01_etcd_answers_only_whom_it_trusts`

## A key has been stolen

There is no list of revoked certificates. What works is different for each:

- A node, field processor, integration or driver: take its name out of the configuration, so that
  `users.conf` no longer has it, and reload the bus. Then give the real one a new certificate **with another
  name**, or change the authority. A new certificate with the old name does not lock out the old one.
- etcd or `etcd-client`: whoever has it can take control away. Change the authority now.
- An operator's token: replace its line in `operators.conf`, and restart `caudalis-node`, first at the site that
  is not in control.

Tried by: `inv_05_a_user_who_is_taken_out_is_out`

## Change an authority

`ca.pem` may have several authorities, so nothing has to stop. For each kind:

1. Add the new authority to `ca.pem` everywhere, after the old one. Reload NATS.
2. Replace every certificate by one from the new authority.
3. Take the old authority out of `ca.pem` everywhere, reload NATS, and restart etcd, one member at a time.

Only after step 3 is the old one worthless.

Tried by: nobody has tried this.
