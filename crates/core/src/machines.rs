use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use caudalis_proto::manage::field_order::What;
use caudalis_proto::manage::{FieldOrder, FieldOrderAnswer, MachineReport};
use caudalis_proto::{FieldProcessorId, Now, Uptime};

use crate::{NotInControl, STALE_AFTER};

/// How long the manager of a field processor has to carry an order out, as for a command (INV-07).
const VALID: Duration = Duration::from_secs(10);
/// How long to wait for an answer.
const ANSWERED: Duration = Duration::from_secs(15);
/// How many orders to remember for each field processor.
const REMEMBERED: usize = 10;

/// An order was not given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OrderError {
    /// This node may not command.
    #[error(transparent)]
    NotInControl(#[from] NotInControl),
    /// Nobody would carry it out.
    #[error("the manager of this field processor has not been heard lately")]
    Silent,
}

/// What came of an order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrderState {
    /// Nobody has answered yet.
    Waiting,
    /// It was carried out.
    Done,
    /// It was not, and this is why.
    Refused(String),
    /// Nobody has answered in time. It may have been carried out.
    Unanswered,
}

/// An order that was given here.
#[derive(Clone, Debug, PartialEq)]
pub struct GivenOrder {
    /// The order.
    pub order: FieldOrder,
    /// When.
    pub given_at: Uptime,
    answer: Option<FieldOrderAnswer>,
}

impl GivenOrder {
    /// What came of it.
    pub fn state(&self, now: Uptime) -> OrderState {
        match &self.answer {
            Some(answer) if answer.problem.is_empty() => OrderState::Done,
            Some(answer) => OrderState::Refused(answer.problem.clone()),
            None if now.since(self.given_at) >= ANSWERED => OrderState::Unanswered,
            None => OrderState::Waiting,
        }
    }
}

/// What the manager of a field processor said last.
#[derive(Clone, Debug, PartialEq)]
pub struct KnownMachine {
    /// Its words.
    pub report: MachineReport,
    /// When they came.
    pub heard_at: Uptime,
}

impl KnownMachine {
    /// Whether it has been silent for too long.
    pub fn silent(&self, now: Uptime) -> bool {
        now.since(self.heard_at) >= STALE_AFTER
    }
}

/// The field processors as machines (spec 041). Nothing here says what a sign shows (INV-21).
#[derive(Clone, Debug, Default)]
pub struct Machines {
    known: BTreeMap<FieldProcessorId, KnownMachine>,
    /// The newest first.
    orders: BTreeMap<FieldProcessorId, VecDeque<GivenOrder>>,
    given: u64,
    /// Not sent yet.
    leaving: Vec<FieldOrder>,
}

/// What an order asks for, for people.
pub fn order_text(what: Option<&What>) -> String {
    match what {
        Some(What::RestartService(name)) => format!("restart {name}"),
        Some(What::RestartMachine(_)) => "restart the machine".to_owned(),
        Some(What::SwitchFeature(switch)) => {
            format!(
                "switch {} {}",
                switch.name,
                if switch.on { "on" } else { "off" }
            )
        }
        None => "nothing".to_owned(),
    }
}

impl Machines {
    /// Takes what a manager says of its machine.
    pub(crate) fn on_report(&mut self, now: Uptime, report: MachineReport) {
        let field = FieldProcessorId::new(&report.field_processor_id);
        let heard_at = now;
        self.known.insert(field, KnownMachine { report, heard_at });
    }

    /// Takes what came of an order.
    pub(crate) fn on_answer(&mut self, answer: &FieldOrderAnswer) {
        let field = FieldProcessorId::new(&answer.field_processor_id);
        let mut orders = self.orders.get_mut(&field).into_iter().flatten();
        if let Some(given) = orders.find(|given| given.order.order_id == answer.order_id) {
            given.answer = Some(answer.clone());
        }
    }

    /// Gives an order. `names` begins its ID, and is unique to this start of this node.
    pub(crate) fn order(
        &mut self,
        now: Now,
        names: &str,
        operator: &str,
        field: &FieldProcessorId,
        what: What,
    ) -> Result<String, OrderError> {
        let known = self.known.get(field);
        if known.is_none_or(|known| known.silent(now.uptime)) {
            return Err(OrderError::Silent);
        }
        self.given += 1;
        let order = FieldOrder {
            order_id: format!("{names}-{}", self.given),
            field_processor_id: field.as_str().to_owned(),
            expires_at_ms: (now.wall + VALID).as_millis(),
            operator: operator.to_owned(),
            what: Some(what),
        };
        self.leaving.push(order.clone());
        let id = order.order_id.clone();
        let orders = self.orders.entry(field.clone()).or_default();
        orders.push_front(GivenOrder {
            order,
            given_at: now.uptime,
            answer: None,
        });
        orders.truncate(REMEMBERED);
        Ok(id)
    }

    /// The orders that are to leave now.
    pub(crate) fn take_orders(&mut self) -> Vec<FieldOrder> {
        std::mem::take(&mut self.leaving)
    }

    /// Every machine that has been heard.
    pub fn known(&self) -> &BTreeMap<FieldProcessorId, KnownMachine> {
        &self.known
    }

    /// The last orders for a field processor, the newest first.
    pub fn orders(&self, field: &FieldProcessorId) -> impl Iterator<Item = &GivenOrder> {
        self.orders.get(field).into_iter().flatten()
    }
}
