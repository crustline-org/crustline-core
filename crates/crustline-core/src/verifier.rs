//! The complete verification procedure, with identities kept in memory.

use std::collections::HashMap;

use crate::Code;
use crate::identity::Identity;
use crate::record::{Network, Record, RecordType, SubjectId};

/// Verifies records of any type and remembers the identity records.
///
/// It never forgets an identity, so it suits a program that handles a limited
/// set of records.
pub struct Verifier {
    network: Network,
    identities: HashMap<SubjectId, Identity>,
}

impl Verifier {
    pub fn new(network: Network) -> Self {
        Self {
            network,
            identities: HashMap::new(),
        }
    }

    /// What is known about an identity.
    pub fn identity(&self, id: SubjectId) -> Option<&Identity> {
        self.identities.get(&id)
    }

    /// Verifies one record at the time `now`, which must not decrease from
    /// call to call.
    pub fn process(&mut self, wire: &[u8], now: u64) -> Result<Record, Code> {
        let record = Record::parse(wire)?;
        record.check_network(self.network)?;
        let id = record.subject_id();
        if record.record_type() == RecordType::Inception {
            let identity = Identity::from_inception(&record)?;
            self.identities.entry(id).or_insert(identity);
            return Ok(record);
        }
        let identity = self.identities.get_mut(&id).ok_or(Code::BadChain)?;
        match record.record_type() {
            RecordType::Delegation => identity.apply(&record, now).map(|_| record),
            _ => identity.verify(&record, now).map(|_| record),
        }
    }
}
