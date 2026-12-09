//! The registrations of a responder, which one Session carries together: what each asks the node for, the
//! credits each has granted, which attempts run for which, and what the node has made of each.

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_proto::identifiers::{AttemptRef, ContractPackage, GroupName, OpId, RegId};
use ostrel_proto::ostrel::gateway::v1 as wire;
use tokio::time::Instant;

use crate::responder::credits::{Credits, CreditsError};
use crate::responder::handlers::{Handler, Handlers};
use crate::responder::labels::{InstanceLabels, InstanceLabelsError};
use crate::responder::registration::{Draft, REG_REF, Registration, RegistrationError};

/// Why an invocation cannot be charged to a registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ChargeError {
    #[error(transparent)]
    Unrequested(CreditsError),
    #[error("the invocation names no registration, and the responder holds several")]
    Unroutable,
    #[error("the invocation names `{reg_id}`, which this responder does not hold")]
    Unknown { reg_id: RegId },
}

/// What the node has made of a registration in the Session that is open.
#[derive(Debug, Clone, Copy)]
enum Binding {
    /// The node holds nothing of it yet.
    Unbound,
    /// The node held it in the last Session and has not said it holds it in this one.
    Bound(RegId),
    Confirmed(RegId),
}

impl Binding {
    fn reg_id(self) -> Option<RegId> {
        match self {
            Self::Unbound => None,
            Self::Bound(reg_id) | Self::Confirmed(reg_id) => Some(reg_id),
        }
    }
}

#[derive(Debug)]
struct Held {
    registration: Registration,
    handlers: BTreeMap<OpId, Handler>,
    credits: Credits,
    binding: Binding,
}

impl Held {
    fn register(&self, reg_ref: String) -> wire::Register {
        wire::Register {
            reg_ref,
            ..self.registration.to_wire(self.binding.reg_id())
        }
    }
}

/// Every registration of one responder, in the order the program declared them.
#[derive(Debug)]
pub(crate) struct Registrations {
    held: Vec<Held>,
    labels: InstanceLabels,
    unsayable_labels: Option<InstanceLabelsError>,
    owners: HashMap<AttemptRef, usize>,
}

/// The reference a registration is answered by: the first keeps the one a lone registration always had, so
/// what a responder of one registration writes does not depend on the others being possible.
fn reg_ref_of(index: usize) -> String {
    if index == 0 {
        REG_REF.to_owned()
    } else {
        format!("{REG_REF}-{index}")
    }
}

impl Registrations {
    /// The registrations the program declared, each with the handlers it serves, which are refused unless
    /// they are one registration per contract and group. Each declares its own labels; a `Hello` says them as
    /// one only where no registration repeats a label of another and they fit one instance.
    pub(crate) fn of(declared: Vec<(Draft, Handlers)>) -> Result<Self, RegistrationError> {
        let mut labels = Vec::new();
        let mut held: Vec<Held> = Vec::new();
        for (draft, handlers) in declared {
            let registration = Registration::of(draft, &handlers)?;
            labels.extend(
                registration
                    .labels()
                    .as_map()
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone())),
            );
            let served: BTreeMap<OpId, Handler> = registration
                .ops()
                .iter()
                .filter_map(|op| {
                    handlers
                        .handler(op)
                        .map(|handler| (op.clone(), handler.clone()))
                })
                .collect();
            if held.iter().any(|earlier| {
                earlier.registration.contract() == registration.contract()
                    && earlier.registration.group() == registration.group()
            }) {
                return Err(RegistrationError::RegistrationRepeated {
                    contract: registration.contract().clone(),
                    group: registration.group().clone(),
                });
            }
            held.push(Held {
                credits: Credits::new(registration.capacity()),
                registration,
                handlers: served,
                binding: Binding::Unbound,
            });
        }
        let (labels, unsayable_labels) = match InstanceLabels::declared(labels) {
            Ok(labels) => (labels, None),
            Err(unsayable) => (InstanceLabels::default(), Some(unsayable)),
        };
        Ok(Self {
            held,
            labels,
            unsayable_labels,
            owners: HashMap::new(),
        })
    }

    pub(crate) fn len(&self) -> usize {
        self.held.len()
    }

    /// What the responder says about itself in its `Hello`: the labels of every registration, as one, or none
    /// where they cannot be said as one.
    pub(crate) fn labels(&self) -> &InstanceLabels {
        &self.labels
    }

    /// Why the labels of the registrations cannot be said in a `Hello`, which only a node that keeps the labels
    /// of each registration can do without.
    pub(crate) fn labels_unsayable_in_a_hello(&self) -> Option<&InstanceLabelsError> {
        self.unsayable_labels.as_ref()
    }

    /// The `Register` frames of a node that holds none of them: every registration forgets the id a node
    /// gave it.
    pub(crate) fn fresh_registers(&mut self) -> Vec<wire::Register> {
        for held in &mut self.held {
            held.binding = Binding::Unbound;
        }
        self.registers_where(|binding| binding.reg_id().is_none())
    }

    /// The `Register` frames of the registrations a node that resumed the last Session does not hold.
    pub(crate) fn unbound_registers(&self) -> Vec<wire::Register> {
        self.registers_where(|binding| binding.reg_id().is_none())
    }

    /// The registrations a node that resumes the last Session re-binds, each named by its id.
    pub(crate) fn resumed(&self) -> Vec<wire::Register> {
        self.registers_where(|binding| binding.reg_id().is_some())
    }

    fn registers_where(&self, wanted: impl Fn(Binding) -> bool) -> Vec<wire::Register> {
        self.held
            .iter()
            .enumerate()
            .filter(|(_, held)| wanted(held.binding))
            .map(|(index, held)| held.register(reg_ref_of(index)))
            .collect()
    }

    /// The node holds the registration it knows as `reg_ref` under `reg_id`. Answers which registration that
    /// is, or nothing when none was asked for under that reference.
    pub(crate) fn confirm(&mut self, reg_ref: &str, reg_id: RegId) -> Option<usize> {
        let index = self.index_of(reg_ref)?;
        let held = self.held.get_mut(index)?;
        held.binding = Binding::Confirmed(reg_id);
        Some(index)
    }

    fn index_of(&self, reg_ref: &str) -> Option<usize> {
        (0..self.held.len()).find(|index| reg_ref_of(*index) == reg_ref)
    }

    pub(crate) fn all_confirmed(&self) -> bool {
        self.held
            .iter()
            .all(|held| matches!(held.binding, Binding::Confirmed(_)))
    }

    /// A node holds credits per Session: a new one holds none, and has confirmed none of the registrations
    /// it is asked to re-bind.
    pub(crate) fn new_session(&mut self) {
        for held in &mut self.held {
            held.credits.new_session();
            if let Binding::Confirmed(reg_id) = held.binding {
                held.binding = Binding::Bound(reg_id);
            }
        }
    }

    /// The credits to grant each registration now, given the attempts in flight, which count against the
    /// registration that took each of them. Nothing is granted until the node holds every registration, so
    /// that a refusal of one is known before any invocation of another is served.
    pub(crate) fn grants(&mut self, in_flight: &[AttemptRef]) -> Vec<(RegId, NonZeroU32)> {
        self.owners.retain(|attempt, _| in_flight.contains(attempt));
        if !self.all_confirmed() {
            return Vec::new();
        }
        let running = (0..self.held.len()).map(|index| {
            let running = in_flight
                .iter()
                .filter(|attempt| self.owners.get(*attempt) == Some(&index))
                .count();
            u32::try_from(running).unwrap_or(u32::MAX)
        });
        let running: Vec<u32> = running.collect();
        self.held
            .iter_mut()
            .zip(running)
            .filter_map(|(held, running)| {
                let reg_id = held.binding.reg_id()?;
                held.credits
                    .next_grant(running)
                    .map(|credits| (reg_id, credits))
            })
            .collect()
    }

    /// An invocation used a credit of the registration it names, or of the only registration the responder
    /// holds when it names none. Answers which registration that is. A registration the node has not
    /// confirmed in this Session holds no credit, so naming one is naming a registration not held.
    pub(crate) fn charge(
        &mut self,
        reg_id: Option<&RegId>,
        attempt: Option<&AttemptRef>,
    ) -> Result<usize, ChargeError> {
        let index = match reg_id {
            Some(reg_id) => self
                .held
                .iter()
                .position(|held| matches!(held.binding, Binding::Confirmed(held_id) if held_id == *reg_id))
                .ok_or(ChargeError::Unknown { reg_id: *reg_id })?,
            None if self.held.len() == 1 => 0,
            None => return Err(ChargeError::Unroutable),
        };
        self.held
            .get_mut(index)
            .ok_or(ChargeError::Unroutable)?
            .credits
            .invoked()
            .map_err(ChargeError::Unrequested)?;
        if let Some(attempt) = attempt {
            self.owners.insert(attempt.clone(), index);
        }
        Ok(index)
    }

    /// The handler of `op` in the registration at `index`, if that registration serves it.
    pub(crate) fn handler(&self, index: usize, op: &OpId) -> Option<&Handler> {
        self.held.get(index)?.handlers.get(op)
    }

    pub(crate) fn holds(&self, reg_id: &RegId) -> bool {
        self.held
            .iter()
            .any(|held| held.binding.reg_id().as_ref() == Some(reg_id))
    }

    /// The ids the node gave the registrations it holds, in declaration order.
    pub(crate) fn reg_ids(&self) -> Vec<RegId> {
        self.held
            .iter()
            .filter_map(|held| held.binding.reg_id())
            .collect()
    }

    /// When each registration stops waiting for its handlers, once a drain was asked for at `asked`.
    pub(crate) fn drain_deadlines(&self, asked: Instant) -> Vec<(usize, Instant)> {
        self.held
            .iter()
            .enumerate()
            .map(|(index, held)| (index, asked + held.registration.drain_timeout()))
            .collect()
    }

    /// How long a responder that shuts down waits at most, which is what the one that waits longest does.
    pub(crate) fn longest_drain_timeout(&self) -> Duration {
        self.held
            .iter()
            .map(|held| held.registration.drain_timeout())
            .max()
            .unwrap_or_default()
    }

    /// The contract and group of the registration the node knows as `reg_ref`.
    pub(crate) fn refused(&self, reg_ref: &str) -> Option<(ContractPackage, GroupName)> {
        let held = self.held.get(self.index_of(reg_ref)?)?;
        Some((
            held.registration.contract().clone(),
            held.registration.group().clone(),
        ))
    }

    /// Whether the attempt is one of those taken for a registration among `indices`.
    pub(crate) fn owned_by(&self, indices: &[usize], attempt: &AttemptRef) -> bool {
        self.owners
            .get(attempt)
            .is_some_and(|owner| indices.contains(owner))
    }

    pub(crate) fn group(&self, index: usize) -> Option<&GroupName> {
        self.held.get(index).map(|held| held.registration.group())
    }

    /// The ids of the registrations the node confirmed in the Session that is open.
    pub(crate) fn confirmed_ids(&self) -> Vec<RegId> {
        self.held
            .iter()
            .filter_map(|held| match held.binding {
                Binding::Confirmed(reg_id) => Some(reg_id),
                Binding::Unbound | Binding::Bound(_) => None,
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "registrations_test.rs"]
mod registrations_test;
