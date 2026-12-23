//! Saved-session store: CRUD, groups, search, persistence and tolerance.

use rustermx::core::session::{Protocol, SessionConfig};
use rustermx::session::manager::{SessionSort, SessionStore};

fn session(name: &str, host: &str, group: &str) -> SessionConfig {
    let mut s = SessionConfig::new(name, Protocol::Ssh);
    s.host = host.into();
    s.username = "root".into();
    s.group = group.into();
    s
}

#[test]
fn crud_and_persistence_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.json");
    let (mut store, warnings) = SessionStore::load(&path);
    assert!(warnings.is_empty());
    assert!(store.is_empty());

    let a = store.add(session("Web", "10.0.0.1", "Prod/Web"));
    let b = store.add(session("DB", "10.0.0.2", "Prod/DB"));
    store.add_group("Staging");
    assert!(store.rename(a, "Web 01"));
    assert!(store.toggle_favorite(b));
    let c = store.duplicate(a).unwrap();
    assert_eq!(store.get(c).unwrap().name, "Web 01 (copy)");
    assert!(!store.get(c).unwrap().favorite);
    assert!(store.is_dirty());
    store.save().unwrap();
    assert!(!store.is_dirty());

    let (loaded, warnings) = SessionStore::load(&path);
    assert!(warnings.is_empty());
    assert_eq!(loaded.len(), 3);
    assert_eq!(loaded.get(a).unwrap().name, "Web 01");
    assert!(loaded.get(b).unwrap().favorite);
    assert!(
        loaded.groups().contains(&"Staging".to_string()),
        "empty groups persist"
    );
}

#[test]
fn group_tree_rename_and_delete() {
    let mut store = SessionStore::in_memory();
    let web = store.add(session("Web", "h1", "Prod/Web"));
    let db = store.add(session("DB", "h2", "Prod/DB"));
    let other = store.add(session("Other", "h3", "Production"));
    assert_eq!(store.child_groups(""), vec!["Prod", "Production"]);
    assert_eq!(store.child_groups("Prod"), vec!["Prod/DB", "Prod/Web"]);
    assert_eq!(
        store.count_within("Prod"),
        2,
        "prefix match must respect '/'"
    );

    assert!(store.rename_group("Prod", "Live"));
    assert_eq!(store.get(web).unwrap().group, "Live/Web");
    assert_eq!(store.get(db).unwrap().group, "Live/DB");
    assert_eq!(store.get(other).unwrap().group, "Production");
    assert!(
        !store.rename_group("Live", "Live/Inner"),
        "cannot move a group into itself"
    );

    assert!(store.delete_group("Live"));
    assert_eq!(store.get(web).unwrap().group, "Web");
    assert_eq!(store.get(db).unwrap().group, "DB");
    assert_eq!(store.len(), 3, "deleting a group never deletes sessions");
}

#[test]
fn search_and_sort() {
    let mut store = SessionStore::in_memory();
    store.add(session("beta", "b.example.com", ""));
    store.add(session("Alpha", "a.example.com", ""));
    let mut tagged = session("gamma", "c.example.com", "");
    tagged.tags = vec!["nginx".into()];
    store.add(tagged);

    let names: Vec<_> = store
        .sessions_in("", SessionSort::Name)
        .iter()
        .map(|s| s.name.clone())
        .collect();
    assert_eq!(names, ["Alpha", "beta", "gamma"]);
    assert_eq!(store.search("nginx", SessionSort::Name).len(), 1);
    assert_eq!(store.search("example", SessionSort::Name).len(), 3);
    assert_eq!(store.search("example beta", SessionSort::Name).len(), 1);
}

#[test]
fn duplicate_detection_and_jump_host_cleanup() {
    let mut store = SessionStore::in_memory();
    let bastion = store.add(session("Bastion", "bastion", ""));
    let mut inner = session("Inner", "10.1.1.1", "");
    inner.jump_host = Some(bastion);
    let inner = store.add(inner);

    let probe = session("Same host", "BASTION", "");
    assert_eq!(
        store.find_duplicate(&probe),
        Some(bastion),
        "host match is case-insensitive"
    );

    store.remove(bastion);
    assert_eq!(store.get(inner).unwrap().jump_host, None);
}

#[test]
fn tolerant_loading() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.json");
    // One good entry, one with a wrong type, unknown fields, missing fields.
    std::fs::write(
        &path,
        r#"{"format":"rustermx.sessions","version":1,"sessions":[
            {"name":"ok","host":"h","from_the_future":true},
            {"name":"bad","port":"not a number"}
        ]}"#,
    )
    .unwrap();
    let (store, warnings) = SessionStore::load(&path);
    assert_eq!(store.len(), 1);
    assert_eq!(warnings.len(), 1);
    let s = &store.all()[0];
    assert_eq!(s.port, 22);
    assert!(s.extra.contains_key("from_the_future"));
}

#[test]
fn corrupt_file_is_quarantined_not_lost() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.json");
    std::fs::write(&path, "{ this is not json").unwrap();
    let (store, warnings) = SessionStore::load(&path);
    assert!(store.is_empty());
    assert_eq!(warnings.len(), 1);
    let kept = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| e.file_name().to_string_lossy().contains(".corrupt-"));
    assert!(kept, "the unreadable file is kept aside");
}

#[test]
fn missing_port_uses_protocol_default() {
    let (sessions, _, _) = SessionStore::parse(
        r#"[{"name":"f","protocol":"ftp","host":"h"},
            {"name":"i","protocol":"ftps_implicit","host":"h"},
            {"name":"s","host":"h","port":2200}]"#,
    )
    .unwrap();
    let ports: Vec<u16> = sessions.iter().map(|s| s.port).collect();
    assert_eq!(ports, [21, 990, 2200]);
}

#[test]
fn newer_format_is_refused() {
    let r = SessionStore::parse(r#"{"format":"rustermx.sessions","version":99,"sessions":[]}"#);
    assert!(r.is_err());
}
