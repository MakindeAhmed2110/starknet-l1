//! What JavaScript calls: a key type, and free functions that take and return JSON strings.
//! Each is a thin wrapper over the crate's Rust functions, which the native tests cover.

use ledger_core::{NetworkId, SignatureScheme, Transaction};
use wasm_bindgen::prelude::*;

use crate::action::{
    ActionRequest, PreviewContext, SigningMode, preview_action, sign_action, sign_approved,
    tx_body, unsigned_action,
};
use crate::hex_bytes::{from_hex_capped, to_hex};
use crate::policy_fields::policy_from_view;
use crate::transaction_view::{PolicyView, policy_view, view_transaction};
use crate::wallet_account::WalletAccount;

/// A devnet account's signing key with the account it signs for, held in the browser's memory.
/// This type gives JavaScript the address and the public key and not the signing key, but
/// JavaScript made the key from a seed it holds (or from a funded account's public seed), so
/// the key is no secret from the page. The signer worker keeps every key it loads until the
/// worker ends, so it never calls `free()`; a caller that drops a key early frees it with
/// `free()`.
#[wasm_bindgen]
pub struct WalletKey {
    account: WalletAccount,
}

#[wasm_bindgen]
impl WalletKey {
    /// Funded account `index` of the devnet with network id `network` and signature
    /// schemes in the order reported by the node.
    ///
    /// # Errors
    ///
    /// Reject an empty, unordered or unknown scheme list.
    pub fn funded(
        network: u64,
        index: u32,
        scheme_names: Vec<String>,
    ) -> Result<WalletKey, JsError> {
        let schemes = scheme_names
            .iter()
            .map(|name| scheme_named(name))
            .collect::<Result<Vec<_>, _>>()?;
        if schemes.is_empty() || !schemes.is_sorted_by(|left, right| left.tag() < right.tag()) {
            return Err(JsError::new(
                "expected signature schemes in increasing tag order",
            ));
        }
        Ok(Self {
            account: WalletAccount::funded(network, u64::from(index), &schemes),
        })
    }

    /// The account of the key that `seed_hex` (`0x` and the scheme's seed length in hex, drawn
    /// at random by the browser) gives under the scheme named `scheme_name`: an account made
    /// in the wallet, a single-key account derived from its key.
    #[wasm_bindgen(js_name = fromSeed)]
    pub fn from_seed(scheme_name: &str, seed_hex: &str) -> Result<WalletKey, JsError> {
        let scheme = scheme_named(scheme_name)?;
        let account = WalletAccount::from_seed_hex(scheme, seed_hex).map_err(to_js_error)?;
        Ok(Self { account })
    }

    /// The account's address, `0x` and 64 hex digits.
    #[wasm_bindgen(getter)]
    pub fn address(&self) -> String {
        to_hex(self.account.address().as_bytes())
    }

    /// The requested guardian, `0x` hex, which co-signs its transfers; `undefined` for none.
    #[wasm_bindgen(getter)]
    pub fn guardian(&self) -> Option<String> {
        self.account
            .guardian()
            .map(|guardian| to_hex(guardian.as_bytes()))
    }

    /// Owner-signed setup for a fresh guarded account, in the changePolicy wire format.
    #[wasm_bindgen(js_name = setupChange)]
    pub fn setup_change(&self) -> Result<String, JsError> {
        to_json(&policy_view(self.account.policy()))
    }

    /// The public key, `0x` hex.
    #[wasm_bindgen(getter, js_name = publicKey)]
    pub fn public_key(&self) -> String {
        to_hex(self.account.signing_key().public_key().as_bytes())
    }

    /// The signature scheme, as its standard names it.
    #[wasm_bindgen(getter)]
    pub fn scheme(&self) -> String {
        self.account.signing_key().scheme().name().to_owned()
    }

    /// The action `request_json` (an `ActionRequest`) asks for, signed by this key alone: a
    /// `SignedAction` as JSON. The key signs as the owner of its own account for the signer
    /// set `owner`, and as the guardian of the request's `sender` for `guardian`, a recovery.
    /// The set `both` needs the guardian's key too ([`Self::co_sign_action`]).
    #[wasm_bindgen(js_name = signAction)]
    pub fn sign_action(&self, request_json: &str) -> Result<String, JsError> {
        self.signed(request_json, None)
    }

    /// The action `request_json` asks for, signed by this key as the owner of its own account
    /// and by `guardian`'s as its guardian: what the signing mode `both` carries. A request of
    /// another set is signed as [`Self::sign_action`] signs it, without `guardian`.
    #[wasm_bindgen(js_name = coSignAction)]
    pub fn co_sign_action(
        &self,
        request_json: &str,
        guardian: &WalletKey,
    ) -> Result<String, JsError> {
        self.signed(request_json, Some(guardian))
    }

    /// Encode an unsigned transaction to request guardian approval.
    #[wasm_bindgen(js_name = unsignedAction)]
    pub fn unsigned_action(&self, request_json: &str) -> Result<String, JsError> {
        let request = parse_json::<ActionRequest>(request_json)?;
        let body = tx_body(self.account.address(), &request).map_err(to_js_error)?;
        to_json(&unsigned_action(body, NetworkId(request.network)))
    }

    /// Verify the guardian's reply against the reviewed request and add any owner signature.
    #[wasm_bindgen(js_name = signApproved)]
    pub fn sign_approved(&self, request_json: &str, approval_hex: &str) -> Result<String, JsError> {
        let request = parse_json::<ActionRequest>(request_json)?;
        let body = tx_body(self.account.address(), &request).map_err(to_js_error)?;
        let approval =
            from_hex_capped(approval_hex, Transaction::MAX_ENCODED_BYTES).map_err(to_js_error)?;
        let signed = sign_approved(
            body,
            NetworkId(request.network),
            request.signing_mode,
            self.account.signing_key(),
            &approval,
        )
        .map_err(to_js_error)?;
        to_json(&signed)
    }

    /// The cost of the action `request_json` (an `ActionRequest`) asks for, in the state
    /// `context_json` (a `PreviewContext`) describes: an `ActionPreview` as JSON. Amounts are
    /// decimal strings.
    #[wasm_bindgen(js_name = previewAction)]
    pub fn preview_action(
        &self,
        request_json: &str,
        context_json: &str,
    ) -> Result<String, JsError> {
        let request = parse_json::<ActionRequest>(request_json)?;
        let context = parse_json::<PreviewContext>(context_json)?;
        let address = self.account.address();
        let body = tx_body(address, &request).map_err(to_js_error)?;
        let preview =
            preview_action(address, &body, request.signing_mode, &context).map_err(to_js_error)?;
        to_json(&preview)
    }
}

impl WalletKey {
    fn signed(&self, request_json: &str, guardian: Option<&WalletKey>) -> Result<String, JsError> {
        let request = parse_json::<ActionRequest>(request_json)?;
        let body = tx_body(self.account.address(), &request).map_err(to_js_error)?;
        let own_key = self.account.signing_key();
        let (owner_key, guardian_key) = match request.signing_mode {
            SigningMode::Owner => (Some(own_key), None),
            SigningMode::Both => (
                Some(own_key),
                guardian.map(|guardian| guardian.account.signing_key()),
            ),
            SigningMode::Guardian => (None, Some(own_key)),
        };
        let signed = sign_action(
            body,
            NetworkId(request.network),
            request.signing_mode,
            owner_key,
            guardian_key,
        )
        .map_err(to_js_error)?;
        to_json(&signed)
    }
}

/// Check a draft with the ledger constructors before building a transaction. Return the reason
/// a policy cannot be constructed, or `None` for a well-formed policy. Account and network checks
/// still belong to the node.
///
/// # Errors
///
/// Returns an error if `policy_json` cannot be read as a wallet policy.
#[wasm_bindgen(js_name = checkPolicy)]
pub fn check_policy(policy_json: &str) -> Result<Option<String>, JsError> {
    let proposal = parse_json::<PolicyView>(policy_json)?;
    Ok(policy_from_view(&proposal)
        .err()
        .map(|error| error.to_string()))
}

/// The transaction `raw_hex` encodes, as a `TransactionView` in JSON.
#[wasm_bindgen(js_name = decodeTransaction)]
pub fn decode_transaction_json(raw_hex: &str, network: u64) -> Result<String, JsError> {
    let raw = from_hex_capped(raw_hex, Transaction::MAX_ENCODED_BYTES).map_err(to_js_error)?;
    let view = view_transaction(&raw, NetworkId(network)).map_err(to_js_error)?;
    to_json(&view)
}

/// How many bytes a seed of the scheme named `scheme_name` has: what the browser draws for a
/// new account.
#[wasm_bindgen(js_name = seedLength)]
pub fn seed_length(scheme_name: &str) -> Result<usize, JsError> {
    Ok(scheme_named(scheme_name)?.seed_bytes())
}

/// The most gas one block may use (`ledger_core::BLOCK_GAS_LIMIT`): what the chain panel
/// measures a block's fill against, since the API does not report it.
#[wasm_bindgen(js_name = blockGasLimit)]
pub fn block_gas_limit() -> u64 {
    ledger_core::BLOCK_GAS_LIMIT.0
}

fn scheme_named(name: &str) -> Result<SignatureScheme, JsError> {
    SignatureScheme::ALL
        .into_iter()
        .find(|scheme| scheme.name() == name)
        .ok_or_else(|| JsError::new(&format!("no signature scheme is named {name}")))
}

fn parse_json<T: serde::de::DeserializeOwned>(json: &str) -> Result<T, JsError> {
    serde_json::from_str(json).map_err(|error| JsError::new(&error.to_string()))
}

fn to_json(value: &impl serde::Serialize) -> Result<String, JsError> {
    serde_json::to_string(value).map_err(|error| JsError::new(&error.to_string()))
}

fn to_js_error(error: impl std::error::Error) -> JsError {
    JsError::new(&error.to_string())
}
