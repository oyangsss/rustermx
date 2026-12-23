//! OpenSSH client configuration (`~/.ssh/config`) importer.
//!
//! Every `Host` name without wildcards becomes a session. Its settings are
//! collected the way `ssh` does it: all blocks that match the name are read
//! from top to bottom and the first value of each option wins. `Include` is
//! followed. `Match` blocks (other than `Match all`) depend on the moment of
//! connecting and are skipped with a warning.
//!
//! The result uses the same preview as the WindTerm importer.

use super::windterm::{ImportItem, WindTermImport};
use crate::core::forward::{ForwardKind, PortForward};
use crate::core::session::{AuthMethod, Protocol, SessionConfig};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Group the imported sessions are put in.
pub const GROUP: &str = "SSH config";

const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_INCLUDE_DEPTH: usize = 16;
const MAX_FILES: usize = 256;

#[derive(Debug, thiserror::Error)]
pub enum SshConfigError {
    #[error("could not read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{0} is too large to be an SSH configuration")]
    TooLarge(String),
    #[error("{0} has no Host entry with a plain name")]
    NoHosts(String),
}

/// `~/.ssh/config`, if there is one.
pub fn default_path() -> Option<PathBuf> {
    let p = directories::BaseDirs::new()?
        .home_dir()
        .join(".ssh")
        .join("config");
    p.is_file().then_some(p)
}

/// `true` if the text has a `Host` line.
pub fn looks_like_ssh_config(text: &str) -> bool {
    text.lines()
        .filter_map(split_line)
        .any(|(k, v)| k == "host" && !v.is_empty())
}

/// Options that apply to hosts matching every pattern list in `conds`.
struct Block {
    conds: Vec<Vec<String>>,
    options: Vec<(String, Vec<String>)>,
}

impl Block {
    fn matches(&self, host: &str) -> bool {
        self.conds.iter().all(|c| pattern_list(c, host))
    }
}

/// A pattern list matches if a pattern does and no negated one does.
fn pattern_list(patterns: &[String], host: &str) -> bool {
    let mut yes = false;
    for p in patterns {
        match p.strip_prefix('!') {
            Some(p) if wildcard(p, host) => return false,
            Some(_) => {}
            None => yes |= wildcard(p, host),
        }
    }
    yes
}

/// `*` stands for any text, `?` for one character.
fn wildcard(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut i, mut j) = (0, 0);
    let mut star = None;
    while j < t.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((si, sj + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// Keyword (lower case) and arguments of a line; `None` for blanks and
/// comments.
fn split_line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim().trim_start_matches('\u{feff}');
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let (key, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in rest.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '#' if !quoted && !started => break,
            c if c.is_whitespace() && !quoted => {
                if started {
                    args.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            c => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        args.push(cur);
    }
    Some((key.to_ascii_lowercase(), args))
}

struct Reader {
    home: PathBuf,
    /// Folder relative `Include` paths start from.
    base: PathBuf,
    blocks: Vec<Block>,
    aliases: Vec<String>,
    files: Vec<PathBuf>,
    warnings: Vec<String>,
}

impl Reader {
    fn read(
        &mut self,
        path: &Path,
        conds: &[Vec<String>],
        depth: usize,
    ) -> Result<(), SshConfigError> {
        let shown = path.display().to_string();
        let io = |source| SshConfigError::Io {
            path: shown.clone(),
            source,
        };
        if std::fs::metadata(path).map_err(io)?.len() > MAX_FILE_BYTES {
            return Err(SshConfigError::TooLarge(shown));
        }
        let bytes = std::fs::read(path).map_err(io)?;
        self.files.push(path.to_path_buf());
        self.text(&String::from_utf8_lossy(&bytes), conds, depth);
        Ok(())
    }

    fn text(&mut self, text: &str, outer: &[Vec<String>], depth: usize) {
        let block = |conds: Vec<Vec<String>>| Block {
            conds,
            options: Vec::new(),
        };
        // `None`: inside a Match block that is skipped.
        let mut current = Some(block(outer.to_vec()));
        for (key, args) in text.lines().filter_map(split_line) {
            match key.as_str() {
                "host" => {
                    self.blocks.extend(current.take());
                    for a in &args {
                        let plain = !a.contains(['*', '?']) && !a.starts_with('!');
                        if plain
                            && outer.iter().all(|c| pattern_list(c, a))
                            && !self.aliases.contains(a)
                        {
                            self.aliases.push(a.clone());
                        }
                    }
                    let mut conds = outer.to_vec();
                    conds.push(args);
                    current = Some(block(conds));
                }
                "match" => {
                    self.blocks.extend(current.take());
                    if args.len() == 1 && args[0].eq_ignore_ascii_case("all") {
                        current = Some(block(outer.to_vec()));
                    } else {
                        self.warnings.push(format!(
                            "“Match {}” depends on the connection and was skipped.",
                            args.join(" ")
                        ));
                    }
                }
                "include" => {
                    let Some(b) = current.take() else { continue };
                    let conds = b.conds.clone();
                    self.blocks.push(b);
                    for a in &args {
                        self.include(a, &conds, depth);
                    }
                    current = Some(block(conds));
                }
                _ => {
                    if let Some(b) = &mut current {
                        b.options.push((key, args));
                    }
                }
            }
        }
        self.blocks.extend(current);
    }

    fn include(&mut self, pattern: &str, conds: &[Vec<String>], depth: usize) {
        if depth >= MAX_INCLUDE_DEPTH || self.files.len() >= MAX_FILES {
            self.warnings
                .push(format!("Too many includes; “{pattern}” was skipped."));
            return;
        }
        let path = self.expand(pattern);
        let path = if path.is_absolute() {
            path
        } else {
            self.base.join(path)
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut found = Vec::new();
        if name.contains(['*', '?']) {
            if let Some(rd) = path.parent().and_then(|d| std::fs::read_dir(d).ok()) {
                found.extend(
                    rd.flatten()
                        .filter(|e| {
                            let n = e.file_name().to_string_lossy().into_owned();
                            wildcard(&name, &n) && (!n.starts_with('.') || name.starts_with('.'))
                        })
                        .map(|e| e.path())
                        .filter(|p| p.is_file()),
                );
                found.sort();
            }
        } else if path.is_file() {
            found.push(path);
        }
        // A pattern without files is normal, as in ssh.
        for f in found {
            if let Err(e) = self.read(&f, conds, depth + 1) {
                self.warnings.push(e.to_string());
            }
        }
    }

    fn expand(&self, path: &str) -> PathBuf {
        match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
            Some(rest) => self.home.join(rest),
            None => PathBuf::from(path),
        }
    }

    /// Every option that applies to `host`, in order.
    fn options(&self, host: &str) -> Vec<(&str, &[String])> {
        self.blocks
            .iter()
            .filter(|b| b.matches(host))
            .flat_map(|b| b.options.iter())
            .map(|(k, v)| (k.as_str(), v.as_slice()))
            .collect()
    }
}

/// Reads `path` and the files it includes.
pub fn load(path: &Path) -> Result<WindTermImport, SshConfigError> {
    let home = directories::BaseDirs::new()
        .map(|d| d.home_dir().to_path_buf())
        .unwrap_or_default();
    load_with_home(path, home)
}

/// [`load`] with the folder `~` stands for.
pub fn load_with_home(path: &Path, home: PathBuf) -> Result<WindTermImport, SshConfigError> {
    let mut r = Reader {
        base: path.parent().unwrap_or(Path::new("")).to_path_buf(),
        home,
        blocks: Vec::new(),
        aliases: Vec::new(),
        files: Vec::new(),
        warnings: Vec::new(),
    };
    r.read(path, &[], 0)?;
    if r.aliases.is_empty() {
        return Err(SshConfigError::NoHosts(path.display().to_string()));
    }
    let mut jumps = Vec::new();
    let mut items = Vec::new();
    for alias in &r.aliases {
        let (item, jump) = convert(&r, alias);
        items.push(item);
        jumps.push(jump);
    }
    resolve_jumps(&mut items, jumps);
    Ok(WindTermImport {
        files: r.files,
        items,
        malformed: 0,
        warnings: r.warnings,
    })
}

fn local_user() -> String {
    ["USER", "USERNAME"]
        .iter()
        .find_map(|v| std::env::var(v).ok())
        .unwrap_or_default()
}

/// Replaces the `%` tokens that are known without connecting.
fn tokens(s: &str, home: &Path, alias: &str, host: &str, user: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('%') => out.push('%'),
            Some('h') => out.push_str(host),
            Some('n') => out.push_str(alias),
            Some('r') => out.push_str(user),
            Some('u') => out.push_str(&local_user()),
            Some('d') => out.push_str(&home.to_string_lossy()),
            Some(o) => {
                out.push('%');
                out.push(o);
            }
            None => out.push('%'),
        }
    }
    out
}

fn convert(r: &Reader, alias: &str) -> (ImportItem, Option<String>) {
    let options = r.options(alias);
    let first = |key: &str| {
        options
            .iter()
            .find(|(k, v)| *k == key && !v.is_empty())
            .map(|(_, v)| *v)
    };
    let word = |key: &str| first(key).map(|v| v[0].as_str());
    let mut review = Vec::new();
    let mut s = SessionConfig::new(alias, Protocol::Ssh);
    s.group = GROUP.into();
    s.host = word("hostname")
        .map(|h| tokens(h, &r.home, alias, alias, ""))
        .unwrap_or_else(|| alias.to_string());
    s.username = word("user").map(str::to_string).unwrap_or_else(local_user);
    if let Some(p) = word("port") {
        match p.parse::<u16>() {
            Ok(n) if n > 0 => s.port = n,
            _ => review.push(format!("Port “{p}” is not valid; 22 is used.")),
        }
    }
    if let Some(n) = word("serveraliveinterval").and_then(seconds) {
        // 0 switches it off, as in ssh.
        s.keepalive_secs = n.min(3600);
    }
    if let Some(n) = word("connecttimeout").and_then(seconds).filter(|n| *n > 0) {
        s.connect_timeout_secs = n.min(300);
    }
    if let Some(c) = first("remotecommand").filter(|c| !c[0].eq_ignore_ascii_case("none")) {
        s.startup_command = c.join(" ");
    }
    identity(r, alias, &options, &mut s, &mut review);
    for (k, v) in &options {
        let parsed = match *k {
            "localforward" => forward(ForwardKind::Local, v),
            "remoteforward" => forward(ForwardKind::Remote, v),
            "dynamicforward" => forward(ForwardKind::Dynamic, v),
            _ => continue,
        };
        match parsed {
            Some(f) => s.forwards.push(f),
            None => review.push(format!(
                "This port forwarding was not taken over: {}",
                v.join(" ")
            )),
        }
    }
    let jump = word("proxyjump").filter(|j| !j.eq_ignore_ascii_case("none"));
    if jump.is_none() {
        if let Some(c) = first("proxycommand").filter(|c| !c[0].eq_ignore_ascii_case("none")) {
            review.push(format!(
                "ProxyCommand is not supported; set a jump host or proxy instead ({}).",
                c.join(" ")
            ));
        }
    }
    (item(s, review), jump.map(str::to_string))
}

fn item(session: SessionConfig, review: Vec<String>) -> ImportItem {
    ImportItem {
        session,
        source_protocol: "SSH".into(),
        unsupported: None,
        review,
        credentials_dropped: false,
        duplicate_of: None,
        duplicate_in_file: false,
        jump_ref: None,
        selected: false,
        edited: false,
    }
}

/// Seconds, or a time such as `5m`.
fn seconds(s: &str) -> Option<u32> {
    let (n, unit) = match s.char_indices().last()? {
        (i, 's' | 'S') => (&s[..i], 1),
        (i, 'm' | 'M') => (&s[..i], 60),
        (i, 'h' | 'H') => (&s[..i], 3600),
        _ => (s, 1),
    };
    n.parse::<u32>().ok()?.checked_mul(unit)
}

/// Chooses the login method: the first key file that exists, a standard key
/// in `~/.ssh`, else the password.
fn identity(
    r: &Reader,
    alias: &str,
    options: &[(&str, &[String])],
    s: &mut SessionConfig,
    review: &mut Vec<String>,
) {
    let files: Vec<PathBuf> = options
        .iter()
        .filter(|(k, v)| *k == "identityfile" && !v.is_empty())
        .map(|(_, v)| v[0].as_str())
        .filter(|f| !f.eq_ignore_ascii_case("none"))
        .map(|f| r.expand(&tokens(f, &r.home, alias, &s.host, &s.username)))
        .collect();
    if let Some(f) = files.iter().find(|f| f.is_file()) {
        if f.extension().is_some_and(|e| e == "pub") {
            // A public key names a key held by the agent.
            s.auth = AuthMethod::Agent;
        } else {
            s.auth = AuthMethod::PublicKey;
            s.private_key_path = Some(f.clone());
        }
    } else if let Some(f) = files.first() {
        review.push(format!("The key file {} does not exist.", f.display()));
        s.auth = AuthMethod::PublicKey;
        s.private_key_path = Some(f.clone());
    } else if let Some(f) = ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|n| r.home.join(".ssh").join(n))
        .find(|f| f.is_file())
    {
        s.auth = AuthMethod::PublicKey;
        s.private_key_path = Some(f);
    }
}

/// `[address:]port` or `port`, with IPv6 in brackets.
fn split_address(s: &str) -> Option<(Option<String>, u16)> {
    match s.rsplit_once([':', '/']) {
        Some((h, p)) => {
            let h = h.trim_start_matches('[').trim_end_matches(']');
            Some((Some(h.to_string()), p.parse().ok()?))
        }
        None => Some((None, s.parse().ok()?)),
    }
}

fn forward(kind: ForwardKind, args: &[String]) -> Option<PortForward> {
    let (bind, listen_port) = split_address(args.first()?)?;
    let mut f = PortForward {
        kind,
        listen_port,
        ..Default::default()
    };
    if let Some(b) = bind {
        f.bind = if b.is_empty() { "*".into() } else { b };
    }
    if kind != ForwardKind::Dynamic {
        let (host, port) = split_address(args.get(1)?)?;
        f.host = host?;
        f.port = port;
    }
    f.problem().is_none().then_some(f)
}

/// `[user@]host[:port]` or `ssh://…` of a ProxyJump.
fn parse_hop(s: &str) -> (Option<String>, String, Option<u16>) {
    let s = s.strip_prefix("ssh://").unwrap_or(s).trim_end_matches('/');
    let (user, rest) = match s.rsplit_once('@') {
        Some((u, r)) => (Some(u.to_string()), r),
        None => (None, s),
    };
    if let Some(r) = rest.strip_prefix('[') {
        if let Some((h, p)) = r.split_once(']') {
            return (
                user,
                h.to_string(),
                p.strip_prefix(':').and_then(|p| p.parse().ok()),
            );
        }
    }
    match rest.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') && p.parse::<u16>().is_ok() => {
            (user, h.to_string(), p.parse().ok())
        }
        _ => (user, rest.to_string(), None),
    }
}

/// Points each session at its jump host: another session of the file, or a
/// new one for a host that only appears in `ProxyJump`.
fn resolve_jumps(items: &mut Vec<ImportItem>, jumps: Vec<Option<String>>) {
    let named: HashMap<String, Uuid> = items
        .iter()
        .map(|i| (i.session.name.clone(), i.session.id))
        .collect();
    let mut made: HashMap<String, Uuid> = HashMap::new();
    for (i, jump) in jumps.into_iter().enumerate() {
        let Some(jump) = jump else { continue };
        let mut previous: Option<Uuid> = None;
        let mut path = String::new();
        for hop in jump.split(',').map(str::trim).filter(|h| !h.is_empty()) {
            if !path.is_empty() {
                path.push(',');
            }
            path.push_str(hop);
            let (user, host, port) = parse_hop(hop);
            // Reached another way than its own entry says: a separate session.
            let as_is = user.is_none() && port.is_none() && previous.is_none();
            let known = named.get(&host).copied().filter(|_| as_is);
            let id = match known.or_else(|| made.get(&path).copied()) {
                Some(id) => id,
                None => {
                    // Start from the entry of that name, if there is one.
                    let mut s = match items.iter().find(|i| i.session.name == host) {
                        Some(base) => {
                            let mut s = base.session.clone();
                            s.id = Uuid::new_v4();
                            s.forwards.clear();
                            s.startup_command.clear();
                            s
                        }
                        None => {
                            let base = &items[i].session;
                            let mut s = SessionConfig::new("", Protocol::Ssh);
                            s.group = GROUP.into();
                            s.host = host.clone();
                            s.username = local_user();
                            s.auth = base.auth;
                            s.private_key_path = base.private_key_path.clone();
                            s
                        }
                    };
                    s.name = if previous.is_some() {
                        format!("{hop} (jump host, hop {})", path.split(',').count())
                    } else {
                        format!("{hop} (jump host)")
                    };
                    if let Some(u) = user {
                        s.username = u;
                    }
                    if let Some(p) = port {
                        s.port = p;
                    }
                    if previous.is_some() {
                        s.jump_host = previous;
                    }
                    let id = s.id;
                    made.insert(path.clone(), id);
                    items.push(item(s, Vec::new()));
                    id
                }
            };
            previous = Some(id);
        }
        items[i].session.jump_host = previous;
        items[i].jump_ref = Some(jump);
    }
    break_loops(items);
}

/// `Host *` with a ProxyJump also applies to the jump host itself.
fn break_loops(items: &mut [ImportItem]) {
    for i in 0..items.len() {
        let start = items[i].session.id;
        let mut seen = vec![start];
        let mut at = items[i].session.jump_host;
        while let Some(id) = at {
            if seen.contains(&id) {
                if id == start {
                    items[i].session.jump_host = None;
                    items[i]
                        .review
                        .push("Its jump host led back to itself; it now connects directly.".into());
                }
                break;
            }
            seen.push(id);
            at = items
                .iter()
                .find(|o| o.session.id == id)
                .and_then(|o| o.session.jump_host);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn import(files: &[(&str, &str)]) -> WindTermImport {
        let dir = tempfile::tempdir().unwrap();
        let ssh = dir.path().join(".ssh");
        for (name, text) in files {
            let p = ssh.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        load_with_home(&ssh.join("config"), dir.path().to_path_buf()).unwrap()
    }

    fn get<'a>(im: &'a WindTermImport, name: &str) -> &'a ImportItem {
        im.items.iter().find(|i| i.session.name == name).unwrap()
    }

    #[test]
    fn the_first_value_wins_and_wildcards_fill_in() {
        let im = import(&[(
            "config",
            "Host web\n  HostName 10.0.0.5\n  User=deploy\n  Port 2222\n\
             Host *.lan\n  User nobody\n\
             Host nas.lan # note\n\tHostName \"nas.home\"\n\
             Host * !web\n  Port 22\n  ServerAliveInterval 1m\n  ConnectTimeout 5\n",
        )]);
        let names: Vec<&str> = im.items.iter().map(|i| i.session.name.as_str()).collect();
        assert_eq!(names, ["web", "nas.lan"]);
        let web = &get(&im, "web").session;
        assert_eq!(web.endpoint(), "deploy@10.0.0.5:2222");
        assert_eq!(web.keepalive_secs, 30);
        let nas = &get(&im, "nas.lan").session;
        assert_eq!(nas.endpoint(), "nobody@nas.home");
        assert_eq!((nas.keepalive_secs, nas.connect_timeout_secs), (60, 5));
    }

    #[test]
    fn key_files_choose_the_login_method() {
        let im = import(&[
            (
                "config",
                "Host a\n  IdentityFile ~/.ssh/missing\n  IdentityFile ~/.ssh/%n_key\n\
                 Host b\n  IdentityFile ~/.ssh/missing\n\
                 Host c\n",
            ),
            ("a_key", "x"),
        ]);
        let a = &get(&im, "a").session;
        assert_eq!(a.auth, AuthMethod::PublicKey);
        assert!(a.private_key_path.as_ref().unwrap().ends_with("a_key"));
        assert!(get(&im, "b").needs_review());
        assert_eq!(get(&im, "c").session.auth, AuthMethod::Password);
    }

    #[test]
    fn includes_are_followed_within_their_block() {
        let im = import(&[
            (
                "config",
                "Include conf.d/*.conf\nHost x\n  Include only-x\nHost y\n",
            ),
            ("conf.d/b.conf", "Host two\n  User second\n"),
            ("conf.d/a.conf", "Host one\n  User first\n"),
            ("only-x", "User ex\n"),
        ]);
        let names: Vec<&str> = im.items.iter().map(|i| i.session.name.as_str()).collect();
        assert_eq!(names, ["one", "two", "x", "y"]);
        assert_eq!(get(&im, "x").session.username, "ex");
        assert_ne!(get(&im, "y").session.username, "ex");
        assert_eq!(im.files.len(), 4);
    }

    #[test]
    fn a_file_including_itself_ends() {
        let im = import(&[("config", "Host a\nInclude config\n")]);
        assert_eq!(im.items.len(), 1);
        assert!(!im.warnings.is_empty());
    }

    #[test]
    fn jump_hosts_become_sessions() {
        let im = import(&[(
            "config",
            "Host bastion\n  HostName b.example.com\n  User ops\n\
             Host db\n  ProxyJump bastion\n\
             Host deep\n  ProxyJump bastion,root@inner:2200\n\
             Host out\n  ProxyJump none\n",
        )]);
        let bastion = get(&im, "bastion").session.id;
        assert_eq!(get(&im, "db").session.jump_host, Some(bastion));
        assert_eq!(get(&im, "out").session.jump_host, None);
        let inner_id = get(&im, "deep").session.jump_host.unwrap();
        let inner = im.items.iter().find(|i| i.session.id == inner_id).unwrap();
        assert_eq!(inner.session.endpoint(), "root@inner:2200");
        assert_eq!(inner.session.jump_host, Some(bastion));
    }

    #[test]
    fn a_jump_host_for_everything_does_not_loop() {
        let im = import(&[("config", "Host gate\nHost app\nHost *\n  ProxyJump gate\n")]);
        let gate = get(&im, "gate");
        assert_eq!(gate.session.jump_host, None);
        assert!(gate.needs_review());
        assert_eq!(get(&im, "app").session.jump_host, Some(gate.session.id));
    }

    #[test]
    fn port_forwardings_are_taken_over() {
        let im = import(&[(
            "config",
            "Host a\n  LocalForward 8080 db.internal:5432\n  LocalForward *:81 [::1]:80\n\
             RemoteForward 9000 localhost:3000\n  DynamicForward 1080\n  LocalForward /tmp/s /tmp/t\n",
        )]);
        let a = get(&im, "a");
        let got: Vec<(String, String)> = a
            .session
            .forwards
            .iter()
            .map(|f| (f.listen(), f.target()))
            .collect();
        let want = [
            ("127.0.0.1:8080", "db.internal:5432"),
            ("0.0.0.0:81", "[::1]:80"),
            ("127.0.0.1:9000", "localhost:3000"),
            ("127.0.0.1:1080", "SOCKS5"),
        ];
        assert_eq!(got, want.map(|(a, b)| (a.to_string(), b.to_string())));
        assert_eq!(a.review.len(), 1);
    }

    #[test]
    fn unsupported_parts_are_reported() {
        let im = import(&[(
            "config",
            "Host a\n  ProxyCommand nc %h %p\nMatch host x exec true\n  User wrong\nMatch all\n  Port 99\n",
        )]);
        let a = get(&im, "a");
        assert!(a.needs_review());
        assert_ne!(a.session.username, "wrong");
        assert_eq!(a.session.port, 99);
        assert_eq!(im.warnings.len(), 1);
    }

    #[test]
    fn detection_needs_a_host_line() {
        assert!(looks_like_ssh_config("# x\n host web\n"));
        assert!(!looks_like_ssh_config("hostname web\n{\"a\":1}"));
    }
}
