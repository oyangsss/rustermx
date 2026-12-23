//! RustermX backup format: export, tolerant parsing and import semantics.

use rustermx::core::session::{CredentialState, Protocol, SessionConfig};
use rustermx::core::settings::AppSettings;
use rustermx::session::exporter::{
    apply_import, build_export, duplicate_flags, parse_export, read_export, write_export,
    ExportError, ExportSelection, ImportOptions,
};
use rustermx::session::manager::SessionStore;
use rustermx::themes::manager::ThemeManager;

fn session(name: &str, host: &str, group: &str) -> SessionConfig {
    let mut s = SessionConfig::new(name, Protocol::Ssh);
    s.host = host.into();
    s.group = group.into();
    s
}

#[test]
fn export_never_carries_keyring_credentials() {
    let mut store = SessionStore::in_memory();
    let mut s = session("a", "h", "");
    s.credential = CredentialState::Saved;
    store.add(s);
    let bundle = build_export(&store, &ExportSelection::All, &[], None);
    assert_eq!(
        bundle.sessions[0].credential,
        CredentialState::RequiresInput
    );
    let json = serde_json::to_string(&bundle).unwrap();
    assert!(
        !json.to_lowercase().contains("password\":"),
        "no password field is ever written"
    );
}

#[test]
fn selection_by_group_and_ids() {
    let mut store = SessionStore::in_memory();
    let a = store.add(session("a", "h1", "Prod"));
    store.add(session("b", "h2", "Prod/DB"));
    store.add(session("c", "h3", "Production"));
    let g = build_export(&store, &ExportSelection::Group("Prod".into()), &[], None);
    assert_eq!(g.sessions.len(), 2);
    let one = build_export(&store, &ExportSelection::Sessions(vec![a]), &[], None);
    assert_eq!(one.sessions.len(), 1);
}

#[test]
fn round_trip_through_file_with_themes_and_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = SessionStore::in_memory();
    let bastion = store.add(session("bastion", "b", "Prod"));
    let mut inner = session("inner", "10.0.0.9", "Prod");
    inner.jump_host = Some(bastion);
    store.add(inner);
    let (themes, _) = ThemeManager::new(None);
    let mut custom = themes.get("nord").unwrap().clone();
    custom.id = "custom-x".into();
    custom.name = "X".into();
    let mut settings = AppSettings::defaults();
    settings.terminal.font_size = 18.0;

    let bundle = build_export(&store, &ExportSelection::All, &[custom], Some(&settings));
    let file = dir.path().join("backup.json");
    write_export(&bundle, &file).unwrap();
    let back = read_export(&file).unwrap();
    assert_eq!(back.sessions.len(), 2);
    assert_eq!(back.themes.len(), 1);
    assert_eq!(back.settings.as_ref().unwrap().terminal.font_size, 18.0);

    // Import into an empty store: jump host references are remapped.
    let mut target = SessionStore::in_memory();
    let (mut target_themes, _) = ThemeManager::new(None);
    let report = apply_import(
        &mut target,
        &mut target_themes,
        back,
        ImportOptions {
            skip_duplicates: true,
            import_themes: true,
            import_settings: true,
        },
    );
    assert_eq!(report.added, 2);
    assert_eq!(report.themes_added, 1);
    assert!(report.settings.is_some());
    let inner = target.all().iter().find(|s| s.name == "inner").unwrap();
    let jump = inner.jump_host.unwrap();
    assert_eq!(target.get(jump).unwrap().name, "bastion");
}

#[test]
fn reimport_skips_or_copies_duplicates() {
    let mut store = SessionStore::in_memory();
    store.add(session("a", "h", ""));
    let bundle = build_export(&store, &ExportSelection::All, &[], None);
    assert_eq!(duplicate_flags(&store, &bundle), vec![true]);
    let (mut themes, _) = ThemeManager::new(None);

    let r = apply_import(
        &mut store,
        &mut themes,
        bundle.clone(),
        ImportOptions::default(),
    );
    assert_eq!((r.added, r.duplicates_skipped), (0, 1));
    assert_eq!(store.len(), 1);

    let r = apply_import(
        &mut store,
        &mut themes,
        bundle,
        ImportOptions {
            skip_duplicates: false,
            ..Default::default()
        },
    );
    assert_eq!(r.added, 1);
    assert_eq!(store.len(), 2);
    let ids: std::collections::HashSet<_> = store.all().iter().map(|s| s.id).collect();
    assert_eq!(ids.len(), 2, "copies get fresh ids");
}

#[test]
fn parser_rejects_foreign_and_newer_files_and_tolerates_bad_entries() {
    assert!(matches!(parse_export("[]"), Err(ExportError::NotRustermX)));
    assert!(matches!(
        parse_export(r#"{"format":"other"}"#),
        Err(ExportError::NotRustermX)
    ));
    assert!(matches!(
        parse_export(r#"{"format":"rustermx.export","version":7}"#),
        Err(ExportError::Newer(7))
    ));
    assert!(matches!(parse_export("{"), Err(ExportError::Json(_))));

    let b = parse_export(
        r#"{"format":"rustermx.export","version":1,
            "sessions":[{"name":"ok","host":"h"},{"name":"bad","port":-1}],
            "themes":[{"name":"broken"}],
            "settings":{"terminal":{"font_size":"huge"}}}"#,
    )
    .unwrap();
    assert_eq!(b.sessions.len(), 1);
    assert!(b.themes.is_empty());
    assert!(b.settings.is_none());
    assert_eq!(b.warnings.len(), 3);
}

/// An encrypted export carries saved secrets; they follow the sessions to
/// their new ids on import, and a plain export can never contain them.
#[test]
fn encrypted_export_carries_secrets_to_the_imported_sessions() {
    use rustermx::core::session::SecretKind;
    use rustermx::security::crypto::KdfParams;
    use rustermx::security::{account, SecretString};
    use rustermx::session::exporter::{is_encrypted, open_export, seal_export};

    let mut store = SessionStore::in_memory();
    let mut s = session("database-primary", "10.0.0.5", "Prod");
    s.set_secret_saved(SecretKind::Password, true);
    s.set_secret_saved(SecretKind::Passphrase, true);
    let id = store.add(s);
    store.add(session("plain", "10.0.0.6", "Prod"));

    let mut bundle = build_export(&store, &ExportSelection::All, &[], None);
    // Plain export: secrets are dropped and the file refuses them.
    assert!(bundle.sessions.iter().all(|s| s.saved_secrets.is_empty()));
    bundle.secrets.insert(
        account(id, SecretKind::Password),
        SecretString::new("hunter2-long".into()),
    );
    bundle.secrets.insert(
        account(id, SecretKind::Passphrase),
        SecretString::new("key-phrase".into()),
    );
    let dir = tempfile::tempdir().unwrap();
    assert!(write_export(&bundle, &dir.path().join("plain.json")).is_err());
    assert!(
        !format!("{bundle:?}").contains("hunter2"),
        "Debug is redacted"
    );

    assert!(seal_export(&bundle, "short", KdfParams::TEST).is_err());
    let sealed = seal_export(&bundle, "export passphrase", KdfParams::TEST).unwrap();
    assert!(is_encrypted(&sealed));
    assert!(!sealed.windows(7).any(|w| w == b"hunter2"));
    assert!(
        !sealed.windows(16).any(|w| w == b"database-primary"),
        "names are encrypted too"
    );
    assert!(matches!(
        open_export(&sealed, "wrong passphrase"),
        Err(ExportError::WrongPassphrase)
    ));
    let opened = open_export(&sealed, "export passphrase").unwrap();
    assert_eq!(opened.sessions.len(), 2);
    assert_eq!(opened.secrets.len(), 2);

    // Import (duplicates as copies) into a store where the id is taken: the
    // session gets a new id and its secrets follow it.
    let (mut themes, _) = ThemeManager::new(None);
    let mut target = SessionStore::in_memory();
    let mut clash = session("other", "elsewhere", "");
    clash.id = id;
    target.add(clash);
    let report = apply_import(
        &mut target,
        &mut themes,
        opened,
        ImportOptions {
            skip_duplicates: false,
            import_themes: false,
            import_settings: false,
        },
    );
    assert_eq!(report.added, 2);
    assert_eq!(report.secrets.len(), 2);
    let new_id = target
        .all()
        .iter()
        .find(|s| s.name == "database-primary")
        .map(|s| s.id)
        .unwrap();
    assert_ne!(new_id, id);
    assert!(report.secrets.iter().all(|(i, _, _)| *i == new_id));
    let pw = report
        .secrets
        .iter()
        .find(|(_, k, _)| *k == SecretKind::Password)
        .unwrap();
    assert_eq!(pw.2.as_str(), "hunter2-long");
    assert_eq!(report.needs_credentials, 0);
}

#[test]
fn plain_import_ignores_secrets_in_the_file() {
    let store = {
        let mut s = SessionStore::in_memory();
        s.add(session("a", "h", ""));
        s
    };
    let bundle = build_export(&store, &ExportSelection::All, &[], None);
    let mut json: serde_json::Value = serde_json::to_value(&bundle).unwrap();
    let id = bundle.sessions[0].id;
    json["secrets"] = serde_json::json!({ format!("{id}/password"): "sneaky" });
    let parsed = parse_export(&json.to_string()).unwrap();
    assert!(parsed.secrets.is_empty());
}

#[test]
fn saved_secret_marks_survive_edits_and_not_duplicates() {
    use rustermx::core::session::SecretKind;
    let mut store = SessionStore::in_memory();
    let id = store.add(session("a", "h", ""));
    // The editor's draft was taken before a connection saved a password.
    let draft = store.get(id).unwrap().clone();
    assert!(store.set_secret_saved(id, SecretKind::Password, true));
    let mut edited = draft;
    edited.host = "new-host".into();
    store.update(edited);
    let s = store.get(id).unwrap();
    assert!(s.saved_secrets.contains(&SecretKind::Password));
    assert_eq!(s.credential, CredentialState::Saved);
    assert_eq!(s.host, "new-host");

    let copy = store.duplicate(id).unwrap();
    let c = store.get(copy).unwrap();
    assert!(c.saved_secrets.is_empty());
    assert_eq!(c.credential, CredentialState::NotStored);

    store.set_secret_saved(id, SecretKind::Password, false);
    assert_eq!(
        store.get(id).unwrap().credential,
        CredentialState::NotStored
    );
}

#[test]
fn files_written_as_nexterm_still_open() {
    use rustermx::core::snippets::SnippetStore;
    use rustermx::session::importers::{detect, SourceFormat};
    use rustermx::session::manager::SessionStore;
    let session = r#"{"name":"a","protocol":"ssh","host":"h","theme":"nexterm-dark"}"#;
    let export = format!(r#"{{"format":"nexterm.export","version":1,"sessions":[{session}]}}"#);
    assert_eq!(parse_export(&export).unwrap().sessions.len(), 1);
    let root = serde_json::from_str(&export).unwrap();
    assert_eq!(detect(&root), SourceFormat::RustermX);
    let sessions = export.replace("nexterm.export", "nexterm.sessions");
    let (list, _, skipped) = SessionStore::parse(&sessions).unwrap();
    assert_eq!((list.len(), skipped), (1, 0));
    // Its theme is the one that now has another id.
    let (themes, _) = rustermx::themes::manager::ThemeManager::new(None);
    let id = list[0].theme.as_deref().unwrap();
    assert_eq!(themes.get(id).unwrap().id, "rustermx-dark");
    // One kind of file is not taken for another, nor any other program's.
    assert!(SessionStore::parse(&export).is_err());
    assert!(parse_export(&export.replace("nexterm.", "other.")).is_err());

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("snippets.json");
    std::fs::write(
        &file,
        r#"{"format":"nexterm.snippets","version":1,"snippets":[{"name":"n","command":"c"}]}"#,
    )
    .unwrap();
    let (snippets, warnings) = SnippetStore::load(&file);
    assert_eq!((snippets.all().len(), warnings.len()), (1, 0));
}
