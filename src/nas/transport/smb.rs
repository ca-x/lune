//! One authenticated SMB session per operation. A stream owns its file and session.
use super::{
    Entry, IO_WAIT, MAX_ENTRIES, Result, Source, missing, overflow, parts, relative,
    safe_reference, timeout, upstream, valid_name,
};
use crate::Error;
use ::smb::{
    Client, ClientConfig, ConnectionConfig, Directory, File, FileAccessMask, FileBasicInformation,
    FileCreateArgs, FileDirectoryInformation, GetLen, Resource, UncPath,
};
use axum::http::StatusCode;
use futures_util::StreamExt;
use std::{io, sync::Arc, time::Duration};
use tokio::{sync::Semaphore, time::timeout as deadline};
use url::Url;

static SESSIONS: Semaphore = Semaphore::const_new(32);

pub(super) struct Target {
    host: String,
    port: u16,
    share: String,
    folder: Vec<String>,
}
fn smb_name(name: &str) -> bool {
    valid_name(name) && !name.contains([':', '*', '?', '<', '>', '|', '"'])
}
impl Target {
    pub(super) fn parse(raw: &str) -> Result<Self> {
        let invalid = || Error::bad("Invalid SMB share address");
        let url = Url::parse(raw).map_err(|_| invalid())?;
        if !safe_reference(raw)
            || url.scheme() != "smb"
            || url.authority().contains(['@', '%'])
            || url.query().is_some()
            || url.fragment().is_some()
            || url.port() == Some(0)
        {
            return Err(invalid());
        }
        let host = url::Host::parse(url.host_str().ok_or_else(invalid)?)
            .map_err(|_| invalid())?
            .to_string();
        let mut segments = parts(&url)
            .filter(|p| p.iter().all(|s| smb_name(s)))
            .ok_or_else(invalid)?
            .into_iter();
        let share = segments
            .next()
            .filter(|n| !n.eq_ignore_ascii_case("IPC$"))
            .ok_or_else(invalid)?;
        Ok(Self {
            host,
            port: url.port().unwrap_or(445),
            share,
            folder: segments.collect(),
        })
    }
    pub(super) fn same_share(&self, other: &Self) -> bool {
        self.host.eq_ignore_ascii_case(&other.host)
            && self.port == other.port
            && self.share.eq_ignore_ascii_case(&other.share)
    }
}
fn remote(err: ::smb::Error) -> Error {
    use ::smb::{Error as SmbError, Status};
    match err {
        SmbError::ReceivedErrorMessage(code, _) | SmbError::UnexpectedMessageStatus(code)
            if code == Status::LogonFailure as u32 || code == Status::AccessDenied as u32 =>
        {
            Error(
                StatusCode::BAD_GATEWAY,
                "NAS rejected the configured credentials or directory".into(),
            )
        }
        SmbError::NotFound(_) => missing(),
        SmbError::OperationTimeout(..) => timeout(),
        _ => upstream(),
    }
}
struct Session {
    client: Arc<Client>,
    permit: Option<tokio::sync::SemaphorePermit<'static>>,
}
impl Drop for Session {
    fn drop(&mut self) {
        let client = self.client.clone();
        let permit = self.permit.take();
        tokio::spawn(async move {
            let _ = deadline(Duration::from_secs(3), client.close()).await;
            drop(client);
            drop(permit);
        });
    }
}
async fn open(src: &Source, path: &str, dir: bool) -> Result<(Session, Resource)> {
    let target = Target::parse(&src.address)?;
    if !path.is_empty() && !(relative(path) && path.split('/').all(smb_name)) {
        return Err(missing());
    }
    let permit = SESSIONS.try_acquire().map_err(|_| {
        Error(
            StatusCode::SERVICE_UNAVAILABLE,
            "NAS storage is busy".into(),
        )
    })?;
    // Resolve off the async worker first. Give the SMB client a literal so the same share
    // operation cannot resolve the host again or change the destination after authentication.
    let host = target.host.trim_matches(['[', ']']);
    let ip = tokio::net::lookup_host((host, target.port))
        .await
        .map_err(|_| upstream())?
        .next()
        .ok_or_else(upstream)?
        .ip();
    let root = UncPath::new(&ip.to_string())
        .and_then(|p| p.with_share(&target.share))
        .map_err(remote)?;
    let session = Session {
        client: Arc::new(Client::new(ClientConfig {
            dfs: false,
            connection: ConnectionConfig {
                port: Some(target.port),
                timeout: Some(IO_WAIT),
                smb2_only_negotiate: true,
                ..Default::default()
            },
            ..Default::default()
        })),
        permit: Some(permit),
    };
    session
        .client
        .share_connect(&root, &src.username, src.password.clone())
        .await
        .map_err(remote)?;
    let mut local = target.folder;
    if !path.is_empty() {
        local.extend(path.split('/').map(String::from));
    }
    let mut args =
        FileCreateArgs::make_open_existing(FileAccessMask::new().with_generic_read(true));
    args.options = args
        .options
        .with_open_reparse_point(true)
        .with_directory_file(dir)
        .with_non_directory_file(!dir);
    let resource = session
        .client
        .create_file(&root.with_path(&local.join("\\")), &args)
        .await
        .map_err(remote)?;
    let attributes = match &resource {
        Resource::Directory(d) if dir => d.query_info::<FileBasicInformation>().await,
        Resource::File(f) if !dir => f.query_info::<FileBasicInformation>().await,
        _ => return Err(missing()),
    }
    .map_err(remote)?
    .file_attributes;
    if attributes.reparse_point() {
        return Err(missing());
    }
    Ok((session, resource))
}
pub(super) async fn dir(src: &Source, parent: &str, inspect: bool) -> Result<Vec<Entry>> {
    deadline(IO_WAIT, async {
        let (_session, resource) = open(src, parent, true).await?;
        let Resource::Directory(dir) = resource else {
            return Err(missing());
        };
        let dir = Arc::new(dir);
        let mut entries = Vec::new();
        if inspect {
            let mut rows = Directory::query::<FileDirectoryInformation>(&dir, "*")
                .await
                .map_err(remote)?;
            let mut seen = 0;
            while let Some(row) = rows.next().await {
                let row = row.map_err(remote)?;
                seen += 1;
                if seen > MAX_ENTRIES + 2 {
                    return Err(overflow());
                }
                let name = row.file_name.to_string();
                if !smb_name(&name) || row.file_attributes.reparse_point() {
                    continue;
                }
                entries.push(Entry {
                    path: if parent.is_empty() {
                        name
                    } else {
                        format!("{parent}/{name}")
                    },
                    is_dir: row.file_attributes.directory(),
                    size: i64::try_from(row.end_of_file).unwrap_or(-1),
                    modified: row.last_write_time.since_epoch().as_nanos().to_string(),
                });
            }
        }
        dir.close().await.map_err(remote)?;
        Ok(entries)
    })
    .await
    .map_err(|_| timeout())?
}
pub(super) struct Opened {
    file: File,
    _session: Session,
}
impl Opened {
    pub(super) async fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        self.file
            .read_block(buffer, offset, None, false)
            .await
            .map_err(|_| io::Error::other("SMB read interrupted"))
    }

    pub(super) fn read_range(
        self: Arc<Self>,
        start: u64,
        len: u64,
        prefetch: usize,
    ) -> impl futures_util::Stream<Item = io::Result<axum::body::Bytes>> {
        const CHUNK: usize = 64 * 1024;
        futures_util::stream::iter((0..len).step_by(CHUNK))
            .map(move |offset| {
                let file = self.clone();
                async move {
                    let mut bytes = vec![0; (len - offset).min(CHUNK as u64) as usize];
                    deadline(IO_WAIT, async {
                        let mut written = 0;
                        while written < bytes.len() {
                            let count = file
                                .read_at(&mut bytes[written..], start + offset + written as u64)
                                .await?;
                            if count == 0 {
                                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                            }
                            written += count;
                        }
                        Ok(axum::body::Bytes::from(bytes))
                    })
                    .await
                    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
                }
            })
            .buffered(prefetch)
    }
}
pub(super) async fn file(src: &Source, path: &str) -> Result<(Opened, u64)> {
    deadline(IO_WAIT, async {
        let (session, resource) = open(src, path, false).await?;
        let Resource::File(file) = resource else {
            return Err(missing());
        };
        let size = file.get_len().await.map_err(remote)?;
        Ok((
            Opened {
                file,
                _session: session,
            },
            size,
        ))
    })
    .await
    .map_err(|_| timeout())?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smb_path_and_credential_scope() {
        let target = Target::parse("smb://NAS/Media/电影+%2B/A%20B/%252F").unwrap();
        assert_eq!(target.folder, ["电影++", "A B", "%2F"]);
        assert!(target.same_share(&Target::parse("smb://nas:445/Media/sub").unwrap()));
        for url in [
            "smb://nas:1445/Media",
            "smb://nas/Music",
            "smb://other/Media",
        ] {
            assert!(!target.same_share(&Target::parse(url).unwrap()));
        }
        for url in [
            "smb://nas",
            "smb://nas/share/%2F",
            "smb://nas/share/%2E%2E",
            "smb://user@nas/share",
            "smb://nas/share?query=x",
            "smb://nas/share/file%3Aother",
        ] {
            assert!(Target::parse(url).is_err());
        }
        assert_eq!(Target::parse("smb://[::1]:1445/Media").unwrap().port, 1445);
    }
    // Read-only interop test for an existing Samba fixture. Provide a share root containing
    // a nonempty media file in its top level. Credentials are scoped to the test process.
    #[tokio::test]
    #[ignore = "requires LUNE_TEST_SMB_URL, LUNE_TEST_SMB_USER and LUNE_TEST_SMB_PASSWORD"]
    async fn real_samba_lists_and_seeks_the_same_handle() {
        let src = Source {
            id: "test".into(),
            name: "SMB".into(),
            kind: "smb".into(),
            address: std::env::var("LUNE_TEST_SMB_URL").unwrap(),
            username: std::env::var("LUNE_TEST_SMB_USER").unwrap(),
            password: std::env::var("LUNE_TEST_SMB_PASSWORD").unwrap(),
        };
        let rows = dir(&src, "", true).await.unwrap();
        let entry = rows.iter().find(|e| !e.is_dir && e.size > 8).unwrap();
        let (f, len) = file(&src, &entry.path).await.unwrap();
        assert_eq!(len, entry.size as u64);
        assert_eq!(f.read_at(&mut [0; 8], len - 8).await.unwrap(), 8);
    }
}
