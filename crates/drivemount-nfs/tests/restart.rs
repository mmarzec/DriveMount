// SPDX-License-Identifier: GPL-3.0-or-later

//! What a file has written survives a server restart (FR-NFS-04, spec §5.10), against a fake server
//! that loses what was not committed, as RFC 1813 §3.3.21 lets a restarted one. It needs no knfsd,
//! which hardly ever loses anything in a test's restart.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Cursor;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use drivemount_nfs::{Identity, NfsConnector, NfsOptions, NfsProfile};
use drivemount_vfs::{
    AttrChanges, AttrTarget, Bytes, Connector, Disposition, FsError, HostKeyDecision,
    HostKeyRequest, KbdIntRequest, LoginAnswer, LoginRequest, OpenMode, Prompter, Remember,
    RemoteFs, RemoteHandle, RemotePath, Secret, SecretRequest, SessionFs, async_trait,
};
use nfs3_client::nfs3_types::mount::{self, fhandle3, mountres3, mountres3_ok};
use nfs3_client::nfs3_types::nfs3::{
    ACCESS3args, ACCESS3resfail, ACCESS3resok, COMMIT3resfail, COMMIT3resok, FSINFO3resfail,
    FSINFO3resok, GETATTR3args, GETATTR3resok, LOOKUP3resfail, LOOKUP3resok, NFS_PROGRAM,
    Nfs3Option, Nfs3Result, SETATTR3args, SETATTR3resfail, SETATTR3resok, WRITE3args,
    WRITE3resfail, WRITE3resok, fattr3, ftype3, nfs_fh3, nfstime3, specdata3, stable_how, wcc_data,
    writeverf3,
};
use nfs3_client::nfs3_types::rpc::{msg_body, rpc_msg};
use nfs3_client::nfs3_types::xdr_codec::{Opaque, Pack, Unpack, Void};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};

const ROOT: &[u8] = &[0];
const FILE: &[u8] = &[1];
const MAX_WRITE: u32 = 64 * 1024;

/// The server: an export with one file, `/file`.
#[derive(Default)]
struct State {
    /// What a restart keeps.
    disk: Vec<u8>,
    /// What reads and attributes show.
    cache: Vec<u8>,
    boots: u8,
    /// Every call breaks its connection.
    down: bool,
    /// So many more WRITE calls work, then `down`.
    writes_until_down: Option<usize>,
    /// Calls get no answer.
    hangs: bool,
    /// A WRITE whose data starts with this arrives late.
    slow: Option<u8>,
    /// The first byte of each WRITE since the last restart, as they came in.
    came: Vec<u8>,
}

impl State {
    /// Forgets what was not committed.
    fn restart(&mut self) {
        self.cache.clone_from(&self.disk);
        self.boots += 1;
        self.down = false;
        self.came.clear();
    }
}

#[derive(Clone)]
struct Server {
    state: Arc<Mutex<State>>,
    address: SocketAddr,
}

impl Server {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            state: Arc::default(),
            address: listener.local_addr().unwrap(),
        };
        let accepting = server.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let server = accepting.clone();
                tokio::spawn(async move { server.serve(stream).await });
            }
        });
        server
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn connector(&self) -> NfsConnector {
        let profile = NfsProfile {
            host: self.address.ip().to_string(),
            export: "/export".to_owned(),
            identity: Identity {
                uid: 1000,
                gid: 1000,
            },
            mount_port: Some(self.address.port()),
            nfs_port: Some(self.address.port()),
            reserved_port: false,
            timeout: Duration::from_secs(5),
            handle_ttl: Duration::from_secs(60),
        };
        NfsConnector::new(profile, NfsOptions::DEFAULT_CONNECTIONS)
    }

    /// Answers one connection's calls, until one finds the server down.
    async fn serve(&self, mut stream: TcpStream) {
        loop {
            let mut header = [0; 4];
            if stream.read_exact(&mut header).await.is_err() {
                return;
            }
            let mut call = vec![0; (u32::from_be_bytes(header) & 0x7fff_ffff) as usize];
            if stream.read_exact(&mut call).await.is_err() {
                return;
            }
            let Some(result) = self.answer(&call).await else {
                return;
            };
            // One fragment: the call's xid, then REPLY, MSG_ACCEPTED, no verifier, SUCCESS.
            let len = u32::try_from(24 + result.len()).unwrap();
            let mut reply = (0x8000_0000 | len).to_be_bytes().to_vec();
            reply.extend_from_slice(&call[..4]);
            for word in [1_u32, 0, 0, 0, 0] {
                reply.extend_from_slice(&word.to_be_bytes());
            }
            reply.extend_from_slice(&result);
            if stream.write_all(&reply).await.is_err() {
                return;
            }
        }
    }

    /// The result of one call, or `None` to break the connection.
    async fn answer(&self, call: &[u8]) -> Option<Vec<u8>> {
        while self.state().hangs {
            sleep(Duration::from_millis(5)).await;
        }
        if self.state().down {
            return None;
        }
        let mut args = Cursor::new(call);
        let (message, _) = rpc_msg::unpack(&mut args).unwrap();
        let msg_body::CALL(body) = message.body else {
            panic!("not a call")
        };
        if body.prog == mount::PROGRAM {
            return Some(packed(&mountres3::Ok(mountres3_ok {
                fhandle: fhandle3(Opaque::borrowed(ROOT)),
                auth_flavors: vec![1],
            })));
        }
        Some(match NFS_PROGRAM::try_from(body.proc).unwrap() {
            NFS_PROGRAM::NFSPROC3_NULL => Vec::new(),
            NFS_PROGRAM::NFSPROC3_GETATTR => {
                let (args, _) = GETATTR3args::unpack(&mut args).unwrap();
                let is_root = args.object.data.0.as_ref() == ROOT;
                let size = self.state().cache.len() as u64;
                packed(&Nfs3Result::<_, Void>::Ok(GETATTR3resok {
                    obj_attributes: attributes(is_root, size),
                }))
            }
            NFS_PROGRAM::NFSPROC3_SETATTR => {
                let (args, _) = SETATTR3args::unpack(&mut args).unwrap();
                if let Nfs3Option::Some(size) = args.new_attributes.size {
                    let mut state = self.state();
                    let size = usize::try_from(size).unwrap();
                    state.cache.resize(size, 0);
                    // The new size is on the disk before the reply; the data may not be.
                    state.disk.resize(size, 0);
                }
                packed(&Nfs3Result::<_, SETATTR3resfail>::Ok(SETATTR3resok {
                    obj_wcc: no_wcc(),
                }))
            }
            NFS_PROGRAM::NFSPROC3_LOOKUP => {
                packed(&Nfs3Result::<_, LOOKUP3resfail>::Ok(LOOKUP3resok {
                    object: nfs_fh3 {
                        data: Opaque::borrowed(FILE),
                    },
                    obj_attributes: Nfs3Option::None,
                    dir_attributes: Nfs3Option::None,
                }))
            }
            NFS_PROGRAM::NFSPROC3_ACCESS => {
                let (args, _) = ACCESS3args::unpack(&mut args).unwrap();
                packed(&Nfs3Result::<_, ACCESS3resfail>::Ok(ACCESS3resok {
                    obj_attributes: Nfs3Option::None,
                    access: args.access,
                }))
            }
            NFS_PROGRAM::NFSPROC3_WRITE => {
                let (args, _) = WRITE3args::unpack(&mut args).unwrap();
                return self.write(&args).await;
            }
            NFS_PROGRAM::NFSPROC3_FSINFO => {
                packed(&Nfs3Result::<_, FSINFO3resfail>::Ok(FSINFO3resok {
                    obj_attributes: Nfs3Option::None,
                    rtmax: MAX_WRITE,
                    rtpref: MAX_WRITE,
                    rtmult: 512,
                    wtmax: MAX_WRITE,
                    wtpref: MAX_WRITE,
                    wtmult: 512,
                    dtpref: MAX_WRITE,
                    maxfilesize: 1 << 40,
                    time_delta: nfstime3::default(),
                    properties: 0,
                }))
            }
            NFS_PROGRAM::NFSPROC3_COMMIT => {
                let mut state = self.state();
                state.disk = state.cache.clone();
                packed(&Nfs3Result::<_, COMMIT3resfail>::Ok(COMMIT3resok {
                    file_wcc: no_wcc(),
                    verf: writeverf3([state.boots; 8]),
                }))
            }
            other => panic!("unexpected call: {other}"),
        })
    }

    async fn write(&self, args: &WRITE3args<'_>) -> Option<Vec<u8>> {
        let data = args.data.0.as_ref();
        let slow = {
            let mut state = self.state();
            match &mut state.writes_until_down {
                Some(0) => {
                    state.writes_until_down = None;
                    state.down = true;
                }
                Some(left) => *left -= 1,
                None => {}
            }
            if state.down {
                return None;
            }
            state.came.push(data[0]);
            state.slow == Some(data[0])
        };
        if slow {
            sleep(Duration::from_millis(100)).await;
        }
        let mut state = self.state();
        let start = usize::try_from(args.offset).unwrap();
        let end = start + data.len();
        if state.cache.len() < end {
            state.cache.resize(end, 0);
        }
        state.cache[start..end].copy_from_slice(data);
        Some(packed(&Nfs3Result::<_, WRITE3resfail>::Ok(WRITE3resok {
            file_wcc: no_wcc(),
            count: args.count,
            committed: stable_how::UNSTABLE,
            verf: writeverf3([state.boots; 8]),
        })))
    }
}

fn packed(result: &impl Pack) -> Vec<u8> {
    let mut out = Vec::new();
    result.pack(&mut out).unwrap();
    out
}

fn no_wcc() -> wcc_data {
    wcc_data {
        before: Nfs3Option::None,
        after: Nfs3Option::None,
    }
}

fn attributes(is_root: bool, size: u64) -> fattr3 {
    fattr3 {
        type_: if is_root {
            ftype3::NF3DIR
        } else {
            ftype3::NF3REG
        },
        mode: 0o755,
        nlink: 1,
        uid: 1000,
        gid: 1000,
        size,
        used: size,
        rdev: specdata3::default(),
        fsid: 1,
        fileid: u64::from(!is_root) + 1,
        atime: nfstime3::default(),
        mtime: nfstime3::default(),
        ctime: nfstime3::default(),
    }
}

/// NFS asks nothing.
struct NoPrompts;

#[async_trait]
impl Prompter for NoPrompts {
    async fn secret(&self, _: SecretRequest) -> Option<(Secret<String>, Remember)> {
        panic!("no prompt expected")
    }
    async fn login(&self, _: LoginRequest) -> Option<LoginAnswer> {
        panic!("no prompt expected")
    }
    async fn keyboard_interactive(&self, _: KbdIntRequest) -> Option<Vec<Secret<String>>> {
        panic!("no prompt expected")
    }
    async fn host_key(&self, _: HostKeyRequest) -> HostKeyDecision {
        panic!("no prompt expected")
    }
}

/// A drive's session on a server. Like the drive, it holds the file system only through the
/// session and the connector.
struct Drive {
    server: Server,
    connector: NfsConnector,
    sessions: Arc<SessionFs>,
    /// The first file system, for as long as the drive keeps it.
    first: Weak<dyn RemoteFs>,
}

impl Drive {
    async fn new() -> Self {
        let server = Server::start().await;
        let connector = server.connector();
        let fs = connector.connect(&NoPrompts).await.unwrap();
        Self {
            server,
            connector,
            first: Arc::downgrade(&fs),
            sessions: Arc::new(SessionFs::new(fs)),
        }
    }

    async fn open(&self) -> RemoteHandle {
        let mode = OpenMode::write(Disposition::OpenExisting);
        self.sessions.open(&file(), mode).await.unwrap()
    }

    async fn write(&self, handle: &RemoteHandle, offset: u64, byte: u8, len: usize) {
        let data = Bytes::from(vec![byte; len]);
        self.sessions.write(handle, offset, data).await.unwrap();
    }

    /// As the manager does once it hears that the connection is lost.
    async fn reconnect(&self) {
        let fs = self.connector.connect(&NoPrompts).await.unwrap();
        self.sessions.replace(fs).unwrap();
    }

    /// Whether the server's disk comes to hold this.
    async fn on_disk(&self, expected: &[u8]) -> bool {
        for _ in 0..200 {
            if self.server.state().disk == expected {
                return true;
            }
            sleep(Duration::from_millis(10)).await;
        }
        false
    }
}

fn file() -> RemotePath {
    RemotePath::new("/file").unwrap()
}

fn size(size: u64) -> AttrChanges {
    AttrChanges {
        size: Some(size),
        ..AttrChanges::default()
    }
}

#[tokio::test]
async fn what_an_open_file_wrote_survives_an_outage_with_a_restart() {
    let drive = Drive::new().await;
    let handle = drive.open().await;
    drive.write(&handle, 0, b'D', 200_000).await;
    drive.sessions.mark_lost(1, "a probe failed");
    drive.server.state().restart();
    drive.reconnect().await;
    drive.sessions.flush(&handle).await.unwrap();
    assert!(drive.server.state().disk == vec![b'D'; 200_000]);
}

#[tokio::test]
async fn sending_again_starts_over_after_it_broke_off() {
    let drive = Drive::new().await;
    let handle = drive.open().await;
    drive.write(&handle, 0, b'D', 400_000).await;
    {
        let mut state = drive.server.state();
        state.restart();
        // It goes away again with two of the seven sent.
        state.writes_until_down = Some(2);
    }
    let sessions = Arc::clone(&drive.sessions);
    let flush = tokio::spawn(async move { sessions.flush(&handle).await });
    drive.sessions.lost(1).await.unwrap();
    drive.server.state().restart();
    drive.reconnect().await;
    flush.await.unwrap().unwrap();
    assert!(drive.server.state().disk == vec![b'D'; 400_000]);
}

#[tokio::test]
async fn a_flush_that_gave_up_while_sending_again_forgets_nothing() {
    let drive = Drive::new().await;
    let handle = drive.open().await;
    drive.write(&handle, 0, b'D', 1000).await;
    {
        let mut state = drive.server.state();
        state.restart();
        state.slow = Some(b'D');
    }
    // As `DeadlineFs` does at the end of the operation timeout.
    let flush = timeout(Duration::from_millis(50), drive.sessions.flush(&handle));
    assert!(flush.await.is_err());
    // What it had sent does not count: this restart loses that too.
    drive.server.state().restart();
    drive.sessions.flush(&handle).await.unwrap();
    assert!(drive.server.state().disk == vec![b'D'; 1000]);
}

#[tokio::test]
async fn a_file_cut_short_does_not_grow_back() {
    let truncate = OpenMode::write(Disposition::TruncateExisting);
    for how in ["handle", "path", "open"] {
        let drive = Drive::new().await;
        let handle = drive.open().await;
        drive.write(&handle, 0, b'D', 1000).await;
        let kept = match how {
            "handle" => {
                let target = AttrTarget::Handle(&handle);
                drive.sessions.set_attr(target, size(10)).await.unwrap();
                10
            }
            "path" => {
                let path = file();
                let target = AttrTarget::Path(&path);
                drive.sessions.set_attr(target, size(10)).await.unwrap();
                10
            }
            _ => {
                let other = drive.sessions.open(&file(), truncate).await.unwrap();
                drive.sessions.close(other).await.unwrap();
                0
            }
        };
        // Past the new end, so that what was cut off would show between them.
        drive.write(&handle, 500, b'E', 10).await;
        drive.server.state().restart();
        drive.sessions.flush(&handle).await.unwrap();
        let mut expected = vec![b'D'; kept];
        expected.resize(500, 0);
        expected.extend_from_slice(&[b'E'; 10]);
        assert!(drive.server.state().disk == expected, "by {how}");
    }
}

#[tokio::test]
async fn the_newest_write_to_a_place_wins_after_a_restart() {
    let drive = Drive::new().await;
    let (first, second) = (drive.open().await, drive.open().await);
    drive.write(&first, 0, b'A', 512).await;
    drive.write(&first, 512, b'x', 512).await;
    // A header written again, as at the end of a save, here through another handle.
    drive.write(&second, 0, b'B', 256).await;
    {
        let mut state = drive.server.state();
        state.restart();
        state.slow = Some(b'A');
    }
    drive.sessions.flush(&second).await.unwrap();
    drive.sessions.flush(&first).await.unwrap();
    let expected = [[b'B'; 256].as_slice(), &[b'A'; 256], &[b'x'; 512]].concat();
    assert!(drive.server.state().disk == expected);
}

#[tokio::test]
async fn a_write_during_the_sending_again_is_not_undone_by_it() {
    let drive = Drive::new().await;
    let handle = Arc::new(drive.open().await);
    drive.write(&handle, 0, b'A', 512).await;
    {
        let mut state = drive.server.state();
        state.restart();
        state.slow = Some(b'A');
    }
    let (sessions, flushed) = (Arc::clone(&drive.sessions), Arc::clone(&handle));
    let flush = tokio::spawn(async move { sessions.flush(&flushed).await });
    while drive.server.state().came.is_empty() {
        sleep(Duration::from_millis(1)).await;
    }
    drive.write(&handle, 0, b'B', 512).await;
    flush.await.unwrap().unwrap();
    drive.sessions.flush(&handle).await.unwrap();
    assert!(drive.server.state().disk == vec![b'B'; 512]);
}

#[tokio::test]
async fn a_file_closed_during_an_outage_is_committed_after_it() {
    let drive = Drive::new().await;
    let handle = drive.open().await;
    drive.write(&handle, 0, b'D', 200_000).await;
    drive.server.state().down = true;
    drive.sessions.mark_lost(1, "a probe failed");
    // Does not wait for the server.
    let close = timeout(Duration::from_millis(500), drive.sessions.close(handle));
    close.await.unwrap().unwrap();
    drive.server.state().restart();
    drive.reconnect().await;
    assert!(drive.on_disk(&vec![b'D'; 200_000]).await);
}

#[tokio::test]
async fn a_close_that_finds_the_connection_gone_is_finished_after_the_reconnect() {
    let drive = Drive::new().await;
    let handle = drive.open().await;
    drive.write(&handle, 0, b'D', 200_000).await;
    drive.server.state().down = true;
    drive.sessions.close(handle).await.unwrap();
    assert_eq!(drive.sessions.current(), None);
    drive.server.state().restart();
    drive.reconnect().await;
    assert!(drive.on_disk(&vec![b'D'; 200_000]).await);
}

#[tokio::test]
async fn a_close_that_timed_out_is_finished_without_a_reconnect() {
    let drive = Drive::new().await;
    let handle = drive.open().await;
    drive.write(&handle, 0, b'D', 1000).await;
    drive.server.state().hangs = true;
    let close = timeout(Duration::from_millis(50), drive.sessions.close(handle));
    assert!(close.await.is_err());
    {
        let mut state = drive.server.state();
        state.restart();
        state.hangs = false;
    }
    assert!(drive.on_disk(&vec![b'D'; 1000]).await);
}

#[tokio::test]
async fn the_file_system_goes_with_its_session_and_connector() {
    let drive = Drive::new().await;
    let handle = drive.open().await;
    drive.write(&handle, 0, b'D', 1000).await;
    drive.server.state().down = true;
    drive.sessions.close(handle).await.unwrap();
    let first = drive.first.clone();
    drop(drive);
    for _ in 0..200 {
        if first.upgrade().is_none() {
            return;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!("what is owed keeps the file system after the drive has gone");
}

#[tokio::test]
async fn a_second_close_of_a_handle_is_refused() {
    let drive = Drive::new().await;
    let fs = drive.first.upgrade().unwrap();
    let mode = OpenMode::write(Disposition::OpenExisting);
    let handle = fs.open(&file(), mode).await.unwrap();
    let again = RemoteHandle::new(handle.id());
    fs.close(handle).await.unwrap();
    assert!(matches!(fs.close(again).await, Err(FsError::Other(_))));
}
