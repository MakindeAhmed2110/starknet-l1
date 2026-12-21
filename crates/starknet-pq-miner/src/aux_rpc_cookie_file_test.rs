use std::io::Write as _;

use super::*;

/// `pool:s3cret` in base64.
const POOL_AUTHORIZATION: &str = "Basic cG9vbDpzM2NyZXQ=";

fn authorization(credentials: &AuxRpcCredentials) -> String {
    credentials.header_value().to_str().unwrap().to_owned()
}

fn credentials_in_file(contents: &[u8]) -> Result<String, CookieFileError> {
    let mut cookie_file = tempfile::NamedTempFile::new().unwrap();
    cookie_file.write_all(contents).unwrap();
    read_cookie_file(cookie_file.path()).map(|credentials| authorization(&credentials))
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
    assert!(matches!(
        read_cookie_file(&directory.path().join("no-cookie")),
        Err(CookieFileError::Io(io::ErrorKind::NotFound))
    ));
}

#[test]
fn errors_show_none_of_the_file() {
    assert_eq!(
        CookieFileError::NoColon.to_string(),
        "the cookie file is not `user:password`"
    );
    assert_eq!(
        CookieFileError::Io(io::ErrorKind::NotFound).to_string(),
        "the cookie file could not be read: entity not found"
    );
}
