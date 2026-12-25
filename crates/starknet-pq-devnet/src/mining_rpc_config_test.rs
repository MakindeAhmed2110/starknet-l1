use std::error::Error;

use tempfile::TempDir;

use super::*;

/// `pool` with the password `s3cret`, as Bitcoin Core's `rpcauth.py` computes it (the
/// vector of `starknet-pq-api`'s own tests).
const POOL_SALTED: &str = "pool:9c8e1a2b3c4d5e6f708192a3b4c5d6e7$\
     484b71c564e202b3cd6f382cb98c289b9163499a47c5d198a00ec34f5cfa4487";

fn listen() -> SocketAddr {
    "127.0.0.1:9332".parse().unwrap()
}

fn flags() -> MiningFlags {
    MiningFlags {
        listen: Some(listen()),
        ..MiningFlags::default()
    }
}

/// Whether `auth` serves a caller that presents `user_colon_password`.
fn accepts(auth: &MiningAuth, user_colon_password: &[u8]) -> bool {
    match auth {
        MiningAuth::Off => panic!("authentication is off"),
        MiningAuth::Required(credentials) => credentials.accept(user_colon_password),
    }
}

#[test]
fn a_node_with_a_data_directory_serves_the_mining_calls_on_localhost_with_no_flag() {
    // In memory there is nowhere for the cookie file: no port unless a flag says how.
    assert_eq!(MiningFlags::default().into_config(None), Ok(None));
    let config = MiningFlags::default()
        .into_config(Some(Path::new("/var/lib/spq")))
        .unwrap()
        .unwrap();
    assert_eq!(config.listen, DEFAULT_MINING_LISTEN);
    assert_eq!(config.listen, "127.0.0.1:9550".parse().unwrap());
    assert!(config.listen.ip().is_loopback());
    // Behind the cookie file the data directory holds.
    assert!(config.auth);
    assert_eq!(config.user_password, None);
    assert!(config.salted_hashes.is_empty());
    assert_eq!(config.cookie_file, None);
    assert_eq!(config.target_name, TargetName::default());
}

#[test]
fn every_other_mining_flag_applies_to_the_default_port() {
    let flags_alone = [
        MiningFlags {
            user: Some("pool".to_string()),
            password: Some(MiningPassword::new("s3cret")),
            ..MiningFlags::default()
        },
        MiningFlags {
            salted_hashes: vec![POOL_SALTED.to_string()],
            ..MiningFlags::default()
        },
        MiningFlags {
            cookie_file: Some(PathBuf::from("/tmp/cookie")),
            ..MiningFlags::default()
        },
        MiningFlags {
            no_auth: true,
            ..MiningFlags::default()
        },
        MiningFlags {
            target_name: Some("_target".to_string()),
            salted_hashes: vec![POOL_SALTED.to_string()],
            ..MiningFlags::default()
        },
    ];
    for flags in flags_alone {
        // Without a data directory too: each flag says how the port is called.
        let config = flags.into_config(None).unwrap().unwrap();
        assert_eq!(config.listen, DEFAULT_MINING_LISTEN, "{config:?}");
    }
    // A password alone is still no credential.
    assert_eq!(
        MiningFlags {
            password: Some(MiningPassword::new("s3cret")),
            ..MiningFlags::default()
        }
        .into_config(Some(Path::new("/var/lib/spq"))),
        Err(MiningFlagsError::PasswordWithoutUser)
    );
    // The target's name alone, in memory, leaves no credential and no place for a cookie.
    assert_eq!(
        MiningFlags {
            target_name: Some("_target".to_string()),
            ..MiningFlags::default()
        }
        .into_config(None),
        Err(MiningFlagsError::NoCredential)
    );
}

#[test]
fn the_flags_of_a_port_are_its_configuration() {
    let config = MiningFlags {
        user: Some("pool".to_string()),
        password: Some(MiningPassword::new("s3cret")),
        salted_hashes: vec![POOL_SALTED.to_string()],
        cookie_file: Some(PathBuf::from("/run/spq/cookie")),
        ..flags()
    }
    .into_config(None);
    assert_eq!(
        config,
        Ok(Some(MiningRpcConfig {
            listen: listen(),
            auth: true,
            user_password: Some(("pool".to_string(), MiningPassword::new("s3cret"))),
            salted_hashes: vec![POOL_SALTED.to_string()],
            cookie_file: Some(PathBuf::from("/run/spq/cookie")),
            target_name: TargetName::default(),
        }))
    );
    // Neither the password nor a salted hash is formatted.
    assert_eq!(
        format!("{:?}", config.unwrap().unwrap()),
        "MiningRpcConfig { listen: 127.0.0.1:9332, auth: true, user: Some(\"pool\"), \
         num_salted_hashes: 1, cookie_file: Some(\"/run/spq/cookie\"), target_name: Target }"
    );
    assert_eq!(format!("{:?}", MiningPassword::new("s3cret")), "<password>");

    let without_auth = MiningFlags {
        no_auth: true,
        ..flags()
    };
    assert_eq!(
        without_auth.into_config(None),
        Ok(Some(MiningRpcConfig {
            listen: listen(),
            auth: false,
            user_password: None,
            salted_hashes: vec![],
            cookie_file: None,
            target_name: TargetName::default(),
        }))
    );
}

#[test]
fn the_target_name_is_one_of_the_two_and_target_when_none_is_given() {
    let target_name_of = |value: Option<&str>| {
        MiningFlags {
            no_auth: true,
            target_name: value.map(str::to_string),
            ..flags()
        }
        .into_config(None)
        .map(|config| {
            config
                .expect("a listen address makes a configuration")
                .target_name
        })
    };
    assert_eq!(target_name_of(None), Ok(TargetName::Target));
    assert_eq!(target_name_of(Some("target")), Ok(TargetName::Target));
    assert_eq!(
        target_name_of(Some("_target")),
        Ok(TargetName::UnderscoreTarget)
    );
    for other in ["", "Target", "_TARGET", "bits"] {
        let refused = target_name_of(Some(other));
        assert_eq!(
            refused,
            Err(MiningFlagsError::NotATargetName {
                value: other.to_string()
            })
        );
    }
    assert_eq!(
        MiningFlagsError::NotATargetName {
            value: "bits".to_string()
        }
        .to_string(),
        "`--mining-target-name` takes `target` or `_target`, not `bits`"
    );
}

#[test]
fn flags_that_do_not_go_together_are_refused() {
    let user_alone = MiningFlags {
        user: Some("pool".to_string()),
        ..flags()
    };
    assert_eq!(
        user_alone.into_config(Some(Path::new("/var/lib/spq"))),
        Err(MiningFlagsError::UserWithoutPassword)
    );
    let password_alone = MiningFlags {
        password: Some(MiningPassword::new("s3cret")),
        ..flags()
    };
    assert_eq!(
        password_alone.into_config(Some(Path::new("/var/lib/spq"))),
        Err(MiningFlagsError::PasswordWithoutUser)
    );
    for with_no_auth in [
        MiningFlags {
            user: Some("pool".to_string()),
            password: Some(MiningPassword::new("s3cret")),
            ..flags()
        },
        MiningFlags {
            salted_hashes: vec![POOL_SALTED.to_string()],
            ..flags()
        },
        MiningFlags {
            cookie_file: Some(PathBuf::from("/run/spq/cookie")),
            ..flags()
        },
    ] {
        let with_no_auth = MiningFlags {
            no_auth: true,
            ..with_no_auth
        };
        assert_eq!(
            with_no_auth.into_config(Some(Path::new("/var/lib/spq"))),
            Err(MiningFlagsError::NoAuthWithCredential)
        );
    }
}

#[test]
fn a_credential_that_is_none_is_refused_where_it_is_given() {
    let user_with_colon = MiningFlags {
        user: Some("po:ol".to_string()),
        password: Some(MiningPassword::new("s3cret")),
        ..flags()
    };
    assert_eq!(
        user_with_colon.into_config(Some(Path::new("/var/lib/spq"))),
        Err(MiningFlagsError::Credential(CredentialError::UserHasColon))
    );
    let empty_password = MiningFlags {
        user: Some("pool".to_string()),
        password: Some(MiningPassword::new("")),
        ..flags()
    };
    assert_eq!(
        empty_password.into_config(Some(Path::new("/var/lib/spq"))),
        Err(MiningFlagsError::Credential(CredentialError::EmptyPassword))
    );
    let malformed = MiningFlags {
        salted_hashes: vec![POOL_SALTED.to_string(), "pool:nothing".to_string()],
        ..flags()
    };
    assert_eq!(
        malformed.into_config(Some(Path::new("/var/lib/spq"))),
        Err(MiningFlagsError::Credential(
            CredentialError::MalformedSaltedHash
        ))
    );
}

#[test]
fn authentication_needs_a_credential_or_a_place_for_the_cookie() {
    assert_eq!(
        flags().into_config(None),
        Err(MiningFlagsError::NoCredential)
    );
    // A data directory is a place for it.
    let config = flags()
        .into_config(Some(Path::new("/var/lib/spq")))
        .unwrap()
        .unwrap();
    assert!(config.auth);
    assert_eq!(config.cookie_file, None);
    // And without one the start refuses what the flags would have.
    let error = config.start_auth(None).err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    // It says what to give, as the command line would.
    assert_eq!(
        error.to_string(),
        MiningFlagsError::NoCredential.to_string()
    );
}

#[test]
fn without_another_credential_the_cookie_is_written_in_the_data_directory() {
    let data_dir = TempDir::new().unwrap();
    let config = flags()
        .into_config(Some(Path::new("/var/lib/spq")))
        .unwrap()
        .unwrap();
    let (auth, cookie_file) = config.start_auth(Some(data_dir.path())).unwrap();
    let cookie_file = cookie_file.unwrap();
    assert_eq!(cookie_file.path(), data_dir.path().join(".cookie"));
    let line = std::fs::read(cookie_file.path()).unwrap();
    assert!(line.starts_with(b"__cookie__:"));
    assert!(accepts(&auth, &line));
    assert!(!accepts(&auth, b"__cookie__:"));
    assert!(!accepts(&auth, b"pool:s3cret"));
}

#[test]
fn a_configured_credential_is_accepted_and_writes_no_cookie() {
    let data_dir = TempDir::new().unwrap();
    let config = MiningFlags {
        user: Some("operator".to_string()),
        password: Some(MiningPassword::new("hunter2")),
        salted_hashes: vec![POOL_SALTED.to_string()],
        ..flags()
    }
    .into_config(Some(Path::new("/var/lib/spq")))
    .unwrap()
    .unwrap();
    let (auth, cookie_file) = config.start_auth(Some(data_dir.path())).unwrap();
    assert!(cookie_file.is_none());
    assert!(!data_dir.path().join(".cookie").exists());
    assert!(accepts(&auth, b"operator:hunter2"));
    assert!(accepts(&auth, b"pool:s3cret"));
    assert!(!accepts(&auth, b"operator:s3cret"));
    assert!(!accepts(&auth, b"pool:hunter2"));
}

#[test]
fn a_cookie_path_writes_the_cookie_there_beside_the_other_credentials() {
    let data_dir = TempDir::new().unwrap();
    let cookie_path = data_dir.path().join("mining.cookie");
    let config = MiningFlags {
        salted_hashes: vec![POOL_SALTED.to_string()],
        cookie_file: Some(cookie_path.clone()),
        ..flags()
    }
    .into_config(None)
    .unwrap()
    .unwrap();
    let (auth, cookie_file) = config.start_auth(None).unwrap();
    assert_eq!(cookie_file.as_ref().unwrap().path(), cookie_path);
    let line = std::fs::read(&cookie_path).unwrap();
    assert!(accepts(&auth, &line));
    assert!(accepts(&auth, b"pool:s3cret"));
    // The file goes with the handle.
    drop(cookie_file);
    assert!(!cookie_path.exists());
}

#[test]
fn a_cookie_that_cannot_be_written_fails_the_start() {
    let data_dir = TempDir::new().unwrap();
    let config = flags()
        .into_config(Some(Path::new("/var/lib/spq")))
        .unwrap()
        .unwrap();
    let missing = data_dir.path().join("missing");
    assert_eq!(
        config
            .start_auth(Some(&missing))
            .err()
            .map(|error| error.kind()),
        Some(io::ErrorKind::NotFound)
    );
}

#[test]
fn authentication_that_is_off_asks_for_nothing_and_writes_nothing() {
    let data_dir = TempDir::new().unwrap();
    let config = MiningFlags {
        no_auth: true,
        ..flags()
    }
    .into_config(Some(Path::new("/var/lib/spq")))
    .unwrap()
    .unwrap();
    let (auth, cookie_file) = config.start_auth(Some(data_dir.path())).unwrap();
    assert!(matches!(auth, MiningAuth::Off));
    assert!(cookie_file.is_none());
    assert!(!data_dir.path().join(".cookie").exists());
}

#[test]
fn a_port_without_authentication_that_holds_a_credential_does_not_start() {
    let off = MiningRpcConfig {
        listen: listen(),
        auth: false,
        user_password: None,
        salted_hashes: vec![],
        cookie_file: None,
        target_name: TargetName::default(),
    };
    for with_credential in [
        MiningRpcConfig {
            user_password: Some(("pool".to_string(), MiningPassword::new("s3cret"))),
            ..off.clone()
        },
        MiningRpcConfig {
            salted_hashes: vec![POOL_SALTED.to_string()],
            ..off.clone()
        },
        MiningRpcConfig {
            cookie_file: Some(PathBuf::from("/run/spq/cookie")),
            ..off.clone()
        },
    ] {
        assert_eq!(
            with_credential
                .start_auth(None)
                .err()
                .map(|error| error.kind()),
            Some(io::ErrorKind::InvalidInput)
        );
    }
}

#[test]
fn one_credential_of_either_kind_is_enough_and_keeps_the_cookie_unwritten() {
    for one_credential in [
        MiningFlags {
            user: Some("pool".to_string()),
            password: Some(MiningPassword::new("s3cret")),
            ..flags()
        },
        MiningFlags {
            salted_hashes: vec![POOL_SALTED.to_string()],
            ..flags()
        },
    ] {
        let data_dir = TempDir::new().unwrap();
        // No data directory is needed for it.
        let config = one_credential.into_config(None).unwrap().unwrap();
        let (auth, cookie_file) = config.start_auth(Some(data_dir.path())).unwrap();
        assert!(cookie_file.is_none());
        assert!(!data_dir.path().join(".cookie").exists());
        assert!(accepts(&auth, b"pool:s3cret"));
        assert!(!accepts(&auth, b"pool:other"));
    }
}

#[test]
fn a_cookie_path_alone_is_a_credential_without_a_data_directory() {
    let dir = TempDir::new().unwrap();
    let cookie_path = dir.path().join("mining.cookie");
    let config = MiningFlags {
        cookie_file: Some(cookie_path.clone()),
        ..flags()
    }
    .into_config(None)
    .unwrap()
    .unwrap();
    let (auth, cookie_file) = config.start_auth(None).unwrap();
    assert_eq!(cookie_file.as_ref().unwrap().path(), cookie_path);
    assert!(accepts(&auth, &std::fs::read(&cookie_path).unwrap()));
    assert!(!accepts(&auth, b"__cookie__:"));
}

#[test]
fn a_refusal_of_a_credential_has_the_credential_error_as_its_source() {
    let refusal = MiningFlagsError::Credential(CredentialError::EmptyPassword);
    assert_eq!(
        refusal.source().map(ToString::to_string),
        Some(CredentialError::EmptyPassword.to_string())
    );
    assert!(MiningFlagsError::NoCredential.source().is_none());
}

#[test]
fn a_credential_that_is_none_is_refused_at_the_start_too() {
    let on = MiningRpcConfig {
        listen: listen(),
        auth: true,
        user_password: None,
        salted_hashes: vec![],
        cookie_file: None,
        target_name: TargetName::default(),
    };
    let data_dir = TempDir::new().unwrap();
    for not_a_credential in [
        MiningRpcConfig {
            user_password: Some(("po:ol".to_string(), MiningPassword::new("s3cret"))),
            ..on.clone()
        },
        MiningRpcConfig {
            user_password: Some(("pool".to_string(), MiningPassword::new(""))),
            ..on.clone()
        },
        MiningRpcConfig {
            salted_hashes: vec![POOL_SALTED.to_string(), "pool:nothing".to_string()],
            ..on.clone()
        },
    ] {
        assert_eq!(
            not_a_credential
                .start_auth(Some(data_dir.path()))
                .err()
                .map(|error| error.kind()),
            Some(io::ErrorKind::InvalidInput)
        );
        // Nothing was written before the refusal.
        assert!(!data_dir.path().join(".cookie").exists());
    }
}
