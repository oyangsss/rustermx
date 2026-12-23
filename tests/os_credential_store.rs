//! The real OS credential store (Windows Credential Manager / Secret
//! Service). Ignored by default because it writes to the user's keyring; run
//! with `cargo test --test os_credential_store -- --ignored`. The entry it
//! creates is removed again.

use rustermx::security::os_store::OsKeyring;
use rustermx::security::SecretBackend;

#[test]
#[ignore = "writes to the OS credential store"]
fn save_read_and_delete_a_secret() {
    let store = match OsKeyring::open() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("skipped: OS credential store unavailable: {e}");
            return;
        }
    };
    let account = format!("rustermx-test-{}/password", uuid::Uuid::new_v4());
    assert_eq!(store.get(&account).unwrap(), None);
    store.set(&account, "pässwörd with ünïcode").unwrap();
    assert_eq!(
        store.get(&account).unwrap().unwrap().as_str(),
        "pässwörd with ünïcode"
    );
    store.set(&account, "replaced").unwrap();
    assert_eq!(store.get(&account).unwrap().unwrap().as_str(), "replaced");
    store.delete(&account).unwrap();
    assert_eq!(store.get(&account).unwrap(), None);
    // Deleting again is not an error.
    store.delete(&account).unwrap();
}

#[test]
#[ignore = "writes to the OS credential store"]
fn a_secret_saved_as_nexterm_is_found_and_moved() {
    let Ok(store) = OsKeyring::open() else {
        return;
    };
    let account = format!("rustermx-test-{}/password", uuid::Uuid::new_v4());
    store.set_old(&account, "from before").unwrap();
    assert_eq!(
        store.get(&account).unwrap().unwrap().as_str(),
        "from before"
    );
    assert!(!store.has_old(&account).unwrap(), "only one copy is left");
    assert_eq!(
        store.get(&account).unwrap().unwrap().as_str(),
        "from before"
    );
    // Forgetting also forgets one that was never read.
    store.set_old(&account, "from before").unwrap();
    store.delete(&account).unwrap();
    assert_eq!(store.get(&account).unwrap(), None);
}
