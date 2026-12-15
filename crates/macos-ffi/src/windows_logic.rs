//! Pure logic behind the Windows backends: no Win32 calls, so it builds (and its unit tests
//! run) on every platform. The `windows_*` modules feed it what the system returns.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use crate::{CpuTicks, SocketInfo, SocketProtocol, TcpState};

/// A `FILETIME`'s two halves as one count of 100 ns intervals.
pub(crate) fn filetime(low: u32, high: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

/// System CPU from `GetSystemTimes`. Its kernel time already includes idle time, so busy is
/// kernel + user − idle.
pub(crate) fn cpu_ticks_from(idle: u64, kernel: u64, user: u64) -> Option<CpuTicks> {
    let total = kernel.saturating_add(user);
    (total > 0).then(|| CpuTicks {
        busy: total.saturating_sub(idle),
        total,
    })
}

/// `C:\x\node.exe` → `node` (the short name macOS and Linux report).
pub(crate) fn exe_stem(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let stem = name
        .len()
        .checked_sub(4)
        .filter(|&i| name.is_char_boundary(i) && name[i..].eq_ignore_ascii_case(".exe"))
        .map_or(name, |i| &name[..i]);
    (!stem.is_empty()).then(|| stem.to_owned())
}

/// UTF-16 up to the first NUL (or the whole slice), lossily decoded.
pub(crate) fn from_wide_nul(units: &[u16]) -> String {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// PIDs Launch never stops on Windows: 0 (System Idle Process), 4 (System) and itself.
pub(crate) fn is_protected_pid(pid: i32, me: u32) -> bool {
    pid <= 0 || pid == 4 || u32::try_from(pid).is_ok_and(|p| p == me)
}

/// Shell windows that are visible top-level windows but not apps: closing the desktop
/// (`Progman`) opens the Shut Down dialog, so these never get `WM_CLOSE`.
pub(crate) fn is_shell_window_class(class: &str) -> bool {
    matches!(
        class,
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

/// What [`is_app_window`] looks at for one top-level window.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WindowTraits<'a> {
    pub visible: bool,
    pub cloaked: bool,
    pub owned: bool,
    pub tool_window: bool,
    pub class: &'a str,
    pub title: &'a str,
}

/// The Alt-Tab rule: a visible, uncloaked, unowned, non-tool window with a title, and not
/// part of the shell.
pub(crate) fn is_app_window(w: WindowTraits<'_>) -> bool {
    w.visible
        && !w.cloaked
        && !w.owned
        && !w.tool_window
        && !w.title.trim().is_empty()
        && !is_shell_window_class(w.class)
}

/// Whether a `Run` value starts exactly the exe at `exe` (quotes, case and trailing
/// arguments ignored).
pub(crate) fn run_value_matches(value: &str, exe: &Path) -> bool {
    let value = value.trim();
    let program = match value.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(""),
        None => value.split(' ').next().unwrap_or(""),
    };
    exe.to_str()
        .is_some_and(|exe| !program.is_empty() && program.eq_ignore_ascii_case(exe))
}

/// The `Run` value for `exe`: the quoted path with `--background` so login stays quiet.
pub(crate) fn run_value_for(exe: &Path) -> String {
    format!("\"{}\" --background", exe.display())
}

/// Deterministic single-instance suffix derived from the data directory path so instances with
/// different `LAUNCH_DATA_DIR` values (dev runs, tests) never collide.
pub(crate) fn instance_key(data_dir: &Path) -> String {
    let raw = data_dir.to_string_lossy();
    let trimmed = raw.trim_end_matches(['\\', '/']);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in trimmed.as_bytes() {
        hash ^= u64::from(b.to_ascii_lowercase());
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

// ----- port tables ---------------------------------------------------------------------------

/// `MIB_TCP_STATE` (1-based, unlike macOS's `TSI_S_*`).
pub(crate) fn tcp_state(raw: u32) -> TcpState {
    match raw {
        1 => TcpState::Closed,
        2 => TcpState::Listen,
        3 => TcpState::SynSent,
        4 => TcpState::SynReceived,
        5 => TcpState::Established,
        6 => TcpState::FinWait1,
        7 => TcpState::FinWait2,
        8 => TcpState::CloseWait,
        9 => TcpState::Closing,
        10 => TcpState::LastAck,
        11 => TcpState::TimeWait,
        other => TcpState::Other(other as i32),
    }
}

/// The table layouts `GetExtendedTcpTable` / `GetExtendedUdpTable` return with
/// `TCP_TABLE_OWNER_PID_ALL` / `UDP_TABLE_OWNER_PID`: a `u32` row count, then rows of these
/// sizes (all fields `u32`, addresses as raw network-order bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Table {
    /// `MIB_TCPROW_OWNER_PID`: state, local addr, local port, remote addr, remote port, pid.
    Tcp4,
    /// `MIB_TCP6ROW_OWNER_PID`: local addr[16], scope, local port, remote addr[16], scope,
    /// remote port, state, pid.
    Tcp6,
    /// `MIB_UDPROW_OWNER_PID`: local addr, local port, pid.
    Udp4,
    /// `MIB_UDP6ROW_OWNER_PID`: local addr[16], scope, local port, pid.
    Udp6,
}

impl Table {
    pub(crate) const fn row_len(self) -> usize {
        match self {
            Self::Tcp4 => 24,
            Self::Tcp6 => 56,
            Self::Udp4 => 12,
            Self::Udp6 => 28,
        }
    }

    pub(crate) const fn family(self) -> u32 {
        match self {
            Self::Tcp4 | Self::Udp4 => 2,  // AF_INET
            Self::Tcp6 | Self::Udp6 => 23, // AF_INET6
        }
    }
}

fn word(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A port `DWORD`: the port in network byte order in its first two bytes.
fn port(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn ipv4(b: &[u8], at: usize) -> Option<IpAddr> {
    let o: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
    Some(IpAddr::V4(Ipv4Addr::from(o)))
}

/// IPv4-mapped IPv6 addresses come back as IPv4, as on Linux.
fn ipv6(b: &[u8], at: usize) -> Option<IpAddr> {
    let o: [u8; 16] = b.get(at..at + 16)?.try_into().ok()?;
    let v6 = Ipv6Addr::from(o);
    Some(v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4))
}

/// Rows of one table buffer. Rows past the buffer's end are ignored.
pub(crate) fn parse_table(table: Table, buf: &[u8]) -> Vec<SocketInfo> {
    let Some(count) = word(buf, 0) else {
        return Vec::new();
    };
    let len = table.row_len();
    (0..count as usize)
        .map_while(|i| buf.get(4 + i * len..4 + (i + 1) * len))
        .filter_map(|row| parse_row(table, row))
        .collect()
}

fn parse_row(table: Table, r: &[u8]) -> Option<SocketInfo> {
    let (protocol, local_addr, local_port, remote, state, pid) = match table {
        Table::Tcp4 => (
            SocketProtocol::Tcp,
            ipv4(r, 4)?,
            port(r, 8)?,
            Some((ipv4(r, 12)?, port(r, 16)?)),
            Some(word(r, 0)?),
            word(r, 20)?,
        ),
        Table::Tcp6 => (
            SocketProtocol::Tcp,
            ipv6(r, 0)?,
            port(r, 20)?,
            Some((ipv6(r, 24)?, port(r, 44)?)),
            Some(word(r, 48)?),
            word(r, 52)?,
        ),
        Table::Udp4 => (
            SocketProtocol::Udp,
            ipv4(r, 0)?,
            port(r, 4)?,
            None,
            None,
            word(r, 8)?,
        ),
        Table::Udp6 => (
            SocketProtocol::Udp,
            ipv6(r, 0)?,
            port(r, 20)?,
            None,
            None,
            word(r, 24)?,
        ),
    };
    let tcp_state = state.map(tcp_state);
    let (remote_addr, remote_port) = match remote {
        // Listeners carry a meaningless remote endpoint; a connected socket has a real one.
        Some((addr, port))
            if tcp_state != Some(TcpState::Listen) && (port != 0 || !addr.is_unspecified()) =>
        {
            (Some(addr), port)
        }
        _ => (None, 0),
    };
    Some(SocketInfo {
        pid: i32::try_from(pid).ok()?,
        protocol,
        local_addr,
        local_port,
        remote_addr,
        remote_port,
        tcp_state,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn filetime_and_cpu_ticks() {
        assert_eq!(filetime(5, 1), (1 << 32) + 5);
        // Kernel time includes idle: 600 kernel (400 of it idle) + 200 user.
        assert_eq!(
            cpu_ticks_from(400, 600, 200),
            Some(CpuTicks {
                busy: 400,
                total: 800
            })
        );
        assert_eq!(cpu_ticks_from(0, 0, 0), None);
        assert_eq!(cpu_ticks_from(900, 600, 200).map(|t| t.busy), Some(0));
    }

    #[test]
    fn exe_names() {
        let stem = |p: &str| exe_stem(Path::new(p));
        assert_eq!(stem("node.exe").as_deref(), Some("node"));
        assert_eq!(stem("Code.EXE").as_deref(), Some("Code"));
        assert_eq!(stem("tool").as_deref(), Some("tool"));
        assert_eq!(stem(".exe"), None);
        assert_eq!(from_wide_nul(&[0x41, 0x42, 0, 0x43]), "AB");
        assert_eq!(from_wide_nul(&[0x41]), "A");
    }

    #[test]
    fn pid_guards() {
        let me = 7_000;
        for pid in [-1, 0, 4, 7_000] {
            assert!(is_protected_pid(pid, me), "{pid}");
        }
        for pid in [1, 8, 6_999] {
            assert!(!is_protected_pid(pid, me), "{pid}");
        }
    }

    #[test]
    fn app_window_rule() {
        let app = WindowTraits {
            visible: true,
            class: "Chrome_WidgetWin_1",
            title: "Inbox",
            ..Default::default()
        };
        assert!(is_app_window(app));
        assert!(!is_app_window(WindowTraits {
            visible: false,
            ..app
        }));
        assert!(!is_app_window(WindowTraits {
            cloaked: true,
            ..app
        }));
        assert!(!is_app_window(WindowTraits { owned: true, ..app }));
        assert!(!is_app_window(WindowTraits {
            tool_window: true,
            ..app
        }));
        assert!(!is_app_window(WindowTraits { title: " ", ..app }));
        assert!(!is_app_window(WindowTraits {
            class: "Progman",
            ..app
        }));
        assert!(!is_app_window(WindowTraits {
            class: "Shell_TrayWnd",
            ..app
        }));
    }

    #[test]
    fn run_values() {
        let exe = PathBuf::from(r"C:\Users\me\AppData\Local\Launch\launch.exe");
        let value = run_value_for(&exe);
        assert_eq!(
            value,
            r#""C:\Users\me\AppData\Local\Launch\launch.exe" --background"#
        );
        assert!(run_value_matches(&value, &exe));
        assert!(run_value_matches(
            r#""C:\Users\me\AppData\Local\Launch\launch.exe""#,
            &exe
        ));
        assert!(run_value_matches(
            r#""c:\users\me\appdata\local\launch\LAUNCH.EXE" --hidden"#,
            &exe
        ));
        assert!(run_value_matches(
            r"C:\Users\me\AppData\Local\Launch\launch.exe",
            &exe
        ));
        assert!(!run_value_matches(r#""C:\Old\launch.exe""#, &exe));
        assert!(!run_value_matches("", &exe));
    }

    #[test]
    fn instance_keys_match_case_and_trailing_slashes() {
        let a = instance_key(Path::new(r"C:\Users\Me\AppData\Roaming\Launch"));
        let b = instance_key(Path::new(r"c:\users\me\appdata\roaming\launch\"));
        let c = instance_key(Path::new(r"C:\Users\Me\AppData\Local\Temp\launch-dev"));
        assert_eq!(a.len(), 16);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    fn table(rows: &[Vec<u8>]) -> Vec<u8> {
        let mut buf = (rows.len() as u32).to_ne_bytes().to_vec();
        for r in rows {
            buf.extend_from_slice(r);
        }
        buf
    }

    fn port_word(p: u16) -> [u8; 4] {
        let b = p.to_be_bytes();
        [b[0], b[1], 0, 0]
    }

    #[test]
    fn tcp4_rows() {
        let listen: Vec<u8> = [
            2u32.to_ne_bytes(),
            [127, 0, 0, 1],
            port_word(8080),
            [0, 0, 0, 0],
            port_word(0),
            4242u32.to_ne_bytes(),
        ]
        .concat();
        let established: Vec<u8> = [
            5u32.to_ne_bytes(),
            [192, 168, 1, 5],
            port_word(51_000),
            [140, 82, 112, 3],
            port_word(443),
            99u32.to_ne_bytes(),
        ]
        .concat();
        let mut buf = table(&[listen, established]);
        buf.extend_from_slice(&[1, 2, 3]); // trailing slack is ignored
        let rows = parse_table(Table::Tcp4, &buf);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].pid, 4242);
        assert_eq!(rows[0].local_addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(rows[0].local_port, 8080);
        assert_eq!(rows[0].tcp_state, Some(TcpState::Listen));
        assert_eq!(rows[0].remote_addr, None);
        assert_eq!(rows[1].tcp_state, Some(TcpState::Established));
        assert_eq!(
            rows[1].remote_addr,
            Some(IpAddr::V4(Ipv4Addr::new(140, 82, 112, 3)))
        );
        assert_eq!((rows[1].local_port, rows[1].remote_port), (51_000, 443));
    }

    #[test]
    fn tcp6_and_udp_rows() {
        let mut mapped = [0u8; 16];
        mapped[10] = 0xff;
        mapped[11] = 0xff;
        mapped[12..].copy_from_slice(&[10, 0, 0, 2]);
        let tcp6: Vec<u8> = [
            &Ipv6Addr::UNSPECIFIED.octets()[..],
            &0u32.to_ne_bytes(),
            &port_word(3000),
            &mapped,
            &0u32.to_ne_bytes(),
            &port_word(5432),
            &11u32.to_ne_bytes(),
            &77u32.to_ne_bytes(),
        ]
        .concat();
        let rows = parse_table(Table::Tcp6, &table(&[tcp6]));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].local_addr, IpAddr::V6(Ipv6Addr::UNSPECIFIED));
        assert_eq!(rows[0].local_port, 3000);
        assert_eq!(
            rows[0].remote_addr,
            Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2)))
        );
        assert_eq!(rows[0].remote_port, 5432);
        assert_eq!(rows[0].tcp_state, Some(TcpState::TimeWait));
        assert_eq!(rows[0].pid, 77);

        let udp4: Vec<u8> = [[0, 0, 0, 0], port_word(5353), 12u32.to_ne_bytes()].concat();
        let rows = parse_table(Table::Udp4, &table(&[udp4]));
        assert_eq!(rows[0].protocol, SocketProtocol::Udp);
        assert_eq!((rows[0].local_port, rows[0].pid), (5353, 12));
        assert_eq!((rows[0].remote_addr, rows[0].tcp_state), (None, None));

        let udp6: Vec<u8> = [
            &Ipv6Addr::LOCALHOST.octets()[..],
            &0u32.to_ne_bytes(),
            &port_word(53),
            &13u32.to_ne_bytes(),
        ]
        .concat();
        let rows = parse_table(Table::Udp6, &table(&[udp6]));
        assert_eq!(rows[0].local_addr, IpAddr::V6(Ipv6Addr::LOCALHOST));
        assert_eq!((rows[0].local_port, rows[0].pid), (53, 13));
    }

    #[test]
    fn short_or_empty_buffers() {
        assert!(parse_table(Table::Tcp4, &[]).is_empty());
        // Claims 3 rows but holds one partial row.
        let mut buf = 3u32.to_ne_bytes().to_vec();
        buf.extend_from_slice(&[0; 10]);
        assert!(parse_table(Table::Tcp4, &buf).is_empty());
        assert_eq!(tcp_state(12), TcpState::Other(12));
        assert_eq!(Table::Tcp6.family(), 23);
    }
}
