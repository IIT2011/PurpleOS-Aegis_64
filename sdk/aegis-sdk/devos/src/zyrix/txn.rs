//! Pure transaction finite-state machine. Persistence (write ordering,
//! sync barriers, generation commit) lives in the kernel adapter; this
//! module only defines legal transitions so host tests can pin them.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxnState {
    Created,
    Prepared,
    Validated,
    Staged,
    Durable,
    Committed,
    Audited,
    Aborted,
    RolledBack,
    RecoveryRequired,
    IntegrityFailure,
}

impl TxnState {
    pub fn can_transition(self, to: TxnState) -> bool {
        use TxnState::*;
        match self {
            Created => matches!(to, Prepared | Aborted),
            Prepared => matches!(to, Validated | Aborted),
            Validated => matches!(to, Staged | Aborted | IntegrityFailure),
            Staged => matches!(to, Durable | Aborted | IntegrityFailure | RecoveryRequired),
            Durable => matches!(to, Committed | RecoveryRequired),
            Committed => matches!(to, Audited),
            RecoveryRequired => matches!(to, Committed | RolledBack),
            IntegrityFailure => matches!(to, Aborted),
            Audited | Aborted | RolledBack => false,
        }
    }

    /// True only once the durable commit point has passed *and*
    /// activation completed. `Durable` alone is not committed.
    pub fn is_committed(self) -> bool {
        matches!(self, TxnState::Committed | TxnState::Audited)
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            TxnState::Audited | TxnState::Aborted | TxnState::RolledBack
        )
    }
}

#[cfg(test)]
mod tests {
    use super::TxnState::*;

    #[test]
    fn happy_path_and_failures() {
        assert!(Created.can_transition(Prepared));
        assert!(Prepared.can_transition(Validated));
        assert!(Validated.can_transition(Staged));
        assert!(Staged.can_transition(Durable));
        assert!(Durable.can_transition(Committed));
        assert!(Committed.can_transition(Audited));
        assert!(!Durable.is_committed());
        assert!(Committed.is_committed());
        assert!(!Created.can_transition(Committed));
        assert!(Staged.can_transition(IntegrityFailure));
        assert!(RecoveryRequired.can_transition(RolledBack));
        assert!(Audited.is_terminal() && !Committed.is_terminal());
    }
}
