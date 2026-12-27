use std::time::Duration;

use caudalis_lease::{LeaseEvent, LeaseManager, StoreReply, StoreRequest};
use caudalis_proto::field::{Command, CommandAck};
use caudalis_proto::{DeviceId, NodeId, Now, SiteId, Uptime};

use crate::{CommandDesk, CommandStatus, Order};

/// This node does not hold the lease, so it may not command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("this node is not in control")]
pub struct NotInControl;

/// A command and the gateways to hand it to.
#[derive(Clone, Debug, PartialEq)]
pub struct Dispatch {
    /// The command, stamped and ready to send.
    pub command: Command,
    /// Every gateway, at both sites. Authority is separate from path (ADR 0003).
    pub gateways: Vec<NodeId>,
}

/// One node's right to command, and its command desk while it has that right.
///
/// This is the only way to get a desk in a running system, so nothing can be issued
/// without a lease that is valid at that moment (INV-02).
#[derive(Clone, Debug)]
pub struct Commander {
    lease: LeaseManager,
    gateways: Vec<NodeId>,
    validity: Duration,
    /// Present from the moment the lease is acquired until it is known to be lost. That
    /// includes time past the fence, when it may not be used.
    desk: Option<CommandDesk>,
}

impl Commander {
    /// Starts without control.
    pub fn new(lease: LeaseManager, gateways: Vec<NodeId>, validity: Duration) -> Self {
        Self {
            lease,
            gateways,
            validity,
            desk: None,
        }
    }

    /// How long a command may still take effect after it was sent.
    pub(crate) fn validity(&self) -> Duration {
        self.validity
    }

    /// The epoch this node may command under right now, if any.
    pub fn authority(&self, now: Uptime) -> Option<u64> {
        self.lease.authority(now)
    }

    /// The lease manager, for its status.
    pub fn lease(&self) -> &LeaseManager {
        &self.lease
    }

    /// The desk of the present tenure, for the status of what was sent.
    pub fn desk(&self) -> Option<&CommandDesk> {
        self.desk.as_ref()
    }

    /// Stamps a command, if this node is in control at this moment.
    pub fn issue(
        &mut self,
        now: Now,
        device: &DeviceId,
        order: Order,
    ) -> Result<Dispatch, NotInControl> {
        let command = self.open_desk(now)?.issue(now.wall, device, order);
        Ok(self.to_all(command))
    }

    /// The same for a probe.
    pub fn probe(
        &mut self,
        now: Now,
        canary: &DeviceId,
        order: Order,
    ) -> Result<Dispatch, NotInControl> {
        let command = self.open_desk(now)?.probe(now.wall, canary, order);
        Ok(self.to_all(command))
    }

    /// Uses up the next number in the command sequence of a device: a command sent before is older than
    /// whatever gets it, and one sent later is newer.
    pub(crate) fn reserve(
        &mut self,
        now: Now,
        device: &DeviceId,
    ) -> Result<(u64, u64), NotInControl> {
        Ok(self.open_desk(now)?.reserve(device))
    }

    fn open_desk(&mut self, now: Now) -> Result<&mut CommandDesk, NotInControl> {
        let epoch = self.lease.authority(now.uptime).ok_or(NotInControl)?;
        let desk = self.desk.as_mut().filter(|desk| desk.epoch() == epoch);
        desk.ok_or(NotInControl)
    }

    fn to_all(&self, command: Command) -> Dispatch {
        Dispatch {
            command,
            gateways: self.gateways.clone(),
        }
    }

    /// Gives up control in favour of a site, at once (INV-02). Returns the desk of the
    /// tenure that this ends.
    pub fn release(&mut self, now: Uptime, to: SiteId) -> Option<CommandDesk> {
        self.lease.release(now, to).then(|| self.desk.take())?
    }

    /// There has been this epoch, so the next one is higher (INV-04).
    pub fn has_seen(&mut self, epoch: u64) {
        self.lease.has_seen(epoch);
    }

    /// Does what is due. Returns the next request for the lease store. A node that is not
    /// `ready` does not compete for the lease (INV-24).
    pub fn on_tick(&mut self, now: Now, ready: bool) -> Option<StoreRequest> {
        if let Some(desk) = &mut self.desk {
            desk.on_tick(now.wall);
        }
        self.lease.poll(now.uptime, ready)
    }

    /// Takes a reply from the lease store.
    ///
    /// Returns the desk of a tenure that has ended, with what was known of its commands.
    pub fn on_store_reply(&mut self, now: Uptime, reply: &StoreReply) -> Option<CommandDesk> {
        match self.lease.on_reply(now, reply)? {
            LeaseEvent::Acquired { epoch } => {
                let desk = CommandDesk::new(epoch, self.validity);
                self.desk.replace(desk.sent_to(self.gateways.len()))
            }
            LeaseEvent::Lost => self.desk.take(),
        }
    }

    /// Takes a reply to a command. Replies to other nodes' commands come here too.
    ///
    /// Returns the command's new status if this changed it.
    pub fn on_ack(&mut self, ack: &CommandAck) -> Option<&CommandStatus> {
        self.desk.as_mut()?.on_ack(ack)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DEFAULT_VALIDITY;
    use caudalis_lease::{LeaseConfig, MemoryStore, Scope};
    use caudalis_proto::Timestamp;
    use caudalis_proto::field::output_value::Value;

    fn at(millis: u64) -> Uptime {
        Uptime::from_millis(millis)
    }

    fn both(millis: u64) -> Now {
        let wall = Timestamp::from_millis(1_000_000 + millis);
        let uptime = at(millis);
        Now { wall, uptime }
    }

    fn commander(node: &str, boot: u64) -> Commander {
        let config = LeaseConfig::new(Scope("all".into()), node.into(), "a".into(), 3);
        let lease = LeaseManager::new(config, boot, at(0));
        Commander::new(lease, vec!["a1".into(), "b1".into()], DEFAULT_VALIDITY)
    }

    fn drive(commander: &mut Commander, store: &mut MemoryStore, now: u64) {
        if let Some(request) = commander.on_tick(both(now), true) {
            let outcome = store.apply(at(now), &request.scope, &request.op);
            let reply = StoreReply {
                id: request.id,
                outcome,
            };
            commander.on_store_reply(at(now), &reply);
        }
    }

    fn issue(commander: &mut Commander, now: u64) -> Result<Dispatch, NotInControl> {
        let order = Order::operator(Some(Value::SpeedKmh(80).into()));
        commander.issue(both(now), &"s1".into(), order)
    }

    #[test]
    fn inv_02_nothing_is_issued_without_a_valid_lease() {
        let mut store = MemoryStore::default();
        let mut node = commander("a1", 100);
        assert_eq!(issue(&mut node, 0), Err(NotInControl));
        for now in 0..5 {
            drive(&mut node, &mut store, now);
        }
        let dispatch = issue(&mut node, 5).unwrap();
        assert_eq!(dispatch.command.epoch(), 1);
        // INV-08: both sites' gateways get it.
        assert_eq!(dispatch.gateways, ["a1".into(), "b1".into()]);
        // Cut off, or paused, until after the fence. The desk is still there; the right to
        // use it is not.
        let fence = node.lease().fence_at().unwrap().as_millis();
        assert!(issue(&mut node, fence - 1).is_ok());
        assert_eq!(issue(&mut node, fence), Err(NotInControl));
        assert!(node.desk().is_some());
        // Setting the machine's clock back does not bring the right back.
        let mut now = both(fence);
        now.wall = Timestamp::from_millis(0);
        let order = Order::operator(Some(Value::SpeedKmh(80).into()));
        let issued = node.issue(now, &"s1".into(), order);
        assert_eq!(issued, Err(NotInControl));
    }

    #[test]
    fn a_new_tenure_gets_a_new_desk() {
        let mut store = MemoryStore::default();
        let mut node = commander("a1", 100);
        for now in 0..5 {
            drive(&mut node, &mut store, now);
        }
        issue(&mut node, 5).unwrap();
        issue(&mut node, 5).unwrap();
        for now in 10_000..10_010 {
            drive(&mut node, &mut store, now);
        }
        let command = issue(&mut node, 10_010).unwrap().command;
        assert_eq!((command.epoch(), command.sequence()), (2, 1));
    }
}
