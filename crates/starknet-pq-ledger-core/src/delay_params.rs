//! The work available for delayed transfers per block.

use core::fmt;

use crate::encoding::Encode;
use crate::gas::MAX_DELAYED_TRANSFER_WEIGHT;
use crate::quantities::GasAmount;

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
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct DelayParams {
    block_release_gas_limit: GasAmount,
}

impl DelayParams {
    /// Set the release budget.
    ///
    /// # Errors
    ///
    /// Every delayed transfer must fit in one block's release budget.
    pub const fn new(block_release_gas_limit: GasAmount) -> Result<Self, DelayParamsError> {
        if block_release_gas_limit.0 < MAX_DELAYED_TRANSFER_WEIGHT.0 {
            return Err(DelayParamsError::ReleaseGasLimitBelowHeaviestTransfer {
                block_release_gas_limit,
            });
        }
        Ok(Self {
            block_release_gas_limit,
        })
    }

    /// `block_release_gas_limit`: the most weight of delayed transfers one block examines, in
    /// gas units. At least [`MAX_DELAYED_TRANSFER_WEIGHT`], so every transfer fits a block.
    pub const fn block_release_gas_limit(&self) -> GasAmount {
        self.block_release_gas_limit
    }
}

impl Encode for DelayParams {
    fn encode_to(&self, out: &mut Vec<u8>) {
        let Self {
            block_release_gas_limit,
        } = self;
        block_release_gas_limit.encode_to(out);
    }
}

#[cfg(test)]
#[path = "delay_params_test.rs"]
mod delay_params_test;
