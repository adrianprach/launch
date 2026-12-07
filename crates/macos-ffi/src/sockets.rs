//! Open-port reader and process signals for the Open Ports screen (signed off in WS "Open
//! Ports"): `proc_listallpids`, `proc_pidinfo(PROC_PIDLISTFDS)`, `proc_pidfdinfo
//! (PROC_PIDFDSOCKETINFO)`, `proc_name` and `kill(2)`.
//!
//! libc has no `socket_fdinfo`, so the kernel's reply lands in an aligned byte buffer and the
//! few fields used are read at offsets taken from `<sys/proc_info.h>` (macOS SDK; see the
//! `OFF_*` constants). The kernel reports how many bytes it wrote, and anything short of the
//! full struct is dropped, so a layout change can only make sockets disappear, never read out
//! of bounds. `tests::finds_own_listening_socket` checks the offsets against a real socket.
//!
//! Without root, only the calling user's processes are readable.

use std::ffi::c_void;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::{SignalError, SocketInfo, SocketProtocol, TcpState};

/// `PROC_PIDFDSOCKETINFO` (`<sys/proc_info.h>`).
const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
/// `sizeof(struct socket_fdinfo)`.
const SOCKET_FDINFO_SIZE: usize = 792;

// Offsets into `struct socket_fdinfo` (arm64 and x86_64 agree; both LP64).
const OFF_FAMILY: usize = 184; // psi.soi_family
const OFF_KIND: usize = 256; // psi.soi_kind
const OFF_FPORT: usize = 264; // psi.soi_proto.pri_in.insi_fport
const OFF_LPORT: usize = 268; // psi.soi_proto.pri_in.insi_lport
const OFF_VFLAG: usize = 288; // psi.soi_proto.pri_in.insi_vflag
const OFF_FADDR: usize = 296; // psi.soi_proto.pri_in.insi_faddr (16 bytes)
const OFF_LADDR: usize = 312; // psi.soi_proto.pri_in.insi_laddr (16 bytes)
const OFF_TCP_STATE: usize = 344; // psi.soi_proto.pri_tcp.tcpsi_state

const SOCKINFO_IN: i32 = 1;
const SOCKINFO_TCP: i32 = 2;
const INI_IPV4: u8 = 0x1;
/// Within `struct in4in6_addr`, the IPv4 address follows 12 bytes of padding.
const IN4IN6_V4_OFFSET: usize = 12;

/// Every PID on the system (readable or not; filtering happens per call below).
fn all_pids() -> Vec<libc::pid_t> {
    // SAFETY: a null buffer of size 0 asks only for the current count.
    #[allow(unsafe_code)]
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    // Headroom for processes started between the two calls.
    let mut pids: Vec<libc::pid_t> = vec![0; count as usize + 64];
    let bytes = (pids.len() * size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: `pids` is a live buffer of `bytes` bytes; the kernel writes at most that many
    // and returns how many PIDs it wrote.
    #[allow(unsafe_code)]
    let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast::<c_void>(), bytes) };
    pids.truncate(n.max(0) as usize);
    pids.retain(|&p| p > 0);
    pids
}

/// The PID's open file descriptors that are sockets.
fn socket_fds(pid: libc::pid_t) -> Vec<i32> {
    // SAFETY: a null buffer of size 0 asks only for the size the table needs.
    #[allow(unsafe_code)]
    let needed =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return Vec::new(); // gone, or another user's process
    }
    let slots = needed as usize / size_of::<libc::proc_fdinfo>() + 16;
    let mut fds = vec![
        libc::proc_fdinfo {
            proc_fd: 0,
            proc_fdtype: 0,
        };
        slots
    ];
    let bytes = (slots * size_of::<libc::proc_fdinfo>()) as libc::c_int;
    // SAFETY: `fds` is a live buffer of `bytes` bytes of `proc_fdinfo`, the type
    // `PROC_PIDLISTFDS` fills; the kernel returns how many bytes it wrote.
    #[allow(unsafe_code)]
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDLISTFDS,
            0,
            fds.as_mut_ptr().cast::<c_void>(),
            bytes,
        )
    };
    let n = written.max(0) as usize / size_of::<libc::proc_fdinfo>();
    fds.truncate(n);
    fds.into_iter()
        .filter(|f| f.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32)
        .map(|f| f.proc_fd)
        .collect()
}

/// `struct socket_fdinfo` as raw bytes, 8-byte aligned like the C struct. Fields are read
/// byte by byte through `to_ne_bytes`, so parsing needs no `unsafe`.
struct FdInfoBuf([u64; SOCKET_FDINFO_SIZE / 8]);

impl FdInfoBuf {
    fn byte(&self, off: usize) -> u8 {
        self.0[off / 8].to_ne_bytes()[off % 8]
    }

    fn slice<const N: usize>(&self, off: usize) -> [u8; N] {
        std::array::from_fn(|i| self.byte(off + i))
    }

    fn i32_at(&self, off: usize) -> i32 {
        i32::from_ne_bytes(self.slice::<4>(off))
    }

    fn addr_at(&self, off: usize, v4: bool) -> IpAddr {
        let raw = self.slice::<16>(off);
        if v4 {
            let o = IN4IN6_V4_OFFSET;
            IpAddr::V4(Ipv4Addr::new(raw[o], raw[o + 1], raw[o + 2], raw[o + 3]))
        } else {
            IpAddr::V6(Ipv6Addr::from(raw))
        }
    }
}

fn socket_info(pid: libc::pid_t, fd: i32) -> Option<SocketInfo> {
    let mut buf = FdInfoBuf([0; SOCKET_FDINFO_SIZE / 8]);
    // SAFETY: `buf` is a live, 8-byte aligned buffer of exactly `SOCKET_FDINFO_SIZE` bytes,
    // the size `PROC_PIDFDSOCKETINFO` writes; the kernel returns the bytes it wrote.
    #[allow(unsafe_code)]
    let written = unsafe {
        libc::proc_pidfdinfo(
            pid,
            fd,
            PROC_PIDFDSOCKETINFO,
            buf.0.as_mut_ptr().cast::<c_void>(),
            SOCKET_FDINFO_SIZE as libc::c_int,
        )
    };
    if written as usize != SOCKET_FDINFO_SIZE {
        return None;
    }
    let family = buf.i32_at(OFF_FAMILY);
    if family != libc::AF_INET && family != libc::AF_INET6 {
        return None;
    }
    let kind = buf.i32_at(OFF_KIND);
    let protocol = match kind {
        SOCKINFO_TCP => SocketProtocol::Tcp,
        SOCKINFO_IN => SocketProtocol::Udp,
        _ => return None,
    };
    // Ports are stored in network byte order in the low 16 bits.
    let port = |off| u16::from_be(buf.i32_at(off) as u16);
    let v4 = buf.byte(OFF_VFLAG) & INI_IPV4 != 0;
    let remote_port = port(OFF_FPORT);
    Some(SocketInfo {
        pid,
        protocol,
        local_addr: buf.addr_at(OFF_LADDR, v4),
        local_port: port(OFF_LPORT),
        remote_addr: (remote_port != 0).then(|| buf.addr_at(OFF_FADDR, v4)),
        remote_port,
        tcp_state: (protocol == SocketProtocol::Tcp)
            .then(|| TcpState::from_raw(buf.i32_at(OFF_TCP_STATE))),
    })
}

pub(crate) fn open_sockets() -> Vec<SocketInfo> {
    let mut out = Vec::new();
    for pid in all_pids() {
        for fd in socket_fds(pid) {
            if let Some(info) = socket_info(pid, fd) {
                out.push(info);
            }
        }
    }
    out
}

pub(crate) fn process_name(pid: i32) -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is a live buffer of `buf.len()` bytes; `proc_name` writes at most that
    // many and returns the length (0 on failure).
    #[allow(unsafe_code)]
    let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast::<c_void>(), buf.len() as u32) };
    if n <= 0 {
        return None;
    }
    let len = (n as usize).min(buf.len());
    let name = String::from_utf8_lossy(&buf[..len])
        .trim_end_matches('\0')
        .to_owned();
    (!name.is_empty()).then_some(name)
}

pub(crate) fn signal(pid: i32, force: bool) -> Result<(), SignalError> {
    // Never 0 / negative (process groups) or init; never Launch itself.
    if pid <= 1 || pid == std::process::id() as i32 {
        return Err(SignalError::Refused);
    }
    let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: `kill` takes plain integers; `pid > 1` addresses exactly one process.
    #[allow(unsafe_code)]
    let rc = unsafe { libc::kill(pid, sig) };
    if rc == 0 {
        return Ok(());
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => Err(SignalError::NoSuchProcess),
        Some(libc::EPERM) => Err(SignalError::NotPermitted),
        _ => Err(SignalError::Refused),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_own_listening_socket() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let me = std::process::id() as i32;
        let mine: Vec<SocketInfo> = socket_fds(me)
            .into_iter()
            .filter_map(|fd| socket_info(me, fd))
            .collect();
        let found = mine
            .iter()
            .find(|s| s.local_port == port)
            .unwrap_or_else(|| panic!("listener on {port} not in {mine:?}"));
        assert_eq!(found.protocol, SocketProtocol::Tcp);
        assert_eq!(found.tcp_state, Some(TcpState::Listen));
        assert_eq!(found.local_addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(found.remote_addr, None);

        let udp = std::net::UdpSocket::bind("[::1]:0").expect("bind udp");
        let uport = udp.local_addr().unwrap().port();
        let found = socket_fds(me)
            .into_iter()
            .filter_map(|fd| socket_info(me, fd))
            .find(|s| s.local_port == uport)
            .expect("udp socket");
        assert_eq!(found.protocol, SocketProtocol::Udp);
        assert_eq!(found.local_addr, IpAddr::V6(Ipv6Addr::LOCALHOST));
        assert_eq!(found.tcp_state, None);
    }

    #[test]
    fn names_own_process_and_refuses_unsafe_signals() {
        let me = std::process::id() as i32;
        assert!(process_name(me).is_some());
        assert_eq!(signal(me, false), Err(SignalError::Refused));
        assert_eq!(signal(1, true), Err(SignalError::Refused));
        assert_eq!(signal(0, true), Err(SignalError::Refused));
        assert_eq!(signal(-1, true), Err(SignalError::Refused));
    }

    #[test]
    fn sigterm_stops_a_child_process() {
        // Test-only child; Launch itself never spawns processes.
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        let pid = child.id() as i32;
        assert_eq!(process_name(pid).as_deref(), Some("sleep"));
        assert_eq!(signal(pid, false), Ok(()));
        let status = child.wait().expect("wait");
        assert!(!status.success());
        assert_eq!(signal(pid, true), Err(SignalError::NoSuchProcess));
    }
}
