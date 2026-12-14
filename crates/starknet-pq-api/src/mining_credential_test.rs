use super::*;

fn credentials(user_passwords: &[(&str, &str)]) -> MiningCredentials {
    MiningCredentials::new(
        user_passwords
            .iter()
            .map(|(user, password)| UserPassword::new(user, password).unwrap())
            .collect(),
        vec![],
    )
    .unwrap()
}

/// `pool` with the password `s3cret` under the salt below, as Bitcoin Core's `rpcauth.py`
/// computes it. From Python's standard library:
/// `hmac.new(salt.encode(), b"s3cret", "SHA256").hexdigest()`.
const POOL_SALTED: &str = "pool:9c8e1a2b3c4d5e6f708192a3b4c5d6e7$\
     484b71c564e202b3cd6f382cb98c289b9163499a47c5d198a00ec34f5cfa4487";
/// `backup` with the password `x` under a salt of zeros, from the same computation.
const BACKUP_SALTED: &str = "backup:00000000000000000000000000000000$\
     0099d0706394a4f627c9ce713d31e823b1bb8f8d86d634a556e567c000910453";

fn salted(entries: &[&str]) -> MiningCredentials {
    MiningCredentials::new(
        vec![],
        entries
            .iter()
            .map(|entry| SaltedHash::parse(entry).unwrap())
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
        MiningCredentials::new(vec![], vec![]).err(),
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
    let credentials = MiningCredentials::new(vec![longest], vec![]).unwrap();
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

#[test]
fn a_salted_hash_accepts_its_user_with_the_password_it_was_made_of_and_nothing_else() {
    let credentials = salted(&[POOL_SALTED]);
    assert!(credentials.accept(b"pool:s3cret"));
    for presented in [
        &b""[..],
        b":",
        b"pool",
        b"pool:",
        b":s3cret",
        b"pool:s3cre",
        b"pool:s3cretx",
        b"pool:S3cret",
        b"Pool:s3cret",
        b"pools3cret",
        b"pool::s3cret",
        // The hash itself is not the password.
        b"pool:484b71c564e202b3cd6f382cb98c289b9163499a47c5d198a00ec34f5cfa4487",
    ] {
        assert!(!credentials.accept(presented), "{presented:?}");
    }
}

#[test]
fn a_salted_hash_without_a_colon_presented_is_refused_even_for_an_empty_password() {
    // HMAC-SHA256 of the empty password under the salt "aa", from Python's standard
    // library: `hmac.new(b"aa", b"", "SHA256").hexdigest()`.
    let entry = "pool:aa$ae31fb7c360b75d7bb9eacb67bdb5fe43e5534cdc5b8fe4ee9297916291bae0f";
    let credentials = salted(&[entry]);
    assert!(credentials.accept(b"pool:"));
    assert!(!credentials.accept(b"pool"));
}

#[test]
fn salted_hashes_and_passwords_are_accepted_side_by_side() {
    let credentials = MiningCredentials::new(
        vec![UserPassword::new("plain", "first").unwrap()],
        vec![
            SaltedHash::parse(POOL_SALTED).unwrap(),
            SaltedHash::parse(BACKUP_SALTED).unwrap(),
        ],
    )
    .unwrap();
    assert!(credentials.accept(b"plain:first"));
    assert!(credentials.accept(b"pool:s3cret"));
    assert!(credentials.accept(b"backup:x"));
    // No user with another's password.
    assert!(!credentials.accept(b"pool:x"));
    assert!(!credentials.accept(b"backup:s3cret"));
    assert!(!credentials.accept(b"plain:s3cret"));
    assert!(!credentials.accept(b"pool:first"));
}

#[test]
fn an_entry_that_is_not_a_user_a_salt_and_a_hash_is_refused() {
    let hash = "484b71c564e202b3cd6f382cb98c289b9163499a47c5d198a00ec34f5cfa4487";
    // The shortest salt, and an empty user, are taken.
    assert!(SaltedHash::parse(&format!("pool:a${hash}")).is_ok());
    assert!(SaltedHash::parse(&format!(":a${hash}")).is_ok());
    for entry in [
        String::new(),
        "pool".to_string(),
        format!("pool${hash}"),
        format!("pool:salt{hash}"),
        // An empty salt.
        format!("pool:${hash}"),
        // A second colon, as a user with one would give.
        format!("po:ol:salt${hash}"),
        // A hash one digit short, one long, in capitals, and with a digit that is none.
        format!("pool:salt${}", &hash[1..]),
        format!("pool:salt${hash}0"),
        format!("pool:salt${}", hash.to_uppercase()),
        format!("pool:salt${}g", &hash[1..]),
        // A second separator puts the rest in the hash.
        format!("pool:salt$x${hash}"),
    ] {
        assert_eq!(
            SaltedHash::parse(&entry).err(),
            Some(CredentialError::MalformedSaltedHash),
            "{entry:?}"
        );
    }
}

#[test]
fn a_salted_hash_of_a_user_too_long_to_present_is_no_credential() {
    let salt_and_hash = POOL_SALTED.split_once(':').unwrap().1;
    // The longest user: with its colon and an empty password it is the most a header holds.
    let longest_user = "u".repeat(MAX_USER_COLON_PASSWORD_BYTES - 1);
    assert!(SaltedHash::parse(&format!("{longest_user}:{salt_and_hash}")).is_ok());
    assert_eq!(
        SaltedHash::parse(&format!("{longest_user}u:{salt_and_hash}")).err(),
        Some(CredentialError::TooLong)
    );
}
