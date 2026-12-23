//! MobaXterm and Termius importers against made-up files in tests/fixtures.

use rustermx::core::session::{AuthMethod, CredentialState, Protocol, ProxyKind, SessionConfig};
use rustermx::session::exporter::{apply_import, ImportOptions};
use rustermx::session::importers::mobaxterm::{self, MobaXtermError};
use rustermx::session::importers::termius::{self, TermiusError};
use rustermx::session::importers::windterm::{ImportItem, WindTermImport};
use rustermx::session::manager::SessionStore;
use rustermx::themes::manager::ThemeManager;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn moba() -> WindTermImport {
    let mut im = mobaxterm::load(&fixture("mobaxterm/MobaXterm.ini")).unwrap();
    im.mark_duplicates(&SessionStore::in_memory());
    im
}

fn csv(name: &str) -> WindTermImport {
    let mut im = termius::load(&fixture(name)).unwrap();
    im.mark_duplicates(&SessionStore::in_memory());
    im
}

fn item<'a>(im: &'a WindTermImport, name: &str) -> &'a ImportItem {
    im.items
        .iter()
        .find(|i| i.session.name == name)
        .unwrap_or_else(|| panic!("no session {name}"))
}

/// Imports what the preview selects, as the Import button does.
fn save(im: &WindTermImport) -> SessionStore {
    let mut store = SessionStore::in_memory();
    let (mut themes, _) = ThemeManager::new(None);
    let (bundle, warnings) = im.to_bundle();
    assert!(warnings.is_empty(), "{warnings:?}");
    let n = bundle.sessions.len();
    let opts = ImportOptions {
        skip_duplicates: false,
        import_themes: false,
        import_settings: false,
    };
    assert_eq!(apply_import(&mut store, &mut themes, bundle, opts).added, n);
    store
}

fn no_secrets(im: &WindTermImport) {
    let (bundle, _) = im.to_bundle();
    for json in im
        .items
        .iter()
        .map(|i| serde_json::to_string(&i.session).unwrap() + &i.review.join(" "))
        .chain([serde_json::to_string(&bundle).unwrap()])
    {
        assert!(!json.contains("PLACEHOLDER"), "{json}");
    }
}

#[test]
fn mobaxterm_fields() {
    let im = moba();
    let web = &item(&im, "web-01").session;
    assert_eq!(web.endpoint(), "deploy@203.0.113.10");
    assert_eq!((web.protocol, web.group.as_str()), (Protocol::Ssh, ""));
    assert_eq!(web.notes, "front #1 café €", "Windows-1252 and escapes");
    assert_eq!(web.terminal_type, "xterm-256color");

    let odd = &item(&im, "a=b (odd name)").session;
    assert_eq!((odd.port, odd.username.as_str()), (2222, "root"));
    assert_eq!(odd.startup_command, "cd /srv; ls | head");

    let default = &item(&im, "default login").session;
    assert_eq!(default.username, "");
    assert_eq!(default.proxy.kind, ProxyKind::Socks5);
    assert_eq!(
        (default.proxy.host.as_str(), default.proxy.port),
        ("proxy.example.com", 1081)
    );
    assert_eq!(
        default.jump_host, None,
        "a gateway port alone is no gateway"
    );

    let files = item(&im, "files");
    let s = &files.session;
    assert_eq!((s.protocol, s.port), (Protocol::Sftp, 2200));
    assert_eq!(s.remote_directory, "/var/backups");
    assert_eq!(s.auth, AuthMethod::PublicKey);
    let key = s.private_key_path.as_ref().unwrap();
    assert!(key.ends_with(".ssh/nope_rsa"), "{key:?}");
    assert!(files.review[0].contains("does not exist"));
    assert_eq!(s.credential, CredentialState::RequiresInput);

    assert_eq!(item(&im, "wsl").session.protocol, Protocol::LocalShell);
}

#[test]
fn mobaxterm_unsupported_and_other_sections() {
    let im = moba();
    for (name, what) in [("old switch", "Telnet"), ("desktop", "RDP")] {
        let it = item(&im, name);
        assert!(it.unsupported.as_deref().unwrap().contains(what));
        assert!(!it.selected);
    }
    assert_eq!(im.malformed, 1);
    assert!(
        !im.items.iter().any(|i| i.session.host == "198.51.100.99"),
        "only bookmarks are sessions"
    );
    no_secrets(&im);
}

#[test]
fn mobaxterm_gateways_become_jump_hosts() {
    let im = moba();
    let bastion = item(&im, "bastion").session.id;
    let pg = &item(&im, "pg").session;
    assert_eq!(pg.group, "Production/Databases");
    assert_eq!(pg.jump_host, Some(bastion));
    let hop = &item(&im, "hop@10.0.0.77 (gateway)").session;
    assert_eq!((hop.port, hop.jump_host), (2022, Some(bastion)));
    for name in ["deep", "deep2"] {
        assert_eq!(item(&im, name).session.jump_host, Some(hop.id));
    }

    let store = save(&im);
    let find = |n: &str| store.all().iter().find(|s| s.name == n).unwrap().clone();
    assert_eq!(find("deep").jump_host, Some(find(&hop.name).id));
    assert_eq!(find("pg").jump_host, Some(find("bastion").id));
    assert!(store.groups().contains(&"Production/Databases".to_string()));
}

#[test]
fn mobaxterm_second_import_finds_everything_saved() {
    let store = save(&moba());
    let mut again = mobaxterm::load(&fixture("mobaxterm/MobaXterm.ini")).unwrap();
    again.mark_duplicates(&store);
    assert_eq!(again.summary().selected, 0);
}

#[test]
fn mobaxterm_single_session_file_of_an_old_version() {
    let im = mobaxterm::load(&fixture("mobaxterm/old.moba")).unwrap();
    assert_eq!(im.items.len(), 1);
    let s = &item(&im, "old server (higon)").session;
    assert_eq!(s.endpoint(), "higon@172.16.0.84");
    assert!(im.items[0].importable() && !im.items[0].needs_review());
}

#[test]
fn mobaxterm_damaged_files() {
    let home = Path::new("");
    for text in ["", "[Bookmarks]\nSubRep=\n", "[Colors]\na=#1#0%h%22"] {
        assert!(matches!(
            mobaxterm::parse(text, "x", home),
            Err(MobaXtermError::NoSessions(_))
        ));
    }
    // Cut off in the middle: kept, but must be completed first.
    let im = mobaxterm::parse("[Bookmarks]\ncut=#109#0%", "x", home).unwrap();
    assert!(!im.items[0].importable());
}

#[test]
fn termius_fields() {
    let im = csv("termius/hosts.csv");
    let web = item(&im, "web-01");
    assert_eq!(web.session.endpoint(), "deploy@203.0.113.10");
    assert_eq!(web.session.group, "Production/Web");
    assert_eq!(web.session.tags, ["nginx", "eu", "termius"]);
    assert_eq!(web.session.credential, CredentialState::RequiresInput);
    let db = &item(&im, "db \"main\", primary").session;
    assert_eq!((db.host.as_str(), db.port), ("db.example.com", 2222));
    assert_eq!(db.credential, CredentialState::NotStored);
    assert_eq!(item(&im, "198.51.100.7").session.port, 22);
    assert_eq!(item(&im, "v6").session.host, "2001:db8::1");
    assert!(item(&im, "switch").unsupported.is_some());
    assert_eq!(item(&im, "bad port").review.len(), 2);
    assert_eq!(im.malformed, 1, "a row without a host");
    no_secrets(&im);
    assert_eq!(save(&im).all().len(), 5);
}

#[test]
fn csv_of_export_tools() {
    let im = csv("termius/exporter.csv");
    let api = &item(&im, "api").session;
    assert_eq!(
        (api.group.as_str(), api.auth),
        ("Cloud/API", AuthMethod::PublicKey)
    );
    assert_eq!(api.notes, "line one\nline two");
    let inline = item(&im, "inline");
    assert!(inline.credentials_dropped && inline.importable());
    assert!(item(&im, "named").review[0].contains("My laptop key"));
    no_secrets(&im);
}

#[test]
fn other_csv_files_are_refused() {
    assert!(matches!(
        termius::parse("a,b,c\n1,2,3\n", "x"),
        Err(TermiusError::NoHeader(_))
    ));
    assert!(matches!(
        termius::parse("Label,Hostname/IP\n", "x"),
        Err(TermiusError::NoHosts(_))
    ));
}

#[test]
fn formats_are_told_apart() {
    let read = |n: &str| mobaxterm::decode(&std::fs::read(fixture(n)).unwrap());
    for n in ["mobaxterm/MobaXterm.ini", "mobaxterm/old.moba"] {
        assert!(mobaxterm::looks_like_mobaxterm(&read(n)));
        assert!(!termius::looks_like_csv(&read(n)));
    }
    for n in ["termius/hosts.csv", "termius/exporter.csv"] {
        assert!(termius::looks_like_csv(&read(n)));
        assert!(!mobaxterm::looks_like_mobaxterm(&read(n)));
    }
    let ssh = "Host web\n  HostName 203.0.113.1\n  User root\n";
    assert!(!mobaxterm::looks_like_mobaxterm(ssh) && !termius::looks_like_csv(ssh));
}

#[test]
fn saved_sessions_are_recognised() {
    let mut store = SessionStore::in_memory();
    let mut s = SessionConfig::new("mine", Protocol::Ssh);
    s.host = "203.0.113.10".into();
    s.username = "deploy".into();
    store.add(s);
    let mut im = termius::load(&fixture("termius/hosts.csv")).unwrap();
    im.mark_duplicates(&store);
    assert!(item(&im, "web-01").is_duplicate() && !item(&im, "web-01").selected);
}
