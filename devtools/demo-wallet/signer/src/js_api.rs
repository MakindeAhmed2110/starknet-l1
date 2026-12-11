//! What JavaScript calls: a key type, and free functions that take and return JSON strings.
//! Each is a thin wrapper over the crate's Rust functions, which the native tests cover.

use ledger_core::transaction::MAX_RECIPIENTS;
use ledger_core::{Address, MAX_DELAY_BOUND_SECONDS, SignatureScheme, Transaction};
use wasm_bindgen::prelude::*;

use crate::decimal_amount::parse_amount;
use crate::funded_account::FundedDelays;
use crate::hex_bytes::{from_hex_capped, parse_address, to_hex};
use crate::transaction_view::view_transaction;
use crate::transfer::{TransferRequest, preview_transfer, sign_transfer, transfer_body};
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
    /// Funded account `index` of the devnet with network id `network`, under the signature
    /// scheme its standard names `scheme_name` (for example `SLH-BLAKE2s-128s`), whose blocks
    /// come every `block_interval_secs` seconds and whose transfer delays run from
    /// `min_transfer_delay_secs` to `max_transfer_delay_secs`: its key, and the declaration
    /// whose address the devnet's genesis state funds. One of odd index has a guardian, and
    /// signs nothing here.
    ///
    /// # Errors
    ///
    /// An unknown scheme, a shortest transfer delay above the longest, or a longest above
    /// 365 days, which no network allows.
    pub fn funded(
        network: u64,
        index: u32,
        scheme_name: &str,
        block_interval_secs: u64,
        min_transfer_delay_secs: u64,
        max_transfer_delay_secs: u64,
    ) -> Result<WalletKey, JsError> {
        let scheme = scheme_named(scheme_name)?;
        if min_transfer_delay_secs > max_transfer_delay_secs {
            return Err(JsError::new(&format!(
                "a shortest transfer delay of {min_transfer_delay_secs} s is above the longest, \
                 {max_transfer_delay_secs} s"
            )));
        }
        if max_transfer_delay_secs > MAX_DELAY_BOUND_SECONDS {
            return Err(JsError::new(&format!(
                "a longest transfer delay of {max_transfer_delay_secs} s is above \
                 {MAX_DELAY_BOUND_SECONDS} s, the longest any network allows"
            )));
        }
        let delays = FundedDelays {
            block_interval_secs,
            min_transfer_delay_secs,
            max_transfer_delay_secs,
        };
        Ok(Self {
            account: WalletAccount::funded(network, u64::from(index), scheme, delays),
        })
    }

    /// The account of the key that `seed_hex` (`0x` and the scheme's seed length in hex, drawn
    /// at random by the browser) gives under the scheme named `scheme_name`: an account made
    /// in the wallet, a single-key account under the wallet's fixed salt.
    #[wasm_bindgen(js_name = fromSeed)]
    pub fn from_seed(scheme_name: &str, seed_hex: &str) -> Result<WalletKey, JsError> {
        let scheme = scheme_named(scheme_name)?;
        let account = WalletAccount::from_seed_hex(scheme, seed_hex).map_err(to_js_error)?;
        Ok(Self { account })
    }

    /// The account's address, `0x` and 64 hex digits: the address of its declaration, not of
    /// its key.
    #[wasm_bindgen(getter)]
    pub fn address(&self) -> String {
        to_hex(self.account.address().as_bytes())
    }

    /// The account's guardian, `0x` hex, which co-signs its transfers; `undefined` for none.
    #[wasm_bindgen(getter)]
    pub fn guardian(&self) -> Option<String> {
        self.account
            .guardian()
            .map(|guardian| to_hex(guardian.as_bytes()))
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

    /// The payment `request_json` (a `TransferRequest`) asks for, from this key's account,
    /// signed: a `SignedTransfer` as JSON.
    #[wasm_bindgen(js_name = signTransfer)]
    pub fn sign_transfer(&self, request_json: &str) -> Result<String, JsError> {
        let request = parse_request(request_json)?;
        let body = transfer_body(self.account.declaration(), &request).map_err(to_js_error)?;
        let signed = sign_transfer(self.account.signing_key(), body).map_err(to_js_error)?;
        to_json(&signed)
    }

    /// The cost of the payment `request_json` asks for from this key's account, holding
    /// `balance`, in a block at `base_price`, where the recipients in `new_recipients_json` (a
    /// JSON list of addresses) have no account record yet: a `TransferPreview` as JSON.
    /// Amounts are decimal strings.
    #[wasm_bindgen(js_name = previewTransfer)]
    pub fn preview_transfer(
        &self,
        request_json: &str,
        new_recipients_json: &str,
        base_price: &str,
        balance: &str,
    ) -> Result<String, JsError> {
        let request = parse_request(request_json)?;
        let new_recipients = parse_addresses(new_recipients_json)?;
        let base_price = parse_amount(base_price).map_err(to_js_error)?;
        let balance = parse_amount(balance).map_err(to_js_error)?;
        let declaration = self.account.declaration();
        let body = transfer_body(declaration, &request).map_err(to_js_error)?;
        let preview = preview_transfer(
            &declaration.definition,
            &body,
            &new_recipients,
            base_price,
            balance,
        )
        .map_err(to_js_error)?;
        to_json(&preview)
    }
}

/// The transaction `raw_hex` encodes, as a `TransactionView` in JSON.
#[wasm_bindgen(js_name = decodeTransaction)]
pub fn decode_transaction_json(raw_hex: &str) -> Result<String, JsError> {
    let raw = from_hex_capped(raw_hex, Transaction::MAX_ENCODED_BYTES).map_err(to_js_error)?;
    let view = view_transaction(&raw).map_err(to_js_error)?;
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
    ledger_core::BLOCK_GAS_LIMIT
}

fn scheme_named(name: &str) -> Result<SignatureScheme, JsError> {
    SignatureScheme::ALL
        .into_iter()
        .find(|scheme| scheme.name() == name)
        .ok_or_else(|| JsError::new(&format!("no signature scheme is named {name}")))
}

fn parse_request(request_json: &str) -> Result<TransferRequest, JsError> {
    serde_json::from_str(request_json).map_err(|error| JsError::new(&error.to_string()))
}

/// The addresses of a JSON list of `0x` hex strings. A payment names at most 16 recipients, so
/// a longer list is refused before any address is parsed.
fn parse_addresses(addresses_json: &str) -> Result<Vec<Address>, JsError> {
    let addresses: Vec<String> =
        serde_json::from_str(addresses_json).map_err(|error| JsError::new(&error.to_string()))?;
    if addresses.len() > MAX_RECIPIENTS {
        return Err(JsError::new(&format!(
            "{} new recipients, above the {MAX_RECIPIENTS} a transaction pays",
            addresses.len()
        )));
    }
    addresses
        .iter()
        .map(|address| parse_address(address).map_err(to_js_error))
        .collect()
}

fn to_json(value: &impl serde::Serialize) -> Result<String, JsError> {
    serde_json::to_string(value).map_err(|error| JsError::new(&error.to_string()))
}

fn to_js_error(error: impl std::error::Error) -> JsError {
    JsError::new(&error.to_string())
}
