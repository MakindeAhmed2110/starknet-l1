//! The name a node gives each proof it asks to have verified (design §8.8).

/// Names a proof the node asked to have verified ([`crate::node::Action::VerifyProof`]),
/// until it is told whether the proof verifies. A node names no two of its checks alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProofCheckId(pub u64);
