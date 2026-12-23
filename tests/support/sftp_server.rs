//! A small SFTP server over a local folder, used by the integration tests
//! and the dev server (`examples/dev_ssh_server.rs` includes this file).
//!
//! SFTP paths are rooted at the folder: `/` is the folder itself and `..`
//! cannot climb out of it. Permissions set with chmod are remembered in
//! memory (Windows has no Unix modes to store them in).

use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, Status, StatusCode, Version,
};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

enum Open {
    File(std::fs::File, PathBuf),
    /// Listing not yet sent (`None` once it has been).
    Dir(Option<Vec<File>>),
}

pub struct FsSftp {
    root: PathBuf,
    handles: HashMap<String, Open>,
    next: u64,
    /// chmod results, shared by all connections to the same server.
    modes: Arc<Mutex<HashMap<PathBuf, u32>>>,
}

impl FsSftp {
    pub fn new(root: PathBuf, modes: Arc<Mutex<HashMap<PathBuf, u32>>>) -> Self {
        Self {
            root,
            handles: HashMap::new(),
            next: 1,
            modes,
        }
    }

    /// Normalises an SFTP path to `/a/b` form (relative paths start at `/`).
    fn normalize(path: &str) -> String {
        let mut parts: Vec<&str> = Vec::new();
        for p in path.split('/') {
            match p {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                p => parts.push(p),
            }
        }
        format!("/{}", parts.join("/"))
    }

    fn local(&self, path: &str) -> PathBuf {
        let norm = Self::normalize(path);
        norm.split('/')
            .filter(|s| !s.is_empty())
            .fold(self.root.clone(), |p, s| p.join(s))
    }

    fn attrs(&self, local: &Path, meta: &std::fs::Metadata) -> FileAttributes {
        let mut a = FileAttributes::from(meta);
        let saved = self.modes.lock().unwrap().get(local).copied();
        let default = if meta.is_dir() { 0o755 } else { 0o644 };
        let mode = saved.unwrap_or(default);
        let kind = a.permissions.unwrap_or(0) & !0o7777;
        a.permissions = Some(kind | mode);
        a
    }

    fn handle(&mut self, open: Open) -> String {
        let h = format!("h{}", self.next);
        self.next += 1;
        self.handles.insert(h.clone(), open);
        h
    }
}

fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".into(),
        language_tag: "en-US".into(),
    }
}

fn io(e: std::io::Error) -> StatusCode {
    match e.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

impl russh_sftp::server::Handler for FsSftp {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        _version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, Self::Error> {
        Ok(Version::new())
    }

    async fn open(
        &mut self,
        id: u32,
        filename: String,
        pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        let path = self.local(&filename);
        let f = std::fs::OpenOptions::new()
            .read(pflags.contains(OpenFlags::READ))
            .write(pflags.contains(OpenFlags::WRITE) || pflags.contains(OpenFlags::APPEND))
            .append(pflags.contains(OpenFlags::APPEND))
            .create(pflags.contains(OpenFlags::CREATE) && !pflags.contains(OpenFlags::EXCLUDE))
            .create_new(pflags.contains(OpenFlags::EXCLUDE))
            .truncate(pflags.contains(OpenFlags::TRUNCATE))
            .open(&path)
            .map_err(io)?;
        let handle = self.handle(Open::File(f, path)).into();
        Ok(Handle { id, handle })
    }

    async fn close(
        &mut self,
        id: u32,
        handle: russh_sftp::protocol::SftpHandle,
    ) -> Result<Status, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_ref()).into_owned();
        self.handles.remove(&key);
        Ok(ok(id))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: russh_sftp::protocol::SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_ref()).into_owned();
        let Some(Open::File(f, _)) = self.handles.get_mut(&key) else {
            return Err(StatusCode::Failure);
        };
        f.seek(SeekFrom::Start(offset)).map_err(io)?;
        let mut buf = vec![0u8; len.min(256 * 1024) as usize];
        let n = f.read(&mut buf).map_err(io)?;
        if n == 0 {
            return Err(StatusCode::Eof);
        }
        buf.truncate(n);
        Ok(Data { id, data: buf })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: russh_sftp::protocol::SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_ref()).into_owned();
        let Some(Open::File(f, _)) = self.handles.get_mut(&key) else {
            return Err(StatusCode::Failure);
        };
        f.seek(SeekFrom::Start(offset)).map_err(io)?;
        f.write_all(&data).map_err(io)?;
        Ok(ok(id))
    }

    async fn lstat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        let local = self.local(&path);
        let meta = std::fs::symlink_metadata(&local).map_err(io)?;
        Ok(Attrs {
            id,
            attrs: self.attrs(&local, &meta),
        })
    }

    async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        let local = self.local(&path);
        let meta = std::fs::metadata(&local).map_err(io)?;
        Ok(Attrs {
            id,
            attrs: self.attrs(&local, &meta),
        })
    }

    async fn fstat(
        &mut self,
        id: u32,
        handle: russh_sftp::protocol::SftpHandle,
    ) -> Result<Attrs, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_ref()).into_owned();
        let Some(Open::File(f, path)) = self.handles.get(&key) else {
            return Err(StatusCode::Failure);
        };
        let meta = f.metadata().map_err(io)?;
        let path = path.clone();
        Ok(Attrs {
            id,
            attrs: self.attrs(&path, &meta),
        })
    }

    async fn setstat(
        &mut self,
        id: u32,
        path: String,
        attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        let local = self.local(&path);
        if !local.exists() {
            return Err(StatusCode::NoSuchFile);
        }
        if let Some(size) = attrs.size {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&local)
                .and_then(|f| f.set_len(size))
                .map_err(io)?;
        }
        if let Some(mode) = attrs.permissions {
            self.modes.lock().unwrap().insert(local, mode & 0o7777);
        }
        Ok(ok(id))
    }

    async fn opendir(&mut self, id: u32, path: String) -> Result<Handle, Self::Error> {
        let local = self.local(&path);
        let mut files = Vec::new();
        for e in std::fs::read_dir(&local).map_err(io)? {
            let e = e.map_err(io)?;
            let Ok(meta) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            let name = e.file_name().to_string_lossy().into_owned();
            files.push(File::new(name, self.attrs(&e.path(), &meta)));
        }
        // A hostile server: a file "NAMES" lists more names to report.
        if let Ok(names) = std::fs::read_to_string(local.join("NAMES")) {
            let meta = std::fs::metadata(local.join("NAMES")).map_err(io)?;
            let attrs = self.attrs(&local, &meta);
            files.extend(names.lines().map(|n| File::new(n, attrs.clone())));
        }
        let handle = self.handle(Open::Dir(Some(files))).into();
        Ok(Handle { id, handle })
    }

    async fn readdir(
        &mut self,
        id: u32,
        handle: russh_sftp::protocol::SftpHandle,
    ) -> Result<Name, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_ref()).into_owned();
        match self.handles.get_mut(&key) {
            Some(Open::Dir(files)) => match files {
                Some(left) if !left.is_empty() => {
                    // A piece at a time, as OpenSSH does: a reply has a size limit.
                    let n = left.len().min(100);
                    let files = left.drain(..n).collect();
                    Ok(Name { id, files })
                }
                _ => Err(StatusCode::Eof),
            },
            _ => Err(StatusCode::Failure),
        }
    }

    async fn remove(&mut self, id: u32, filename: String) -> Result<Status, Self::Error> {
        std::fs::remove_file(self.local(&filename)).map_err(io)?;
        Ok(ok(id))
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: String,
        _attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        std::fs::create_dir(self.local(&path)).map_err(io)?;
        Ok(ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: String) -> Result<Status, Self::Error> {
        std::fs::remove_dir(self.local(&path)).map_err(io)?;
        Ok(ok(id))
    }

    async fn realpath(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
        let norm = Self::normalize(&path);
        if !self.local(&norm).exists() {
            return Err(StatusCode::NoSuchFile);
        }
        Ok(Name {
            id,
            files: vec![File::new(norm, FileAttributes::default())],
        })
    }

    async fn rename(
        &mut self,
        id: u32,
        oldpath: String,
        newpath: String,
    ) -> Result<Status, Self::Error> {
        let (from, to) = (self.local(&oldpath), self.local(&newpath));
        // SFTP v3: renaming onto an existing name fails.
        if to.exists() {
            return Err(StatusCode::Failure);
        }
        std::fs::rename(from, to).map_err(io)?;
        Ok(ok(id))
    }
}
