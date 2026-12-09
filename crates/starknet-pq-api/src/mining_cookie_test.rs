use tempfile::TempDir;

use super::*;
use crate::mining_credential::MiningCredentials;

/// A directory of one test's own, removed when it is dropped, and the cookie's path in it.
fn test_dir() -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let cookie_path = dir.path().join(".cookie");
    (dir, cookie_path)
}

fn accepts(credential: UserPassword, user_colon_password: &[u8]) -> bool {
    MiningCredentials::new(vec![credential], vec![])
        .unwrap()
        .accept(user_colon_password)
}

#[test]
fn a_cookie_is_one_line_of_the_user_and_the_hex_of_its_random_bytes() {
    let (dir, cookie_path) = test_dir();
    let mut random = [0u8; COOKIE_PASSWORD_BYTES];
    for (index, byte) in random.iter_mut().enumerate() {
        *byte = u8::try_from(index).unwrap() * 7 + 1;
    }
    let (cookie, credential) = CookieFile::write(&cookie_path, &random).unwrap();
    assert_eq!(cookie.path(), cookie_path.clone());
    let line = fs::read_to_string(cookie_path.clone()).unwrap();
    assert_eq!(
        line,
        "__cookie__:01080f161d242b323940474e555c636a71787f868d949ba2a9b0b7bec5ccd3da"
    );
    // What the file holds is what the port accepts, and nothing near it.
    assert!(accepts(credential.clone(), line.as_bytes()));
    assert!(!accepts(
        credential.clone(),
        &line.as_bytes()[..line.len() - 1]
    ));
    assert!(!accepts(credential, line.to_uppercase().as_bytes()));
    // Nothing else is left beside it.
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![".cookie"]);
}

#[cfg(unix)]
#[test]
fn only_its_owner_reads_a_cookie_file() {
    use std::os::unix::fs::PermissionsExt;

    let (_dir, cookie_path) = test_dir();
    let (_cookie, _credential) = CookieFile::create(&cookie_path).unwrap();
    let mode = fs::metadata(cookie_path.clone())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn every_start_makes_a_new_cookie_in_place_of_the_one_there() {
    let (dir, cookie_path) = test_dir();
    // A file of an earlier process, and a leftover of one that died while it wrote.
    fs::write(cookie_path.clone(), "__cookie__:old").unwrap();
    let temporary_path = dir
        .path()
        .join(format!(".cookie.{}.tmp", std::process::id()));
    fs::write(&temporary_path, "half").unwrap();

    let (first_cookie, first_credential) = CookieFile::create(&cookie_path).unwrap();
    let first_line = fs::read_to_string(cookie_path.clone()).unwrap();
    assert_eq!(first_line.len(), "__cookie__:".len() + 64);
    assert!(first_line.starts_with("__cookie__:"));
    assert!(
        first_line["__cookie__:".len()..]
            .bytes()
            .all(|digit| digit.is_ascii_digit() || (b'a'..=b'f').contains(&digit)),
        "{first_line}"
    );
    assert!(!temporary_path.exists());
    assert!(accepts(first_credential.clone(), first_line.as_bytes()));
    assert!(!accepts(first_credential.clone(), b"__cookie__:old"));

    // The next start: another cookie, and the earlier one is no longer in the file.
    std::mem::forget(first_cookie);
    let (_second_cookie, second_credential) = CookieFile::create(&cookie_path).unwrap();
    let second_line = fs::read_to_string(cookie_path.clone()).unwrap();
    assert_ne!(second_line, first_line);
    assert!(accepts(second_credential.clone(), second_line.as_bytes()));
    assert!(!accepts(second_credential, first_line.as_bytes()));
    assert!(!accepts(first_credential, second_line.as_bytes()));
}

#[test]
fn a_cookie_file_is_removed_when_it_is_dropped() {
    let (_dir, cookie_path) = test_dir();
    let (cookie, _credential) = CookieFile::create(&cookie_path).unwrap();
    assert!(cookie_path.clone().exists());
    drop(cookie);
    assert!(!cookie_path.clone().exists());

    // One that someone removed first drops without a fault.
    let (cookie, _credential) = CookieFile::create(&cookie_path).unwrap();
    fs::remove_file(cookie_path.clone()).unwrap();
    drop(cookie);
    assert!(!cookie_path.clone().exists());
}

#[test]
fn a_cookie_that_cannot_be_written_is_an_error_and_leaves_nothing() {
    let (dir, _cookie_path) = test_dir();
    // No such directory.
    let missing = dir.path().join("missing").join(".cookie");
    assert_eq!(
        CookieFile::create(&missing).err().map(|error| error.kind()),
        Some(io::ErrorKind::NotFound)
    );
    // The path is a directory with something in it: the rename onto it fails, and the
    // temporary file does not stay.
    let occupied = dir.path().join("occupied");
    fs::create_dir(&occupied).unwrap();
    fs::write(occupied.join("kept"), "").unwrap();
    assert!(CookieFile::create(&occupied).is_err());
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, vec!["occupied"]);
    assert!(occupied.join("kept").exists());
}

#[test]
fn every_nibble_has_its_lowercase_hex_digit() {
    let digits: String = (0..16).map(lower_hex_digit).collect();
    assert_eq!(digits, "0123456789abcdef");
}
