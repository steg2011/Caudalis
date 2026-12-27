use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use caudalis_proto::manage::field_order::What;
use caudalis_proto::manage::{
    FieldOrder, FieldOrderAnswer, MachineReport, NetworkAddress, Service, ServiceState,
};
use caudalis_proto::{FieldProcessorId, Now, Uptime};
use tracing::warn;

/// How often a site is told of the machine.
pub const REPORT_EVERY: Duration = Duration::from_secs(5);

/// How many orders to remember, so that none is carried out twice. They expire long before.
const REMEMBERED: usize = 64;

/// A service in the configuration of this field processor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    /// What orders call it.
    pub name: String,
    /// What it is for, for people.
    pub title: String,
    /// It can be switched on and off.
    pub feature: bool,
    /// The devices that need it.
    pub devices: Vec<String>,
}

/// How a service is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// Whether it runs.
    pub state: ServiceState,
    /// For how long, in milliseconds.
    pub since_ms: Option<u64>,
    /// How often it was started again by itself.
    pub restarts: u32,
    /// Its memory.
    pub memory_bytes: Option<u64>,
    /// The time that it has had a processor since it started.
    pub busy: Option<Duration>,
}

/// How the machine is. What cannot be read is absent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// As the maker calls it.
    pub model: String,
    /// The operating system.
    pub system: String,
    /// Its kernel.
    pub kernel: String,
    /// Such as "aarch64".
    pub architecture: String,
    /// How many processors it has.
    pub processors: u32,
    /// The time that its processors have been busy since it started, and the time that passed, both
    /// added up over all of them.
    pub busy: Option<(Duration, Duration)>,
    /// Memory in all, and what programs could still get.
    pub memory: Option<(u64, u64)>,
    /// Storage in all, and what is free.
    pub storage: Option<(u64, u64)>,
    /// Temperature of the processor in degrees Celsius.
    pub temperature_c: Option<i32>,
    /// How long it has been up.
    pub up_ms: Option<u64>,
    /// Its addresses, each with its network interface.
    pub addresses: Vec<(String, String)>,
    /// Each service, by name.
    pub services: BTreeMap<String, State>,
    /// It exists only in a simulation.
    pub simulated: bool,
}

/// The machine, for the simulator to replace.
pub trait Machine {
    /// How it is now.
    fn look(&mut self) -> Facts;

    /// Restarts a service. The error is for people.
    fn restart(&mut self, service: &str) -> Result<(), String>;

    /// Starts a feature and has it start with the machine, or stops it and has it stay off.
    fn switch(&mut self, feature: &str, on: bool) -> Result<(), String>;

    /// What was decided for a feature. `None` if nobody ever has.
    fn switched(&self, feature: &str) -> Option<bool>;

    /// Restarts the machine soon, so that an answer can still leave.
    fn restart_all(&mut self) -> Result<(), String>;
}

/// Decides which orders are carried out, and tells how the machine is.
#[derive(Debug)]
pub struct Manager<M> {
    field: FieldProcessorId,
    listed: Vec<Listed>,
    machine: M,
    /// The orders of late, and their answers.
    answered: VecDeque<FieldOrderAnswer>,
    report_at: Uptime,
    /// When it last looked, and how busy everything had been until then.
    before: Option<Looked>,
}

#[derive(Debug)]
struct Looked {
    at: Uptime,
    busy: Option<(Duration, Duration)>,
    services: BTreeMap<String, Duration>,
}

/// A part of a whole, in thousandths.
fn permille(part: Duration, whole: Duration) -> Option<u32> {
    let share = part.as_micros().checked_mul(1_000)?;
    u32::try_from(share.checked_div(whole.as_micros())?).ok()
}

impl<M: Machine> Manager<M> {
    /// Begins. A feature that nobody has decided on is switched off if no device needs it (spec 041,
    /// A5). If that fails it stays on, which costs only load.
    ///
    /// One that is off and serves a device is switched on: nobody can have decided that, because an
    /// order to switch off what serves a device is refused (ADR 0021). The devices came later, and
    /// their signs would be faulty until somebody noticed.
    pub fn new(field: FieldProcessorId, listed: Vec<Listed>, mut machine: M) -> Self {
        for service in listed.iter().filter(|service| service.feature) {
            let serves = !service.devices.is_empty();
            match machine.switched(&service.name) {
                None => {
                    let _ = machine.switch(&service.name, serves);
                }
                Some(false) if serves => {
                    if let Err(error) = machine.switch(&service.name, true) {
                        warn!(feature = %service.name, error, "a feature that serves a device stays off");
                    }
                }
                Some(_) => {}
            }
        }
        Self {
            field,
            listed,
            machine,
            answered: VecDeque::new(),
            report_at: Uptime::default(),
            before: None,
        }
    }

    /// The services in the configuration.
    pub fn listed(&self) -> &[Listed] {
        &self.listed
    }

    /// The machine.
    pub fn machine(&self) -> &M {
        &self.machine
    }

    /// The same, for the simulator to break.
    pub fn machine_mut(&mut self) -> &mut M {
        &mut self.machine
    }

    /// The report that is due, if one is.
    pub fn on_tick(&mut self, now: Now) -> Option<MachineReport> {
        if now.uptime < self.report_at {
            return None;
        }
        self.report_at = now.uptime + REPORT_EVERY;
        Some(self.report(now.uptime))
    }

    /// Carries an order out, or says why not. `None` if it is for another field processor.
    pub fn on_order(&mut self, now: Now, order: &FieldOrder) -> Option<FieldOrderAnswer> {
        if order.field_processor_id != self.field.as_str() || order.order_id.is_empty() {
            return None;
        }
        let known = |answer: &&FieldOrderAnswer| answer.order_id == order.order_id;
        if let Some(answer) = self.answered.iter().find(known) {
            // It came another way as well, or the answer was lost.
            return Some(answer.clone());
        }
        let done = if now.wall.as_millis() >= order.expires_at_ms {
            Err("the order came too late".to_owned())
        } else {
            self.carry_out(order)
        };
        let answer = FieldOrderAnswer {
            order_id: order.order_id.clone(),
            field_processor_id: self.field.as_str().to_owned(),
            problem: done.err().unwrap_or_default(),
        };
        self.answered.push_back(answer.clone());
        if self.answered.len() > REMEMBERED {
            self.answered.pop_front();
        }
        // Everybody should see at once what has changed.
        self.report_at = now.uptime;
        Some(answer)
    }

    fn carry_out(&mut self, order: &FieldOrder) -> Result<(), String> {
        let listed = |name: &str| {
            let found = self.listed.iter().find(|service| service.name == name);
            found.ok_or_else(|| format!("this field processor has no service {name:?}"))
        };
        match &order.what {
            Some(What::RestartService(name)) => {
                let service = listed(name)?;
                if service.feature && self.machine.switched(name) == Some(false) {
                    return Err(format!("{name} is switched off"));
                }
                self.machine.restart(name)
            }
            Some(What::RestartMachine(true)) => self.machine.restart_all(),
            Some(What::SwitchFeature(switch)) => {
                let service = listed(&switch.name)?;
                if !service.feature {
                    return Err(format!("{} is always on", switch.name));
                }
                if !switch.on && !service.devices.is_empty() {
                    let devices = service.devices.join(", ");
                    return Err(format!("{} is needed by {devices}", switch.name));
                }
                self.machine.switch(&switch.name, switch.on)
            }
            Some(What::RestartMachine(false)) | None => {
                Err("this release does not know that order".to_owned())
            }
        }
    }

    fn report(&mut self, now: Uptime) -> MachineReport {
        let facts = self.machine.look();
        let before = self.before.take();
        let passed = before.as_ref().map(|before| now.since(before.at));
        let load = |(busy, all): (Duration, Duration)| {
            let (busy_then, all_then) = before.as_ref()?.busy?;
            permille(busy.checked_sub(busy_then)?, all.checked_sub(all_then)?)
        };
        let load_permille = facts.busy.and_then(load);
        let service = |listed: &Listed| {
            let state = facts.services.get(&listed.name).copied();
            let state = state.unwrap_or_default();
            let then = before.as_ref().and_then(|b| b.services.get(&listed.name));
            let busy = state.busy.zip(then);
            // Less than before: it was started again.
            let busy = busy.and_then(|(busy, then)| busy.checked_sub(*then));
            Service {
                name: listed.name.clone(),
                title: listed.title.clone(),
                feature: listed.feature,
                enabled: !listed.feature || self.machine.switched(&listed.name) != Some(false),
                state: state.state.into(),
                since_ms: state.since_ms,
                restarts: state.restarts,
                memory_bytes: state.memory_bytes,
                load_permille: busy.zip(passed).and_then(|(b, p)| permille(b, p)),
                device_ids: listed.devices.clone(),
            }
        };
        let services = self.listed.iter().map(service).collect();
        let busy = facts.services.iter();
        let busy = busy.filter_map(|(name, state)| Some((name.clone(), state.busy?)));
        self.before = Some(Looked {
            at: now,
            busy: facts.busy,
            services: busy.collect(),
        });
        let addresses = facts.addresses.into_iter();
        MachineReport {
            field_processor_id: self.field.as_str().to_owned(),
            model: facts.model,
            system: facts.system,
            kernel: facts.kernel,
            architecture: facts.architecture,
            processors: facts.processors,
            load_permille,
            memory_bytes: facts.memory.map(|(all, _)| all),
            memory_available_bytes: facts.memory.map(|(_, available)| available),
            storage_bytes: facts.storage.map(|(all, _)| all),
            storage_free_bytes: facts.storage.map(|(_, free)| free),
            temperature_c: facts.temperature_c,
            up_ms: facts.up_ms,
            addresses: addresses
                .map(|(interface, address)| NetworkAddress { interface, address })
                .collect(),
            services,
            release: env!("CARGO_PKG_VERSION").to_owned(),
            simulated: facts.simulated,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use caudalis_proto::Timestamp;
    use caudalis_proto::manage::SwitchFeature;

    #[derive(Default)]
    struct Fake {
        done: Vec<String>,
        switched: BTreeMap<String, bool>,
        facts: Facts,
    }

    impl Machine for Fake {
        fn look(&mut self) -> Facts {
            self.facts.clone()
        }

        fn restart(&mut self, service: &str) -> Result<(), String> {
            self.done.push(format!("restart {service}"));
            Ok(())
        }

        fn switch(&mut self, feature: &str, on: bool) -> Result<(), String> {
            self.done.push(format!("{feature} {on}"));
            self.switched.insert(feature.to_owned(), on);
            Ok(())
        }

        fn switched(&self, feature: &str) -> Option<bool> {
            self.switched.get(feature).copied()
        }

        fn restart_all(&mut self) -> Result<(), String> {
            self.done.push("restart all".to_owned());
            Ok(())
        }
    }

    fn listed(name: &str, feature: bool, devices: &[&str]) -> Listed {
        Listed {
            name: name.into(),
            title: name.into(),
            feature,
            devices: devices.iter().map(|&d| d.into()).collect(),
        }
    }

    fn manager(machine: Fake) -> Manager<Fake> {
        let services = vec![
            listed("agent", false, &["s1"]),
            listed("rta", true, &["s1"]),
            listed("ntcip", true, &[]),
        ];
        Manager::new("fp1".into(), services, machine)
    }

    fn at(ms: u64) -> Now {
        Now {
            wall: Timestamp::from_millis(1_000_000 + ms),
            uptime: Uptime::from_millis(ms),
        }
    }

    fn order(id: &str, what: What) -> FieldOrder {
        FieldOrder {
            order_id: id.into(),
            field_processor_id: "fp1".into(),
            expires_at_ms: 1_010_000,
            operator: "ann".into(),
            what: Some(what),
        }
    }

    fn switch(name: &str, on: bool) -> What {
        let name = name.to_owned();
        What::SwitchFeature(SwitchFeature { name, on })
    }

    #[test]
    fn a_feature_that_serves_nothing_is_off_until_somebody_wants_it() {
        let mut manager = manager(Fake::default());
        assert_eq!(manager.machine.done, ["rta true", "ntcip false"]);
        let answer = manager.on_order(at(1), &order("1", switch("ntcip", true)));
        assert_eq!(answer.unwrap().problem, "");
        // What somebody decided outlasts a restart.
        let again = super::Manager::new(
            "fp1".into(),
            manager.listed.clone(),
            Fake {
                switched: manager.machine.switched.clone(),
                ..Fake::default()
            },
        );
        assert!(again.machine.done.is_empty());
        assert_eq!(again.machine.switched("ntcip"), Some(true));
    }

    #[test]
    fn a_feature_that_was_off_is_on_once_it_serves_a_device() {
        // Switched off at the first start, when no sign was its own.
        let off = BTreeMap::from([("rta".to_owned(), false), ("ntcip".to_owned(), false)]);
        let manager = manager(Fake {
            switched: off,
            ..Fake::default()
        });
        // `rta` has a sign now. `ntcip` still has none, and stays as it was.
        assert_eq!(manager.machine.done, ["rta true"]);
        assert_eq!(manager.machine.switched("rta"), Some(true));
        assert_eq!(manager.machine.switched("ntcip"), Some(false));
    }

    #[test]
    fn an_order_is_carried_out_once() {
        let mut manager = manager(Fake::default());
        manager.machine.done.clear();
        let restart = order("1", What::RestartService("agent".into()));
        let first = manager.on_order(at(1), &restart).unwrap();
        assert_eq!(manager.on_order(at(2), &restart), Some(first));
        // Also if it comes again after its time.
        manager.on_order(at(20_000), &restart).unwrap();
        assert_eq!(manager.machine.done, ["restart agent"]);
    }

    #[test]
    fn inv_07_a_late_order_does_nothing() {
        let mut manager = manager(Fake::default());
        manager.machine.done.clear();
        let restart = order("1", What::RestartMachine(true));
        let answer = manager.on_order(at(10_000), &restart).unwrap();
        assert_eq!(answer.problem, "the order came too late");
        assert!(manager.machine.done.is_empty());
        manager.on_order(at(9_999), &order("2", What::RestartMachine(true)));
        assert_eq!(manager.machine.done, ["restart all"]);
    }

    #[test]
    fn what_is_not_listed_or_is_needed_is_refused() {
        let mut manager = manager(Fake::default());
        manager.machine.done.clear();
        let cases = [
            (What::RestartService("sshd".into()), "no service \"sshd\""),
            (What::RestartService("ntcip".into()), "switched off"),
            (switch("sshd", false), "no service"),
            (switch("agent", false), "always on"),
            (switch("rta", false), "needed by s1"),
            (What::RestartMachine(false), "does not know"),
        ];
        for (n, (what, why)) in cases.into_iter().enumerate() {
            let answer = manager.on_order(at(1), &order(&n.to_string(), what));
            let problem = answer.unwrap().problem;
            assert!(problem.contains(why), "{problem}");
        }
        let mut other = order("9", What::RestartMachine(true));
        other.field_processor_id = "fp2".into();
        assert_eq!(manager.on_order(at(1), &other), None);
        assert!(manager.machine.done.is_empty());
    }

    #[test]
    fn load_is_what_happened_since_the_last_report() {
        let mut manager = manager(Fake::default());
        let seconds = Duration::from_secs;
        let mut look = |ms, busy, all, agent| {
            let facts = &mut manager.machine.facts;
            facts.busy = Some((seconds(busy), seconds(all)));
            let state = State {
                busy: Some(seconds(agent)),
                ..State::default()
            };
            facts.services.insert("agent".into(), state);
            let report = manager.on_tick(at(ms))?;
            Some((report.load_permille, report.services[0].load_permille))
        };
        assert_eq!(look(0, 100, 1_000, 10), Some((None, None)));
        assert_eq!(look(4_999, 0, 0, 0), None);
        assert_eq!(look(5_000, 105, 1_020, 11), Some((Some(250), Some(200))));
        // The agent was started again.
        assert_eq!(look(10_000, 105, 1_040, 1), Some((Some(0), None)));
        // Everybody hears at once what an order has done.
        let mut order = order("1", switch("ntcip", true));
        order.expires_at_ms += 1_000;
        manager.on_order(at(10_001), &order);
        assert!(manager.on_tick(at(10_001)).unwrap().services[2].enabled);
    }
}
