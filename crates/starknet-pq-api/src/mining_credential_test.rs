use super::*;

fn credentials(user_passwords: &[(&str, &str)]) -> MiningCredentials {
    MiningCredentials::new(
        user_passwords
            .iter()
            .map(|(user, password)| UserPassword::new(user, password).unwrap())
            .collect(),
    )
    .unwrap()
}

#[test]
fn a_credential_accepts_its_user_and_password_and_nothing_else() {
    let credentials = credentials(&[("pool", "s3cret")]);
    assert!(credentials.accept(b"pool:s3cret"));
    for presented in [
        &b""[..],
        b":",
        b"pool",
        b"pool:",
        b":s3cret",
        b"pool:s3cre",
        b"pool:s3cret ",
        b"pool:s3cretx",
        b"pool:S3cret",
        b"Pool:s3cret",
        b"pool s3cret",
        b"pools3cret",
        b"pool::s3cret",
        b"pool:s3cret\n",
        b"\xffpool:s3cret",
    ] {
        assert!(!credentials.accept(presented), "{presented:?}");
    }
}

#[test]
fn a_password_may_hold_a_colon_and_a_user_may_be_empty() {
    // Everything after the first colon is the password, as in HTTP basic authentication.
    let with_colons = credentials(&[("pool", "a:b:c")]);
    assert!(with_colons.accept(b"pool:a:b:c"));
    assert!(!with_colons.accept(b"pool:a"));
    let no_user = credentials(&[("", "s3cret")]);
    assert!(no_user.accept(b":s3cret"));
    assert!(!no_user.accept(b"s3cret"));
}

#[test]
fn any_of_several_credentials_is_accepted_and_no_mix_of_two() {
    let credentials = credentials(&[("pool", "first"), ("backup", "second")]);
    assert!(credentials.accept(b"pool:first"));
    assert!(credentials.accept(b"backup:second"));
    assert!(!credentials.accept(b"pool:second"));
    assert!(!credentials.accept(b"backup:first"));
}

#[test]
fn a_user_with_a_colon_an_empty_password_and_no_credential_are_refused() {
    assert_eq!(
        UserPassword::new("po:ol", "s3cret").err(),
        Some(CredentialError::UserHasColon)
    );
    assert_eq!(
        UserPassword::new("pool", "").err(),
        Some(CredentialError::EmptyPassword)
    );
    // The shortest of each that is taken.
    assert!(UserPassword::new("", "x").is_ok());
    assert_eq!(
        MiningCredentials::new(vec![]).err(),
        Some(CredentialError::NoCredential)
    );
}

#[test]
fn a_credential_holds_the_digest_of_the_user_and_password_and_not_the_password() {
    // SHA-256 of "pool:s3cret", from `printf 'pool:s3cret' | shasum -a 256`.
    let user_password = UserPassword::new("pool", "s3cret").unwrap();
    let hex: String = user_password
        .digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        hex,
        "f9ad98b8196e0bd5846fa979b01f80c9b7a067acf7fe9208f4ed35716c9a77d0"
    );
}

#[test]
fn a_user_and_a_password_too_long_to_present_are_no_credential() {
    // The longest: a user of one byte, the colon, and the rest the password.
    let longest_password = "p".repeat(MAX_USER_COLON_PASSWORD_BYTES - 2);
    let longest = UserPassword::new("u", &longest_password).unwrap();
    let credentials = MiningCredentials::new(vec![longest]).unwrap();
    assert!(credentials.accept(format!("u:{longest_password}").as_bytes()));
    // One byte more, in the password or in the user.
    assert_eq!(
        UserPassword::new("u", &format!("{longest_password}p")).err(),
        Some(CredentialError::TooLong)
    );
    assert_eq!(
        UserPassword::new("uu", &longest_password).err(),
        Some(CredentialError::TooLong)
    );
}
