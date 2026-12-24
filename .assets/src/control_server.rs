use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::common::CONTROL_COMMANDS;

pub const MAX_PEERS: usize = 32;

pub trait ControlDispatcher: Send + Sync + 'static {
    /// Schedule `task` on the daemon's main thread.
    fn dispatch(&self, task: Box<dyn FnOnce() + Send>);
    fn collect_status(&self) -> Vec<u8>;
    fn handle_command(&self, command: &str);
    fn handle_live_config(&self, _toml_bytes: &[u8]) -> bool {
        false
    }
}

struct ServerInner {
    running: AtomicBool,
    active_peers: AtomicUsize,
}

pub struct ControlServer {
    socket_path: PathBuf,
    dispatcher: Arc<dyn ControlDispatcher>,
    pub peer_timeout: Duration,
    pub status_timeout: Duration,
    lock_file: Option<File>,
    bound_stat: Option<(u64, u64)>,
    listener_fd: Option<i32>,
    inner: Option<Arc<ServerInner>>,
    accept_thread: Option<JoinHandle<()>>,
}

impl ControlServer {
    pub fn new(socket_path: PathBuf, dispatcher: Arc<dyn ControlDispatcher>) -> Self {
        Self {
            socket_path,
            dispatcher,
            peer_timeout: Duration::from_millis(500),
            status_timeout: Duration::from_millis(400),
            lock_file: None,
            bound_stat: None,
            listener_fd: None,
            inner: None,
            accept_thread: None,
        }
    }

    pub fn start(&mut self) -> io::Result<()> {
        if self.lock_file.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Control server already started",
            ));
        }

        if let Some(parent) = self.socket_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let lock_name = format!(
            "{}.lock",
            self.socket_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("crosshair.sock")
        );
        let lock_path = self.socket_path.with_file_name(lock_name);

        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o600)
            .open(&lock_path)?;

        let meta = lock_file.metadata()?;
        if !meta.file_type().is_file() {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }

        let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK)
                || err.raw_os_error() == Some(libc::EAGAIN)
            {
                return Err(io::Error::from_raw_os_error(libc::EADDRINUSE));
            }
            return Err(err);
        }

        self.lock_file = Some(lock_file);

        let result = (|| -> io::Result<()> {
            self.remove_stale_socket()?;
            let listener = UnixListener::bind(&self.socket_path)?;
            let stat = fs::symlink_metadata(&self.socket_path)?;
            self.bound_stat = Some((stat.dev(), stat.ino()));
            self.listener_fd = Some(listener.as_raw_fd());

            let inner = Arc::new(ServerInner {
                running: AtomicBool::new(true),
                active_peers: AtomicUsize::new(0),
            });
            self.inner = Some(Arc::clone(&inner));

            let dispatcher = Arc::clone(&self.dispatcher);
            let peer_timeout = self.peer_timeout;
            let status_timeout = self.status_timeout;

            let handle = thread::spawn(move || {
                Self::serve_loop(listener, inner, dispatcher, peer_timeout, status_timeout);
            });
            self.accept_thread = Some(handle);
            Ok(())
        })();

        if result.is_err() {
            self.stop();
        }
        result
    }

    fn remove_stale_socket(&self) -> io::Result<()> {
        let meta = match fs::symlink_metadata(&self.socket_path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if !meta.file_type().is_socket() {
            return Err(io::Error::from_raw_os_error(libc::EADDRINUSE));
        }

        let expected = (meta.dev(), meta.ino());
        let sock = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_NONBLOCK, 0) };
        if sock < 0 {
            return Err(io::Error::last_os_error());
        }
        let path_bytes = self.socket_path.as_os_str().as_bytes_with_nul_fallback();
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        if path_bytes.len() > addr.sun_path.len() {
            unsafe { libc::close(sock) };
            return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
        }
        for (i, &b) in path_bytes.iter().enumerate() {
            addr.sun_path[i] = b as libc::c_char;
        }
        let rc = unsafe {
            libc::connect(
                sock,
                &addr as *const libc::sockaddr_un as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
            )
        };
        let connect_errno = if rc == 0 {
            0
        } else {
            io::Error::last_os_error().raw_os_error().unwrap_or(0)
        };
        unsafe { libc::close(sock) };

        match connect_errno {
            libc::ENOENT => Ok(()),
            libc::ECONNREFUSED => {
                self.unlink_if_same(expected);
                Ok(())
            }
            _ => {
                // Connected (0) or backlog full (EAGAIN / EWOULDBLOCK / EINPROGRESS) -> live listener!
                Err(io::Error::from_raw_os_error(libc::EADDRINUSE))
            }
        }
    }

    fn unlink_if_same(&self, expected: (u64, u64)) {
        if let Ok(cur) = fs::symlink_metadata(&self.socket_path) {
            if (cur.dev(), cur.ino()) == expected {
                let _ = fs::remove_file(&self.socket_path);
            }
        }
    }

    fn serve_loop(
        listener: UnixListener,
        inner: Arc<ServerInner>,
        dispatcher: Arc<dyn ControlDispatcher>,
        peer_timeout: Duration,
        status_timeout: Duration,
    ) {
        while inner.running.load(Ordering::SeqCst) {
            let Ok((stream, _)) = listener.accept() else {
                break;
            };
            if !inner.running.load(Ordering::SeqCst) {
                break;
            }
            let prev = inner.active_peers.fetch_add(1, Ordering::SeqCst);
            if prev >= MAX_PEERS {
                inner.active_peers.fetch_sub(1, Ordering::SeqCst);
                drop(stream);
                continue;
            }

            let inner_peer = Arc::clone(&inner);
            let disp_peer = Arc::clone(&dispatcher);
            if thread::Builder::new()
                .spawn(move || {
                    Self::handle_peer(stream, &inner_peer, &disp_peer, peer_timeout, status_timeout);
                    inner_peer.active_peers.fetch_sub(1, Ordering::SeqCst);
                })
                .is_err()
            {
                inner.active_peers.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }

    fn handle_peer(
        mut stream: UnixStream,
        inner: &Arc<ServerInner>,
        dispatcher: &Arc<dyn ControlDispatcher>,
        peer_timeout: Duration,
        status_timeout: Duration,
    ) {
        let _ = stream.set_read_timeout(Some(peer_timeout));
        let _ = stream.set_write_timeout(Some(peer_timeout));

        let mut buf = [0u8; 4096];
        let Ok(n) = stream.read(&mut buf) else {
            return;
        };
        if n == 0 || !inner.running.load(Ordering::SeqCst) {
            return;
        }

        if buf[..n].starts_with(b"live\n") {
            let mut full = buf[5..n].to_vec();
            if n == buf.len() {
                let _ = (&mut stream).take(65536).read_to_end(&mut full);
            }
            let reply = Self::wait_for_main(dispatcher, status_timeout, move |d| {
                if d.handle_live_config(&full) {
                    b"ok\n".to_vec()
                } else {
                    b"error\n".to_vec()
                }
            });
            if !reply.is_empty() {
                let _ = stream.write_all(&reply);
            }
            return;
        }

        let cmd = String::from_utf8_lossy(&buf[..n]).trim().to_ascii_lowercase();
        if cmd.is_empty() {
            return;
        }

        if cmd == "status" {
            let reply = Self::wait_for_main(dispatcher, status_timeout, |d| d.collect_status());
            if !reply.is_empty() {
                let _ = stream.write_all(&reply);
            }
        } else if CONTROL_COMMANDS.contains(&cmd.as_str()) {
            if cmd == "quit" {
                let _ = stream.set_nonblocking(true);
                let stream_shared = Arc::new(Mutex::new(stream));
                let stream_cb = Arc::clone(&stream_shared);
                let _ = Self::wait_for_main(dispatcher, status_timeout, move |d| {
                    if let Ok(mut s) = stream_cb.lock() {
                        let _ = s.write_all(b"ok\n");
                    }
                    d.handle_command("quit");
                    b"ok\n".to_vec()
                });
            } else {
                let c = cmd.clone();
                let reply = Self::wait_for_main(dispatcher, status_timeout, move |d| {
                    d.handle_command(&c);
                    b"ok\n".to_vec()
                });
                if !reply.is_empty() {
                    let _ = stream.write_all(&reply);
                }
            }
        } else {
            let _ = stream.write_all(b"error\n");
        }
    }

    fn wait_for_main<F>(
        dispatcher: &Arc<dyn ControlDispatcher>,
        timeout: Duration,
        work: F,
    ) -> Vec<u8>
    where
        F: FnOnce(&dyn ControlDispatcher) -> Vec<u8> + Send + 'static,
    {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let expired = Arc::new(AtomicBool::new(false));
        let expired_cb = Arc::clone(&expired);
        let disp_cb = Arc::clone(dispatcher);

        dispatcher.dispatch(Box::new(move || {
            if expired_cb.load(Ordering::SeqCst) {
                return;
            }
            let res = work(disp_cb.as_ref());
            let _ = tx.send(res);
        }));

        match rx.recv_timeout(timeout) {
            Ok(bytes) => bytes,
            Err(_) => {
                expired.store(true, Ordering::SeqCst);
                Vec::new()
            }
        }
    }

    pub fn stop(&mut self) {
        if let Some(inner) = self.inner.take() {
            inner.running.store(false, Ordering::SeqCst);
        }
        if let Some(fd) = self.listener_fd.take() {
            unsafe {
                libc::shutdown(fd, libc::SHUT_RDWR);
            }
            // Wake blocking accept() on Linux if needed by connecting briefly.
            let _ = UnixStream::connect(&self.socket_path);
        }
        if let Some(handle) = self.accept_thread.take() {
            if handle.thread().id() != thread::current().id() {
                let _ = handle.join();
            }
        }
        if let Some(expected) = self.bound_stat.take() {
            self.unlink_if_same(expected);
        }
        self.lock_file.take();
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        self.stop();
    }
}

trait OsStrBytesExt {
    fn as_bytes_with_nul_fallback(&self) -> Vec<u8>;
}

impl OsStrBytesExt for std::ffi::OsStr {
    fn as_bytes_with_nul_fallback(&self) -> Vec<u8> {
        use std::os::unix::ffi::OsStrExt;
        let mut v = self.as_bytes().to_vec();
        v.push(0);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{get_control_state, send_control_command};
    use std::sync::Barrier;

    struct DirectDispatcher {
        commands: Mutex<Vec<String>>,
        hang: AtomicBool,
    }

    impl DirectDispatcher {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                commands: Mutex::new(Vec::new()),
                hang: AtomicBool::new(false),
            })
        }
    }

    impl ControlDispatcher for DirectDispatcher {
        fn dispatch(&self, task: Box<dyn FnOnce() + Send>) {
            if !self.hang.load(Ordering::SeqCst) {
                task();
            }
        }

        fn collect_status(&self) -> Vec<u8> {
            b"{\"visible\":false,\"position\":[3,-7]}\n".to_vec()
        }

        fn handle_command(&self, command: &str) {
            self.commands.lock().unwrap().push(command.to_string());
        }
    }

    #[test]
    fn idle_peers_do_not_delay_status_or_commands() {
        let dir = tempfile::tempdir().unwrap();
        let sock_path = dir.path().join("control.sock");
        let disp = DirectDispatcher::new();
        let mut server = ControlServer::new(sock_path.clone(), disp.clone());
        server.peer_timeout = Duration::from_secs(5);
        server.start().unwrap();

        let _idle: Vec<UnixStream> = (0..4)
            .map(|_| UnixStream::connect(&sock_path).unwrap())
            .collect();

        let st = get_control_state(&sock_path).unwrap();
        assert!(!st.visible);
        assert_eq!(st.position, Some([3, -7]));

        let mut bad = UnixStream::connect(&sock_path).unwrap();
        bad.write_all(b"not-a-command").unwrap();
        let _ = bad.shutdown(std::net::Shutdown::Write);
        let mut resp = [0u8; 16];
        let n = bad.read(&mut resp).unwrap();
        assert_eq!(&resp[..n], b"error\n");

        assert!(send_control_command("move-left", &sock_path));
        assert_eq!(*disp.commands.lock().unwrap(), vec!["move-left".to_string()]);
    }

    #[test]
    fn unresponsive_loop_times_out_without_acknowledging() {
        let dir = tempfile::tempdir().unwrap();
        let sock_path = dir.path().join("control.sock");
        let disp = DirectDispatcher::new();
        disp.hang.store(true, Ordering::SeqCst);
        let mut server = ControlServer::new(sock_path.clone(), disp.clone());
        server.status_timeout = Duration::from_millis(25);
        server.start().unwrap();

        assert!(get_control_state(&sock_path).is_none());
        for cmd in ["show", "hide", "toggle", "reload", "quit"] {
            assert!(!send_control_command(cmd, &sock_path));
        }
        assert!(disp.commands.lock().unwrap().is_empty());
    }

    #[test]
    fn simultaneous_starts_and_foreign_socket_safety() {
        let dir = tempfile::tempdir().unwrap();
        let sock_path = dir.path().join("control.sock");

        // Stale unbound listener dropped immediately -> leaves stale socket file on disk.
        {
            let _stale = UnixListener::bind(&sock_path).unwrap();
        }
        assert!(fs::symlink_metadata(&sock_path).is_ok());

        let disp1 = DirectDispatcher::new();
        let disp2 = DirectDispatcher::new();
        let mut s1 = ControlServer::new(sock_path.clone(), disp1);
        let mut s2 = ControlServer::new(sock_path.clone(), disp2);
        let barrier = Arc::new(Barrier::new(2));
        let b1 = barrier.clone();
        let b2 = barrier.clone();

        let (r1, r2) = thread::scope(|scope| {
            let t1 = scope.spawn(|| {
                b1.wait();
                s1.start()
            });
            let t2 = scope.spawn(|| {
                b2.wait();
                s2.start()
            });
            (t1.join().unwrap(), t2.join().unwrap())
        });

        assert_ne!(r1.is_ok(), r2.is_ok());
        let err = r1.err().or_else(|| r2.err()).unwrap();
        assert_eq!(err.raw_os_error(), Some(libc::EADDRINUSE));
        if s1.inner.is_none() {
            s1.stop();
        } else {
            s2.stop();
        }
        assert!(send_control_command("reload", &sock_path));
        s1.stop();
        s2.stop();
        assert!(fs::symlink_metadata(&sock_path).is_err());

        // Non-socket file is never removed.
        fs::write(&sock_path, "keep me").unwrap();
        let mut s3 = ControlServer::new(sock_path.clone(), DirectDispatcher::new());
        assert!(s3.start().is_err());
        assert_eq!(fs::read_to_string(&sock_path).unwrap(), "keep me");
    }
}
