//! The values a transaction is made of: their encodings, and the sums and rules on a list of
//! transfers.
//!
//! The spec of record is this crate's documented encoding (see the `encoding` module). No
//! external spec or reference vectors exist yet, so the expected bytes below are written out
//! by hand from that documentation, not produced by the code under test.

use crate::transaction::{
    AMOUNT_BYTES, MAX_RECIPIENTS, NONCE_BYTES, TRANSFER_BYTES, have_positive_amounts, total_amount,
};
use crate::{
    Address, Amount, DecodeError, Digest, Encode, Nonce, Transfer, Transfers, decode_exact,
};

fn digest(byte: u8) -> Digest {
    Digest([byte; 32])
}

fn transfers_of(amounts: &[u128]) -> Vec<Transfer> {
    amounts
        .iter()
        .map(|amount| Transfer {
            recipient: Address(digest(0x33)),
            amount: Amount(*amount),
        })
        .collect()
}

#[test]
fn test_a_transfer_is_its_recipient_then_its_amount_in_little_endian() {
    let transfer = Transfer {
        recipient: Address(digest(0x22)),
        amount: Amount(0x0102),
    };
    let mut expected = vec![0x22; 32];
    expected.extend([0x02, 0x01]);
    expected.extend([0; 14]);
    assert_eq!(transfer.encode(), expected);
    assert_eq!(expected.len(), TRANSFER_BYTES);
    assert_eq!(decode_exact::<Transfer>(&expected), Ok(transfer));
    // One byte short, and one byte too many.
    assert_eq!(
        decode_exact::<Transfer>(&expected[..TRANSFER_BYTES - 1]),
        Err(DecodeError::UnexpectedEnd {
            needed: 16,
            remaining: 15
        })
    );
    expected.push(0);
    assert_eq!(
        decode_exact::<Transfer>(&expected),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
}

#[test]
fn test_an_amount_and_a_nonce_are_little_endian_of_their_widths() {
    assert_eq!(Amount(1).encode().len(), AMOUNT_BYTES);
    assert_eq!(
        decode_exact::<Amount>(&Amount(u128::MAX).encode()),
        Ok(Amount(u128::MAX))
    );
    let mut nonce_bytes = vec![7];
    nonce_bytes.extend([0; 7]);
    assert_eq!(Nonce(7).encode(), nonce_bytes);
    assert_eq!(nonce_bytes.len(), NONCE_BYTES);
    assert_eq!(decode_exact::<Nonce>(&nonce_bytes), Ok(Nonce(7)));
}

#[test]
fn test_a_list_of_transfers_holds_at_most_the_cap() {
    assert_eq!(
        Transfers::new(transfers_of(&[1; MAX_RECIPIENTS])).map(|transfers| transfers.len()),
        Ok(MAX_RECIPIENTS)
    );
    assert!(Transfers::new(transfers_of(&[1; MAX_RECIPIENTS + 1])).is_err());
}

#[test]
fn test_total_amount_sums_a_list_of_transfers_and_reports_overflow() {
    assert_eq!(total_amount(&[]), Some(Amount(0)));
    assert_eq!(
        total_amount(&transfers_of(&[1, 2, 999])),
        Some(Amount(1_002))
    );
    assert_eq!(
        total_amount(&transfers_of(&[u128::MAX - 1, 1])),
        Some(Amount(u128::MAX))
    );
    assert_eq!(total_amount(&transfers_of(&[u128::MAX, 1])), None);
    assert_eq!(total_amount(&transfers_of(&[1, u128::MAX, 0])), None);
}

#[test]
fn test_an_amount_checked_add_gives_the_sum_up_to_the_largest_u128_and_none_past_it() {
    assert_eq!(
        Amount(u128::MAX - 1).checked_add(Amount(1)),
        Some(Amount(u128::MAX))
    );
    assert_eq!(Amount(u128::MAX).checked_add(Amount(1)), None);
}

#[test]
fn test_an_amount_checked_sub_gives_the_difference_down_to_zero_and_none_below_it() {
    assert_eq!(Amount(7).checked_sub(Amount(7)), Some(Amount(0)));
    assert_eq!(Amount(7).checked_sub(Amount(8)), None);
}

#[test]
fn test_amount_and_nonce_display_their_values() {
    assert_eq!(Amount(1_234).to_string(), "1234");
    assert_eq!(Nonce(42).to_string(), "42");
}

#[test]
fn test_newtypes_deref_to_their_inner_value() {
    assert_eq!(*Amount(9), 9);
    assert_eq!(*Nonce(3), 3);
    assert_eq!(*Address(digest(4)), digest(4));
}

#[test]
fn test_positive_amounts_rejects_a_zero_transfer() {
    assert!(have_positive_amounts(&[]));
    assert!(have_positive_amounts(&transfers_of(&[1, u128::MAX])));
    for with_a_zero in [&[0][..], &[0, 1], &[1, 0], &[1, 0, 1]] {
        assert!(
            !have_positive_amounts(&transfers_of(with_a_zero)),
            "{with_a_zero:?}"
        );
    }
}
