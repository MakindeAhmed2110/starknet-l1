use std::io::Write as _;

use super::*;

/// `pool:s3cret` in base64.
const POOL_AUTHORIZATION: &str = "Basic cG9vbDpzM2NyZXQ=";
const REWARD_ADDRESS_HEX: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

fn os_args(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

/// Parses `miner --mining-rpc … --reward-address …` followed by `more_flags`.
fn parse_with(more_flags: &[&str]) -> Result<RpcMinerConfig, RpcMinerCliError> {
    let mut args = vec![
        "miner",
        "--mining-rpc",
        "http://127.0.0.1:8332",
        "--reward-address",
        REWARD_ADDRESS_HEX,
    ];
    args.extend_from_slice(more_flags);
    parse_rpc_miner_config(&os_args(&args))
}

fn reward_address() -> Address {
    let mut address_bytes = [0u8; 32];
    for (index, address_byte) in address_bytes.iter_mut().enumerate() {
        *address_byte = u8::try_from(index % 16).unwrap() * 0x11;
    }
    Address::from(address_bytes)
}

fn authorization(credentials: &AuxRpcCredentials) -> String {
    credentials.header_value().to_str().unwrap().to_owned()
}

fn cookie_file_with(contents: &[u8]) -> tempfile::NamedTempFile {
    let mut cookie_file = tempfile::NamedTempFile::new().unwrap();
    cookie_file.write_all(contents).unwrap();
    cookie_file
}

fn credentials_in_file(contents: &[u8]) -> Result<String, CookieFileError> {
    let cookie_file = cookie_file_with(contents);
    RpcMinerCredential::CookieFile(cookie_file.path().to_owned())
        .into_credentials()
        .map(|credentials| authorization(&credentials.unwrap()))
}

#[test]
fn every_miner_command_line_is_this_miner_s_and_no_other() {
    for (args, is_miner) in [
        (&["miner", "--mining-rpc", "http://h:1"][..], true),
        (&["miner"], true),
        // The flags of the miner that was a node: this parser's to refuse.
        (&["miner", "--peer", "127.0.0.1:9000"], true),
        (&["miner", "--mining-password", "s3cret"], true),
        (&["run", "--mining-rpc", "http://h:1"], false),
        (&["wallet", "--mining-rpc", "http://h:1"], false),
        (&["--mining-rpc"], false),
        (&["miner-0"], false),
        (&[], false),
    ] {
        assert_eq!(is_miner_command(&os_args(args)), is_miner, "{args:?}");
    }
}

/// A `miner` command line as the miner that was a node took it is refused, and its
/// arguments are shown only when none may hold a secret.
#[test]
fn a_miner_command_line_without_the_mining_rpc_is_refused() {
    assert_eq!(
        parse_rpc_miner_args(&os_args(&["miner"])).unwrap_err(),
        RpcMinerCliError::MissingMiningRpc
    );
    assert_eq!(
        parse_rpc_miner_args(&os_args(&["miner", "--peer", "127.0.0.1:9000"])).unwrap_err(),
        RpcMinerCliError::Cli(CliError::UnknownFlag("--peer".to_string()))
    );
    for args in [
        &["miner", "--peer", "http://pool:s3cret@h:1"][..],
        &["miner", "--seed", "-mining-password=s3cret"],
    ] {
        let error = parse_rpc_miner_args(&os_args(args)).unwrap_err();
        assert!(!error.to_string().contains("s3cret"), "{error}");
    }
}

#[test]
fn help_wins_anywhere_and_a_command_line_without_it_runs() {
    for args in [
        &["miner", "--mining-rpc", "http://h:1", "--help"][..],
        &["miner", "-h", "--mining-rpc"],
        &["miner", "--no-such-flag", "--mining-rpc", "--help"],
    ] {
        assert!(
            matches!(
                parse_rpc_miner_args(&os_args(args)),
                Ok(RpcMinerCommand::Help)
            ),
            "{args:?}"
        );
    }
    let command = parse_rpc_miner_args(&os_args(&[
        "miner",
        "--mining-rpc",
        "http://h:1",
        "--reward-address",
        REWARD_ADDRESS_HEX,
    ]));
    let Ok(RpcMinerCommand::Run(config)) = command else {
        panic!("not a miner to run: {command:?}");
    };
    assert_eq!(config.reward_address, reward_address());
    assert_eq!(
        parse_rpc_miner_args(&os_args(&["miner", "--mining-rpc", "http://h:1"])).unwrap_err(),
        RpcMinerCliError::MissingRewardAddress
    );
}

#[test]
fn the_two_required_flags_give_the_defaults() {
    let config = parse_with(&[]).unwrap();
    assert_eq!(
        config.endpoint,
        AuxRpcEndpoint::from_url("http://127.0.0.1:8332").unwrap()
    );
    assert!(matches!(config.credential, RpcMinerCredential::None));
    assert_eq!(config.reward_address, reward_address());
    assert_eq!(config.num_threads, None);
    assert_eq!(config.metrics_listen, None);
    assert_eq!(config.status_interval, Duration::from_secs(5));
    assert_eq!(config.run_for, None);
    assert!(!config.verbose);
}

#[test]
fn every_flag_applies() {
    let config = parse_with(&[
        "--mining-user",
        "pool",
        "--mining-password",
        "s3cret",
        "--threads",
        "3",
        "--metrics-listen",
        "0.0.0.0:9464",
        "--status-secs",
        "9",
        "--run-secs",
        "40",
        "--verbose",
    ])
    .unwrap();
    let RpcMinerCredential::UserAndPassword(credentials) = &config.credential else {
        panic!("not a user and a password: {:?}", config.credential);
    };
    assert_eq!(authorization(credentials), POOL_AUTHORIZATION);
    assert_eq!(config.num_threads, NonZeroU16::new(3));
    assert_eq!(config.metrics_listen, Some("0.0.0.0:9464".parse().unwrap()));
    assert_eq!(config.status_interval, Duration::from_secs(9));
    assert_eq!(config.run_for, Some(Duration::from_secs(40)));
    assert!(config.verbose);

    let config = parse_with(&[
        "--mining-cookie-file",
        "/run/spq/.cookie",
        "--run-secs",
        "0",
    ]);
    let config = config.unwrap();
    let RpcMinerCredential::CookieFile(path) = &config.credential else {
        panic!("not a cookie file: {:?}", config.credential);
    };
    assert_eq!(path, Path::new("/run/spq/.cookie"));
    assert_eq!(config.run_for, None);
}

#[test]
fn the_reward_address_is_64_hex_digits_with_or_without_0x() {
    let parse_address = |value: &str| {
        parse_rpc_miner_config(&os_args(&[
            "miner",
            "--mining-rpc",
            "http://h:1",
            "--reward-address",
            value,
        ]))
        .map(|config| config.reward_address)
    };
    assert_eq!(parse_address(REWARD_ADDRESS_HEX), Ok(reward_address()));
    assert_eq!(
        parse_address(&format!("0x{REWARD_ADDRESS_HEX}")),
        Ok(reward_address())
    );
    assert_eq!(
        parse_address(&REWARD_ADDRESS_HEX.to_uppercase()),
        Ok(reward_address())
    );
    for value in [
        "",
        "0x",
        &REWARD_ADDRESS_HEX[1..],
        &format!("{REWARD_ADDRESS_HEX}0"),
        &format!("{REWARD_ADDRESS_HEX}00"),
        &format!("0X{REWARD_ADDRESS_HEX}"),
        &format!("+{}", &REWARD_ADDRESS_HEX[1..]),
        &format!("g{}", &REWARD_ADDRESS_HEX[1..]),
        // 32 characters of two bytes each: 64 bytes, none a hex digit.
        &"é".repeat(32),
    ] {
        assert_eq!(
            parse_address(value),
            Err(RpcMinerCliError::NotARewardAddress {
                value: value.to_owned()
            }),
            "{value}"
        );
    }
}

#[test]
fn threads_are_between_one_and_the_most_a_pool_takes() {
    let threads = |value: &str| parse_with(&["--threads", value]).map(|config| config.num_threads);
    assert_eq!(threads("1"), Ok(NonZeroU16::new(1)));
    assert_eq!(threads("65535"), Ok(NonZeroU16::new(u16::MAX)));
    for value in ["0", "65536", "18446744073709551616"] {
        assert_eq!(
            threads(value),
            Err(RpcMinerCliError::Cli(CliError::OutOfRange {
                flag: "--threads".to_owned(),
                min: 1,
                max: 65_535,
                value: value.to_owned(),
            })),
            "{value}"
        );
    }
    assert_eq!(
        threads("two"),
        Err(RpcMinerCliError::Cli(CliError::NotAWholeNumber {
            flag: "--threads".to_owned(),
            value: "two".to_owned(),
        }))
    );
}

#[test]
fn a_command_line_that_lacks_or_garbles_a_flag_starts_no_miner() {
    let error = |args: &[&str]| parse_rpc_miner_config(&os_args(args)).unwrap_err();
    assert_eq!(
        error(&["miner", "--reward-address", REWARD_ADDRESS_HEX]),
        RpcMinerCliError::MissingMiningRpc
    );
    assert_eq!(
        error(&["miner", "--mining-rpc", "http://h:1"]),
        RpcMinerCliError::MissingRewardAddress
    );
    assert_eq!(
        error(&["miner", "--mining-rpc", "https://h:1"]),
        RpcMinerCliError::MiningRpc(EndpointError::NotHttp)
    );
    assert_eq!(
        error(&["miner", "--mining-rpc", "http://pool:s3cret@h:1"]),
        RpcMinerCliError::MiningRpc(EndpointError::UserInUrl)
    );
    assert_eq!(
        error(&["miner", "--mining-rpc"]),
        RpcMinerCliError::Cli(CliError::MissingValue {
            flag: "--mining-rpc".to_owned()
        })
    );
    // The metrics endpoint is an `ip:port`: a name is not resolved.
    for value in ["miner-0:9464", "9464", "0.0.0.0"] {
        assert_eq!(
            parse_with(&["--metrics-listen", value]).unwrap_err(),
            RpcMinerCliError::Cli(CliError::NotAnAddress {
                flag: "--metrics-listen".to_owned(),
                value: value.to_owned(),
            }),
            "{value}"
        );
    }
    // The flags of the miner that is a peer are not this miner's.
    for flag in [
        "--peer",
        "--listen",
        "--job-refresh-secs",
        "--seed",
        "stray",
    ] {
        assert_eq!(
            parse_with(&[flag, "1"]).unwrap_err(),
            RpcMinerCliError::Cli(CliError::UnknownFlag(flag.to_owned())),
            "{flag}"
        );
    }
    assert_eq!(
        parse_with(&["--status-secs", "3600"])
            .unwrap()
            .status_interval,
        Duration::from_secs(3_600)
    );
    assert_eq!(
        parse_with(&["--status-secs", "1"]).unwrap().status_interval,
        Duration::from_secs(1)
    );
    for (value, max) in [("0", 3_600), ("3601", 3_600)] {
        assert_eq!(
            parse_with(&["--status-secs", value]).unwrap_err(),
            RpcMinerCliError::Cli(CliError::OutOfRange {
                flag: "--status-secs".to_owned(),
                min: 1,
                max,
                value: value.to_owned(),
            })
        );
    }
}

#[test]
fn one_whole_credential_is_given_or_none() {
    let error = |flags: &[&str]| parse_with(flags).unwrap_err();
    assert_eq!(
        error(&["--mining-user", "pool"]),
        RpcMinerCliError::UserWithoutPassword
    );
    assert_eq!(
        error(&["--mining-password", "s3cret"]),
        RpcMinerCliError::PasswordWithoutUser
    );
    assert_eq!(
        error(&["--mining-user", "pool", "--mining-cookie-file", "c"]),
        RpcMinerCliError::UserWithoutPassword
    );
    assert_eq!(
        error(&[
            "--mining-user",
            "pool",
            "--mining-password",
            "s3cret",
            "--mining-cookie-file",
            "c"
        ]),
        RpcMinerCliError::TwoCredentials
    );
    assert_eq!(
        error(&["--mining-user", "po:ol", "--mining-password", "s3cret"]),
        RpcMinerCliError::Credentials(CredentialsError::ColonInUser)
    );
}

#[cfg(unix)]
#[test]
fn an_argument_that_is_not_utf8_is_refused_and_a_password_is_not_shown() {
    use std::os::unix::ffi::OsStringExt as _;

    let not_unicode = || OsString::from_vec(b"s3cr\xffet".to_vec());
    let mut args = os_args(&["miner", "--mining-user", "pool", "--mining-password"]);
    args.push(not_unicode());
    let error = parse_rpc_miner_config(&args).unwrap_err();
    assert_eq!(error, RpcMinerCliError::PasswordNotUnicode);
    assert_eq!(error.to_string(), "`--mining-password` is not UTF-8");

    let mut args = os_args(&["miner", "--mining-user"]);
    args.push(not_unicode());
    assert_eq!(
        parse_rpc_miner_config(&args).unwrap_err(),
        RpcMinerCliError::Cli(CliError::NotUnicode {
            lossy: "s3cr\u{fffd}et".to_owned()
        })
    );

    // A URL may hold a password: one that is not UTF-8 is refused and not shown.
    let mut args = os_args(&["miner", "--mining-rpc"]);
    args.push(OsString::from_vec(b"http://pool:s3cr\xffet@h:1".to_vec()));
    assert_eq!(
        parse_rpc_miner_args(&args).unwrap_err(),
        RpcMinerCliError::MiningRpc(EndpointError::NotAUrl)
    );

    // A path is taken as it is.
    let mut args = os_args(&[
        "miner",
        "--mining-rpc",
        "http://h:1",
        "--reward-address",
        REWARD_ADDRESS_HEX,
        "--mining-cookie-file",
    ]);
    args.push(not_unicode());
    let config = parse_rpc_miner_config(&args).unwrap();
    let RpcMinerCredential::CookieFile(path) = config.credential else {
        panic!("not a cookie file: {:?}", config.credential);
    };
    assert_eq!(path.into_os_string(), not_unicode());
}

#[test]
fn the_debug_form_of_a_config_shows_no_credential() {
    let config = parse_with(&["--mining-user", "pool", "--mining-password", "s3cret"]).unwrap();
    let debug_form = format!("{config:?}");
    assert!(
        debug_form.contains("credential: UserAndPassword(..)"),
        "{debug_form}"
    );
    for secret in ["s3cret", "cG9vbDpzM2NyZXQ"] {
        assert!(!debug_form.contains(secret), "{debug_form}");
    }
}

#[test]
fn a_credential_that_is_none_or_given_needs_no_file() {
    assert!(matches!(
        RpcMinerCredential::None.into_credentials(),
        Ok(None)
    ));
    let config = parse_with(&["--mining-user", "pool", "--mining-password", "s3cret"]).unwrap();
    let credentials = config.credential.into_credentials().unwrap().unwrap();
    assert_eq!(authorization(&credentials), POOL_AUTHORIZATION);
}

#[test]
fn a_cookie_file_is_a_user_a_colon_and_a_password_on_one_line() {
    for contents in [&b"pool:s3cret"[..], b"pool:s3cret\n", b"pool:s3cret\r\n"] {
        assert_eq!(
            credentials_in_file(contents).as_deref(),
            Ok(POOL_AUTHORIZATION),
            "{contents:?}"
        );
    }
    // The password is what follows the first colon: `pool:s3:cret`.
    assert_eq!(
        credentials_in_file(b"pool:s3:cret").as_deref(),
        Ok("Basic cG9vbDpzMzpjcmV0")
    );
    assert_eq!(credentials_in_file(b""), Err(CookieFileError::NoColon));
    assert_eq!(credentials_in_file(b"pool"), Err(CookieFileError::NoColon));
    assert_eq!(
        credentials_in_file(b"pool:s3\xffcret"),
        Err(CookieFileError::NotUnicode)
    );
    // Only the line end at the end is taken off: a second line is a control character.
    assert_eq!(
        credentials_in_file(b"pool:s3cret\n\n"),
        Err(CookieFileError::Credentials(
            CredentialsError::ControlCharacter
        ))
    );
}

#[test]
fn a_cookie_file_is_read_up_to_its_bound_and_refused_past_it() {
    let mut contents = b"pool:".to_vec();
    contents.resize(MAX_COOKIE_FILE_BYTES, b'a');
    let password = "a".repeat(MAX_COOKIE_FILE_BYTES - "pool:".len());
    let whole_cookie = AuxRpcCredentials::from_user_and_password("pool", &password).unwrap();
    assert_eq!(
        credentials_in_file(&contents),
        Ok(authorization(&whole_cookie))
    );
    contents.push(b'a');
    assert_eq!(
        credentials_in_file(&contents),
        Err(CookieFileError::TooLong)
    );
}

#[test]
fn a_cookie_file_that_is_not_there_is_an_error_of_its_kind() {
    let directory = tempfile::tempdir().unwrap();
    let credential = RpcMinerCredential::CookieFile(directory.path().join("no-cookie"));
    assert!(matches!(
        credential.into_credentials(),
        Err(CookieFileError::Io(io::ErrorKind::NotFound))
    ));
}

#[test]
fn an_error_on_a_command_line_that_names_a_password_shows_no_argument() {
    // The password where another argument is read: joined to its flag, and after a user
    // flag that lost its value.
    for flags in [
        &["--mining-password=s3cret"][..],
        &["--mining-user", "--mining-password", "s3cret"],
    ] {
        let mut args = vec!["miner", "--mining-rpc", "http://h:1"];
        args.extend_from_slice(flags);
        let error = parse_rpc_miner_args(&os_args(&args)).unwrap_err();
        assert_eq!(error, RpcMinerCliError::ArgumentNotShown, "{flags:?}");
        assert!(!error.to_string().contains("s3cret"), "{error}");
    }
    // Without `--mining-rpc` too, whatever else is there.
    for args in [
        &["miner", "--mining-rpc=http://pool:s3cret@h:1"][..],
        &["miner", "-mining-rpc=http://pool:s3cret@h:1"],
        &["miner", "-mining-password=s3cret"],
        &["miner", "-mining-password", "s3cret"],
        &["miner", "--mining-password=s3cret"][..],
        &[
            "miner",
            "--peer",
            "127.0.0.1:9000",
            "--mining-password=s3cret",
        ],
        &["miner", "--mining-user", "--mining-password", "s3cret"],
    ] {
        let error = parse_rpc_miner_args(&os_args(args)).unwrap_err();
        assert_eq!(error, RpcMinerCliError::ArgumentNotShown, "{args:?}");
    }
    assert_eq!(
        parse_rpc_miner_args(&os_args(&[
            "miner",
            "--mining-user",
            "pool",
            "--mining-password",
            "s3cret"
        ]))
        .unwrap_err(),
        RpcMinerCliError::MissingMiningRpc
    );
    // An error that shows no argument stays what it is.
    assert_eq!(
        parse_with(&["--mining-password", "s3cret"]).unwrap_err(),
        RpcMinerCliError::PasswordWithoutUser
    );
    assert_eq!(
        parse_rpc_miner_args(&os_args(&[
            "miner",
            "--mining-rpc",
            "http://h",
            "--mining-password"
        ]))
        .unwrap_err(),
        RpcMinerCliError::Cli(CliError::MissingValue {
            flag: "--mining-password".to_owned()
        })
    );
    // Without a password on the command line the argument is shown.
    assert_eq!(
        parse_rpc_miner_args(&os_args(&[
            "miner",
            "--mining-rpc",
            "http://h:1",
            "--no-such"
        ]))
        .unwrap_err(),
        RpcMinerCliError::Cli(CliError::UnknownFlag("--no-such".to_owned()))
    );
}

#[test]
fn a_run_lasts_a_year_at_most() {
    let run_for = |value: &str| parse_with(&["--run-secs", value]).map(|config| config.run_for);
    assert_eq!(
        run_for("31536000").unwrap(),
        Some(Duration::from_secs(MAX_RUN_SECS))
    );
    for value in ["31536001", "18446744073709551615"] {
        assert_eq!(
            run_for(value).unwrap_err(),
            RpcMinerCliError::Cli(CliError::OutOfRange {
                flag: "--run-secs".to_owned(),
                min: 0,
                max: MAX_RUN_SECS,
                value: value.to_owned(),
            }),
            "{value}"
        );
    }
}

#[test]
fn a_command_that_is_not_miner_is_not_parsed() {
    for args in [
        &[
            "run",
            "--mining-rpc",
            "http://h:1",
            "--reward-address",
            REWARD_ADDRESS_HEX,
        ][..],
        &["wallet", "--help"],
        &["--mining-rpc"],
        &[],
    ] {
        assert_eq!(
            parse_rpc_miner_args(&os_args(args)).unwrap_err(),
            RpcMinerCliError::NotTheMinerCommand,
            "{args:?}"
        );
    }
}

#[test]
fn a_url_with_a_user_in_the_place_of_another_argument_is_not_shown() {
    const URL: &str = "http://pool:s3cret@h:1";
    for args in [
        // After a flag that lost its value, where it is read as a flag.
        &["miner", "--mining-user", "--mining-rpc", URL][..],
        &["miner", "--mining-cookie-file", "--mining-rpc", URL],
        // As the value of another flag.
        &[
            "miner",
            "--mining-rpc",
            "http://h:1",
            "--reward-address",
            URL,
        ],
        &["miner", "--mining-rpc", "http://h:1", "--threads", URL],
        // On a line of the miner that is a peer.
        &["miner", "--peer", URL],
    ] {
        let error = parse_rpc_miner_args(&os_args(args)).unwrap_err();
        assert_eq!(error, RpcMinerCliError::ArgumentNotShown, "{args:?}");
    }
    // In its own place it is refused for what it is, which shows none of it.
    assert_eq!(
        parse_rpc_miner_args(&os_args(&["miner", "--mining-rpc", URL])).unwrap_err(),
        RpcMinerCliError::MiningRpc(EndpointError::UserInUrl)
    );
}

#[test]
fn a_flag_in_the_place_of_the_password_is_a_missing_password() {
    for following_flag in ["--verbose", "--threads", "--"] {
        assert_eq!(
            parse_with(&["--mining-user", "pool", "--mining-password", following_flag])
                .unwrap_err(),
            RpcMinerCliError::Cli(CliError::MissingValue {
                flag: "--mining-password".to_owned()
            }),
            "{following_flag}"
        );
    }
    // One dash is a password like another.
    let config = parse_with(&["--mining-user", "pool", "--mining-password", "-s3cret"]).unwrap();
    let credentials = config.credential.into_credentials().unwrap().unwrap();
    assert_eq!(authorization(&credentials), "Basic cG9vbDotczNjcmV0");
}
