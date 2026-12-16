//! Network tip caps and the work available for delayed transfers per block.

use core::fmt;

use crate::encoding::Encode;
use crate::gas::MAX_DELAYED_TRANSFER_WEIGHT;
use crate::quantities::{GasAmount, GasPrice};

/// The caps on the priority fee per unit of gas of the two actions an account's thief could
/// burn its balance with (`docs/agents/ACCOUNT_TX_DESIGN.md`, 6.4). An action above its cap
/// is invalid; it is not lowered to the cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TipCaps {
    /// `MAX_CONFIG_CHANGE_TIP`: the most a config change names as its priority fee per unit
    /// of gas, in base units. Inclusive.
    pub max_config_change_tip: GasPrice,
    /// `MAX_ALERT_TIP`: the most an alert names as its priority fee per unit of gas, in base
    /// units. Inclusive.
    pub max_alert_tip: GasPrice,
}

/// The cap of a config change, then the cap of an alert, each a [`GasPrice`].
impl Encode for TipCaps {
    fn encode_to(&self, out: &mut Vec<u8>) {
        let Self {
            max_config_change_tip,
            max_alert_tip,
        } = self;
        max_config_change_tip.encode_to(out);
        max_alert_tip.encode_to(out);
    }
}

/// Why values are not a network's [`DelayParams`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelayParamsError {
    /// `block_release_gas_limit` is below [`MAX_DELAYED_TRANSFER_WEIGHT`]: a block could
    /// never examine the heaviest delayed transfer, which would then stay first in the queue
    /// for good.
    ReleaseGasLimitBelowHeaviestTransfer { block_release_gas_limit: GasAmount },
}

impl fmt::Display for DelayParamsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReleaseGasLimitBelowHeaviestTransfer {
                block_release_gas_limit,
            } => write!(
                formatter,
                "a block release gas limit of {block_release_gas_limit}: the heaviest delayed \
                 transfer weighs {MAX_DELAYED_TRANSFER_WEIGHT}"
            ),
        }
    }
}

impl std::error::Error for DelayParamsError {}

/// A network's parameters of delayed actions. Built only through [`Self::new`], which checks
/// their bounds, so a value of the type is one a network can run with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DelayParams {
    tip_caps: TipCaps,
    block_release_gas_limit: GasAmount,
}

impl DelayParams {
    /// Set both priority caps and the release budget.
    ///
    /// # Errors
    ///
    /// Every delayed transfer must fit in one block's release budget.
    pub const fn new(
        tip_caps: TipCaps,
        block_release_gas_limit: GasAmount,
    ) -> Result<Self, DelayParamsError> {
        if block_release_gas_limit.0 < MAX_DELAYED_TRANSFER_WEIGHT.0 {
            return Err(DelayParamsError::ReleaseGasLimitBelowHeaviestTransfer {
                block_release_gas_limit,
            });
        }
        Ok(Self {
            tip_caps,
            block_release_gas_limit,
        })
    }

    /// The caps on the priority fee per unit of gas of a config change and of an alert.
    pub const fn tip_caps(&self) -> TipCaps {
        self.tip_caps
    }

    /// `block_release_gas_limit`: the most weight of delayed transfers one block examines, in
    /// gas units. At least [`MAX_DELAYED_TRANSFER_WEIGHT`], so every transfer fits a block.
    pub const fn block_release_gas_limit(&self) -> GasAmount {
        self.block_release_gas_limit
    }
}

/// Both priority caps followed by the block release budget.
impl Encode for DelayParams {
    fn encode_to(&self, out: &mut Vec<u8>) {
        let Self {
            tip_caps,
            block_release_gas_limit,
        } = self;
        tip_caps.encode_to(out);
        block_release_gas_limit.encode_to(out);
    }
}

#[cfg(test)]
#[path = "delay_params_test.rs"]
mod delay_params_test;
