//! Fake accounts: a signing key of any signature scheme, from a seed that is not secret.

use core::fmt;

use ledger_core::{
    AccountAuthorization, AccountDefinition, AccountDefinitionError, AccountDelays, ActionBody,
    Address, SchemeLengthError, SignatureScheme, SigningError, SigningKey, Transaction,
};

/// A fake signing key and the policy a test can install for it.
/// Its seed comes from fake, non-secret randomness, so the key protects nothing.
pub struct FakeAccount {
    signing_key: SigningKey,
    definition: AccountDefinition,
}

impl FakeAccount {
    /// The account whose `scheme` key derives from `seed`, which must be `scheme.seed_bytes()`
    /// long. The account starts with the single-key policy.
    pub fn from_seed(scheme: SignatureScheme, seed: &[u8]) -> Result<Self, SchemeLengthError> {
        let signing_key = SigningKey::from_seed(scheme, seed)?;
        let definition = AccountDefinition::initial(signing_key.address());
        Ok(Self {
            signing_key,
            definition,
        })
    }

    /// The account's signature scheme.
    pub fn scheme(&self) -> SignatureScheme {
        self.signing_key.scheme()
    }

    /// The original signing key hash.
    pub fn address(&self) -> Address {
        self.signing_key.address()
    }

    /// The policy used by the fixture.
    pub fn definition(&self) -> &AccountDefinition {
        &self.definition
    }

    /// This account with a definition of its one key that has `delays`, the watchtowers
    /// `watchtowers` and the guardian `guardian`, with the same address. Watchtowers are sorted with no
    /// address twice, and a recovery delay needs a guardian.
    ///
    /// # Errors
    ///
    /// [`AccountDefinitionError`] for a definition [`AccountDefinition::new`] refuses.
    pub fn with_policy(
        mut self,
        delays: AccountDelays,
        watchtowers: Vec<Address>,
        guardian: Option<Address>,
    ) -> Result<Self, AccountDefinitionError> {
        self.definition = AccountDefinition::new(
            vec![self.signing_key.public_key().key_hash()],
            1,
            delays,
            watchtowers,
            guardian,
        )?;
        Ok(self)
    }

    /// The account's signing key.
    pub fn signing_key(&self) -> &SigningKey {
        &self.signing_key
    }

    /// `body` as a transaction of the account design with this account's authorization as
    /// the owner's, and no custody authorization. It signs whatever body it is given, even one whose sender is another account or one that says it is signed
    /// with the custodian, so tests can build mismatched transactions.
    pub fn sign_action(&self, body: ActionBody) -> Result<Transaction, SigningError> {
        let owner = self.signing_key.authorize_tx(&body.action_hash())?;
        Ok(Transaction::Action {
            body: Box::new(body),
            authorization: AccountAuthorization::Owner(owner),
        })
    }

    /// `body` as a transaction of the account design with this account's authorization as the
    /// owner's and `guardian`'s as the custodian's: what a body whose signer set is `both`
    /// carries. Like [`Self::sign_action`], it signs whatever body it is given.
    pub fn co_sign_action(
        &self,
        body: ActionBody,
        guardian: &FakeAccount,
    ) -> Result<Transaction, SigningError> {
        let tx_hash = body.action_hash();
        let owner = self.signing_key.authorize_tx(&tx_hash)?;
        let custodian = guardian.signing_key.authorize_tx(&tx_hash)?;
        Ok(Transaction::Action {
            body: Box::new(body),
            authorization: AccountAuthorization::Both { owner, custodian },
        })
    }

    /// `body` as a transaction of the account design with this account's authorization as the
    /// guardian's alone: what a body whose signer set is `guardian`, a recovery of an account
    /// this one guards, carries. Like [`Self::sign_action`], it signs whatever body it is given, so
    /// tests can build mismatched transactions: verifying the signatures of one whose signer
    /// set is not `guardian` fails with [`ledger_core::VerifyError::SignerSetMismatch`].
    pub fn sign_as_guardian(&self, body: ActionBody) -> Result<Transaction, SigningError> {
        let guardian = self.signing_key.authorize_tx(&body.action_hash())?;
        Ok(Transaction::Action {
            body: Box::new(body),
            authorization: AccountAuthorization::Guardian(guardian),
        })
    }
}

/// `FakeAccount(<scheme>, address=<hex>)`.
impl fmt::Debug for FakeAccount {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "FakeAccount({}, address={})",
            self.scheme(),
            self.address()
        )
    }
}

#[cfg(test)]
#[path = "fake_account_test.rs"]
mod fake_account_test;
