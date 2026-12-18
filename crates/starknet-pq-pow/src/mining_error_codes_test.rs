use super::*;

#[test]
fn codes_are_bitcoin_cores_numbers() {
    // `rpc/protocol.h` of Bitcoin Core: pool software reads these numbers, so they never move.
    assert_eq!(
        [
            WRONG_PARAMS,
            TYPE_ERROR,
            INVALID_ADDRESS,
            UNKNOWN_BLOCK,
            NO_WORK,
            UNDECODABLE_PROOF
        ],
        [-1, -3, -5, -8, -10, -22]
    );
}
