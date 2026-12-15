//! What a network sets for delayed actions (P2P design item 30, and
//! `docs/agents/ACCOUNT_TX_DESIGN.md`, part 1): the bounds on the delays an account may set, the `ALERT_DELAY` table, the
//! whitelist of watchtowers, the caps on the tip of a config change and of an alert, and the
//! weight of delayed transfers one block examines.
//!
//! They are rules of the network: every node runs with the same ones, and a node with others
//! judges the same block differently.

use core::fmt;

use crate::alert_delays::AlertDelays;
use crate::delay_bounds::DelayBounds;
use crate::encoding::Encode;
use crate::gas::MAX_DELAYED_TRANSFER_WEIGHT;
use crate::quantities::{GasAmount, GasPrice};
use crate::watchtower_whitelist::WatchtowerWhitelist;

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
    delay_bounds: DelayBounds,
    alert_delays: AlertDelays,
    watchtower_whitelist: WatchtowerWhitelist,
    tip_caps: TipCaps,
    block_release_gas_limit: GasAmount,
}

impl DelayParams {
    /// The parameters of a network whose accounts may set delays within `delay_bounds`,
    /// whose alert levels delay by `alert_delays`, whose watchtowers are those of
    /// `watchtower_whitelist`, whose config changes and alerts tip at most `tip_caps`, and
    /// whose blocks examine delayed transfers of at most `block_release_gas_limit` in weight
    /// ([`delayed_transfer_weight`](crate::delayed_transfer_weight)).
    ///
    /// # Errors
    ///
    /// [`DelayParamsError::ReleaseGasLimitBelowHeaviestTransfer`] when
    /// `block_release_gas_limit` is below [`MAX_DELAYED_TRANSFER_WEIGHT`]. The types of
    /// `delay_bounds`, `alert_delays` and `watchtower_whitelist` have checked theirs, and the
    /// caps have no bound. The alert steps are not bound by the longest transfer delay of
    /// `delay_bounds`: the longest step caps how long an alert holds a transfer, and may be
    /// longer than any delay an account sets.
    pub const fn new(
        delay_bounds: DelayBounds,
        alert_delays: AlertDelays,
        watchtower_whitelist: WatchtowerWhitelist,
        tip_caps: TipCaps,
        block_release_gas_limit: GasAmount,
    ) -> Result<Self, DelayParamsError> {
        if block_release_gas_limit.0 < MAX_DELAYED_TRANSFER_WEIGHT.0 {
            return Err(DelayParamsError::ReleaseGasLimitBelowHeaviestTransfer {
                block_release_gas_limit,
            });
        }
        Ok(Self {
            delay_bounds,
            alert_delays,
            watchtower_whitelist,
            tip_caps,
            block_release_gas_limit,
        })
    }

    /// The bounds on the three delays of a definition, which a definition is held to where it
    /// enters the state ([`DelayBounds::check_definition`]), and the time grid.
    pub const fn delay_bounds(&self) -> &DelayBounds {
        &self.delay_bounds
    }

    /// The delay of each alert level.
    pub const fn alert_delays(&self) -> &AlertDelays {
        &self.alert_delays
    }

    /// The addresses that may raise an alert, and that a config may name as a watchtower.
    pub const fn watchtower_whitelist(&self) -> &WatchtowerWhitelist {
        &self.watchtower_whitelist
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

/// Every parameter, in this order: the delay bounds, the alert steps, the whitelisted
/// watchtowers, the tip caps and the release gas limit of a block, a [`GasAmount`]. Two networks'
/// parameters are equal exactly when these bytes are, which is what a node binds its stored
/// chain to. No message and no stored row carries them, so they have no decoding.
impl Encode for DelayParams {
    fn encode_to(&self, out: &mut Vec<u8>) {
        let Self {
            delay_bounds,
            alert_delays,
            watchtower_whitelist,
            tip_caps,
            block_release_gas_limit,
        } = self;
        delay_bounds.encode_to(out);
        alert_delays.encode_to(out);
        watchtower_whitelist.encode_to(out);
        tip_caps.encode_to(out);
        block_release_gas_limit.encode_to(out);
    }
}

#[cfg(test)]
#[path = "delay_params_test.rs"]
mod delay_params_test;
