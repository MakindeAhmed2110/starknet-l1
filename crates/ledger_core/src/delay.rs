//! One-byte durations for account triplets and watcher alerts (account design, part 1).

use crate::{Decode, DecodeError, Encode, Reader};

/// Wire tags increase with duration. A change of policy permits every delay.
///
/// As JSON, its name in snake case: `"two_hours"`, not its tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "snake_case")
)]
#[repr(u8)]
pub enum Delay {
    Zero = 0,
    TenMinutes = 1,
    ThirtyMinutes = 2,
    TwoHours = 3,
    SixHours = 4,
    OneDay = 5,
    TwoDays = 6,
    FourDays = 7,
    OneWeek = 8,
    TwoWeeks = 9,
    FourWeeks = 10,
    EightWeeks = 11,
}

impl Delay {
    /// The one-byte wire discriminant.
    pub const fn tag(self) -> u8 {
        self as u8
    }

    /// Duration in seconds. The current node uses [`crate::due`] for deadlines.
    pub const fn seconds(self) -> u64 {
        match self {
            Self::Zero => 0,
            Self::TenMinutes => 600,
            Self::ThirtyMinutes => 1_800,
            Self::TwoHours => 7_200,
            Self::SixHours => 21_600,
            Self::OneDay => 86_400,
            Self::TwoDays => 172_800,
            Self::FourDays => 345_600,
            Self::OneWeek => 604_800,
            Self::TwoWeeks => 1_209_600,
            Self::FourWeeks => 2_419_200,
            Self::EightWeeks => 4_838_400,
        }
    }

    /// A transfer's base delay is at most a week, before any watchtower raises it.
    pub fn is_transfer_delay(self) -> bool {
        self <= Self::OneWeek
    }

    /// In a configurable policy, zero clears an alert.
    /// A positive level ranges from two hours to two weeks inclusive.
    pub fn is_alert_level(self) -> bool {
        self == Self::Zero || (Self::TwoHours..=Self::TwoWeeks).contains(&self)
    }
}

impl Encode for Delay {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.push(self.tag());
    }
}

impl Decode for Delay {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match reader.read_u8()? {
            0 => Ok(Self::Zero),
            1 => Ok(Self::TenMinutes),
            2 => Ok(Self::ThirtyMinutes),
            3 => Ok(Self::TwoHours),
            4 => Ok(Self::SixHours),
            5 => Ok(Self::OneDay),
            6 => Ok(Self::TwoDays),
            7 => Ok(Self::FourDays),
            8 => Ok(Self::OneWeek),
            9 => Ok(Self::TwoWeeks),
            10 => Ok(Self::FourWeeks),
            11 => Ok(Self::EightWeeks),
            tag => Err(DecodeError::UnknownTag {
                type_name: "Delay",
                tag,
            }),
        }
    }
}

#[cfg(test)]
#[path = "delay_test.rs"]
mod delay_test;
