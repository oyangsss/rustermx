//! WindTerm importer against the synthetic fixtures in tests/fixtures/windterm.

use rustermx::core::session::{AuthMethod, CredentialState, Protocol, ProxyKind, SessionConfig};
use rustermx::session::exporter::{apply_import, ImportOptions};
use rustermx::session::importers::windterm::{self, WindTermError, WindTermImport, METADATA_KEY};
use rustermx::session::importers::{detect, json::parse_lenient, SourceFormat};
use rustermx::session::manager::SessionStore;
use rustermx::themes::manager::ThemeManager;
use std::path::{Path, PathBuf};
use uuid::Uuid;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/windterm")
        .join(name)
}

fn load_main() -> WindTermImport {
    let mut import = windterm::load(&fixture("user.sessions")).unwrap();
    import.mark_duplicates(&SessionStore::in_memory());
    import
}

fn item<'a>(import: &'a WindTermImport, name: &str) -> &'a windterm::ImportItem {
    import
        .items
        .iter()
        .find(|i| i.session.name == name)
        .unwrap_or_else(|| panic!("no session {name}"))
}

const BASTION: &str = "0a9d7c3e-51f2-4b6a-8e0d-3c2b1a0f9e88";

#[test]
fn summary_counts() {
    let import = load_main();
    let s = import.summary();
    assert_eq!(s.total, 12);
    assert_eq!(s.supported, 6);
    assert_eq!(s.review, 4);
    assert_eq!(s.duplicates, 1);
    // Telnet, Serial and the bare number in the array.
    assert_eq!(s.unsupported, 3);
    assert_eq!(s.need_credentials, 2);
    assert_eq!(s.selected, 9);
    assert_eq!(
        import.groups(),
        vec![
            "Production Servers",
            "Database Servers",
            "Development Servers",
            "Backup Servers",
            ""
        ]
    );
}

#[test]
fn fields_are_mapped() {
    let import = load_main();
    let web = &item(&import, "web-01").session;
    assert_eq!(
        (
            web.protocol,
            web.host.as_str(),
            web.username.as_str(),
            web.port
        ),
        (Protocol::Ssh, "203.0.113.10", "deploy", 22)
    );
    assert_eq!(web.group, "Production Servers");
    assert_eq!(
        web.id,
        Uuid::parse_str("6f1c2a8e-0d3b-4f5e-9a71-2b8c4d6e8f01").unwrap()
    );
    assert_eq!(web.connect_timeout_secs, 20);

    let bastion = &item(&import, "bastion").session;
    assert_eq!(
        bastion.id.to_string(),
        BASTION,
        "braces around the uuid are accepted"
    );
    assert_eq!(bastion.port, 2222, "a port written as a string");
    assert_eq!(bastion.auth, AuthMethod::PublicKey);
    assert_eq!(
        bastion.private_key_path.as_deref(),
        Some(Path::new("~/.ssh/id_ed25519"))
    );

    let app = &item(&import, "app-02 (via bastion)").session;
    assert_eq!(app.jump_host, Some(bastion.id));
    assert_eq!(
        (app.proxy.kind, app.proxy.host.as_str(), app.proxy.port),
        (ProxyKind::Socks5, "198.51.100.7", 1080)
    );

    let files = &item(&import, "files").session;
    assert_eq!((files.protocol, files.port), (Protocol::Sftp, 2022));
    assert_eq!(
        item(&import, "pg-primary").session.terminal_type,
        "xterm-256color"
    );
    assert_eq!(
        item(&import, "Local PowerShell").session.protocol,
        Protocol::LocalShell
    );
}

#[test]
fn unknown_fields_are_kept_as_metadata() {
    let import = load_main();
    let web = &item(&import, "web-01").session;
    let meta = &web.extra[METADATA_KEY];
    let fields = &meta["fields"];
    assert_eq!(fields["ssh.x11"], false);
    assert_eq!(fields["session.icon"], "session::square-firebrick");
    assert_eq!(fields["session.tcpKeepAlive"], true);
    assert_eq!(fields["window.timestampFormat"], "HH:mm:ss");
    assert_eq!(meta["protocol"], "SSH");
    assert_eq!(meta["target"], "deploy@203.0.113.10");
    assert_eq!(meta["source"], "user.sessions");
    // Mapped keys are not duplicated in the metadata.
    assert!(fields.get("session.label").is_none());
}

#[test]
fn credentials_are_never_migrated() {
    let import = load_main();
    let web = item(&import, "web-01");
    assert!(web.credentials_dropped);
    assert_eq!(web.session.credential, CredentialState::RequiresInput);
    let files = item(&import, "files");
    assert!(!files.credentials_dropped);
    assert_eq!(files.session.credential, CredentialState::NotStored);

    // The saved-login value appears nowhere in what RustermX would store.
    for it in &import.items {
        let json = serde_json::to_string(&it.session).unwrap();
        assert!(!json.contains("PLACEHOLDER"), "{json}");
        assert!(!json.contains("autoLogin"), "{json}");
    }
    let (bundle, _) = import.to_bundle();
    let json = serde_json::to_string(&bundle).unwrap();
    assert!(!json.contains("PLACEHOLDER"));
}

#[test]
fn review_reasons() {
    let import = load_main();
    let no_proto = item(&import, "no protocol");
    assert!(no_proto.needs_review() && no_proto.importable());
    assert_eq!(no_proto.session.protocol, Protocol::Ssh);
    assert!(no_proto.review[0].contains("SSH was assumed"));

    let bad_port = item(&import, "bad port");
    assert_eq!(bad_port.session.port, 22);
    assert!(bad_port.review[0].contains("70000"));

    let lost = item(&import, "lost jump");
    assert_eq!(lost.session.jump_host, None);
    assert!(lost.review[0].contains("does-not-exist"));
    assert_eq!(lost.review.len(), 1, "reported once");
}

#[test]
fn unsupported_records_can_be_remapped() {
    let mut import = load_main();
    let telnet = import
        .items
        .iter_mut()
        .find(|i| i.session.name == "old switch")
        .unwrap();
    assert!(telnet.unsupported.as_deref().unwrap().contains("Telnet"));
    assert!(!telnet.importable());
    assert!(!telnet.selected);
    telnet.set_protocol(Protocol::Ssh);
    assert!(telnet.importable());
    assert!(telnet.selected, "a remapped record is selected");
    assert_eq!(telnet.session.port, 22, "Telnet's port 23 is replaced");
    assert_eq!(telnet.session.host, "198.51.100.20");
}

#[test]
fn duplicates_against_store_and_file() {
    let mut store = SessionStore::in_memory();
    let mut existing = SessionConfig::new("my web", Protocol::Ssh);
    existing.host = "203.0.113.10".into();
    existing.username = "deploy".into();
    let existing_id = store.add(existing);

    let mut import = windterm::load(&fixture("user.sessions")).unwrap();
    import.mark_duplicates(&store);
    let web = item(&import, "web-01");
    assert_eq!(web.duplicate_of, Some(existing_id));
    assert!(!web.selected, "duplicates start unselected");
    let copy = item(&import, "pg-primary (copy)");
    assert!(copy.duplicate_in_file && !copy.selected);
    assert!(
        !item(&import, "pg-primary").is_duplicate(),
        "the first one is kept"
    );
}

#[test]
fn confirmed_import_lands_in_the_store() {
    let mut import = load_main();
    let mut store = SessionStore::in_memory();
    let (mut themes, _) = ThemeManager::new(None);
    // Leave the bastion out: app-02's jump host can then not be kept.
    import
        .items
        .iter_mut()
        .find(|i| i.session.name == "bastion")
        .unwrap()
        .selected = false;
    let (bundle, warnings) = import.to_bundle();
    assert_eq!(bundle.sessions.len(), 8);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("app-02"));

    let opts = ImportOptions {
        skip_duplicates: false,
        import_themes: false,
        import_settings: false,
    };
    let report = apply_import(&mut store, &mut themes, bundle, opts);
    assert_eq!(report.added, 8);
    assert_eq!(report.needs_credentials, 2);
    assert!(store.groups().contains(&"Production Servers".to_string()));
    let app = store
        .all()
        .iter()
        .find(|s| s.name == "app-02 (via bastion)")
        .unwrap();
    assert_eq!(app.jump_host, None);
    assert!(app.tags.contains(&"windterm".to_string()));
}

#[test]
fn jump_host_survives_import() {
    let import = load_main();
    let mut store = SessionStore::in_memory();
    let (mut themes, _) = ThemeManager::new(None);
    let (bundle, warnings) = import.to_bundle();
    assert!(warnings.is_empty(), "{warnings:?}");
    apply_import(&mut store, &mut themes, bundle, ImportOptions::default());
    let bastion = store.all().iter().find(|s| s.name == "bastion").unwrap();
    let app = store
        .all()
        .iter()
        .find(|s| s.name == "app-02 (via bastion)")
        .unwrap();
    assert_eq!(app.jump_host, Some(bastion.id));
}

#[test]
fn nested_folders_comments_and_trailing_commas() {
    let import = windterm::load(&fixture("nested.json")).unwrap();
    assert_eq!(import.items.len(), 3);
    assert_eq!(import.malformed, 1, "the stray string");
    assert_eq!(item(&import, "redis").session.group, "Production/Databases");
    assert_eq!(item(&import, "lb").session.group, "Production/Edge");
    let top = &item(&import, "top").session;
    assert_eq!(
        (top.protocol, top.port, top.group.as_str()),
        (Protocol::Ftp, 21, "")
    );
}

#[test]
fn invalid_and_foreign_files() {
    match windterm::load(&fixture("invalid.sessions")) {
        Err(WindTermError::Json { line, .. }) => assert_eq!(line, 3),
        other => panic!("expected a JSON error, got {other:?}"),
    }
    assert!(matches!(
        windterm::parse_text(r#"{"servers": [{"host": "x"}]}"#, "other.json"),
        Err(WindTermError::NotWindTerm(_))
    ));
    assert!(matches!(
        windterm::load(&fixture("missing.sessions")),
        Err(WindTermError::NotFound(_))
    ));
    let empty =
        windterm::parse_text(r#"[{"session.label": null, "session.target": null}]"#, "x").unwrap();
    assert_eq!((empty.items.len(), empty.malformed), (0, 1));
}

#[test]
fn format_detection() {
    let wt = parse_lenient(&std::fs::read_to_string(fixture("user.sessions")).unwrap()).unwrap();
    assert_eq!(detect(&wt), SourceFormat::WindTerm);
    let nx =
        parse_lenient(r#"{"format": "rustermx.export", "version": 1, "sessions": []}"#).unwrap();
    assert_eq!(detect(&nx), SourceFormat::RustermX);
    assert_eq!(
        detect(&parse_lenient("[1, 2]").unwrap()),
        SourceFormat::Unknown
    );
}

/// Builds a WindTerm folder layout in a temp dir.
fn profile_layout(root: &Path, under_wind: bool) -> PathBuf {
    let base = if under_wind {
        root.join(".wind")
    } else {
        root.to_path_buf()
    };
    let v10 = base.join("profiles/default.v10/terminal");
    let v9 = base.join("profiles/default.v9/terminal");
    std::fs::create_dir_all(&v10).unwrap();
    std::fs::create_dir_all(&v9).unwrap();
    std::fs::copy(fixture("user.sessions"), v10.join("user.sessions")).unwrap();
    std::fs::copy(fixture("legacy.v9.sessions"), v9.join("user.sessions")).unwrap();
    v10
}

#[test]
fn profile_folders_are_found() {
    for under_wind in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let v10 = profile_layout(dir.path(), under_wind);
        let base = if under_wind {
            dir.path().join(".wind")
        } else {
            dir.path().to_path_buf()
        };
        for pick in [
            dir.path().to_path_buf(),
            base.join("profiles"),
            base.join("profiles/default.v10"),
            v10.clone(),
        ] {
            let files = windterm::locate(&pick).unwrap();
            assert_eq!(files, vec![v10.join("user.sessions")], "picked {pick:?}");
        }
        // The older profile is used only when asked for directly.
        let v9 = windterm::locate(&base.join("profiles/default.v9")).unwrap();
        assert!(v9[0].ends_with("default.v9/terminal/user.sessions"));
    }
}

#[test]
fn user_sessions_d_is_merged() {
    let dir = tempfile::tempdir().unwrap();
    let v10 = profile_layout(dir.path(), false);
    let extra = v10.join("user.sessions.d");
    std::fs::create_dir_all(&extra).unwrap();
    std::fs::copy(fixture("legacy.v9.sessions"), extra.join("team.sessions")).unwrap();
    std::fs::write(extra.join("broken.sessions"), "{ nope").unwrap();
    let import = windterm::load(dir.path()).unwrap();
    assert_eq!(import.files.len(), 3);
    assert_eq!(import.items.len(), 13);
    assert!(import
        .items
        .iter()
        .any(|i| i.session.name == "old-profile-only"));
    assert_eq!(
        import.warnings.len(),
        1,
        "the broken extra file is reported, not fatal"
    );
}
