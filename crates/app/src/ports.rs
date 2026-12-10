//! Open Ports data: groups the raw sockets from `launch_macos_ffi::open_sockets` into
//! listening ports, port forwards, UDP ports and outgoing connections, and stops the process
//! behind one (apps through `NSRunningApplication`, anything else with `SIGTERM`/`SIGKILL`).
//!
//! Without root only the user's own processes are visible. Unit tests and headless runs use
//! a fixed sample and record stop requests for [`take_requests`].

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::path::PathBuf;

use launch_macos_ffi::{SignalError, SocketInfo, SocketProtocol, TcpState};

use crate::processes::{self, ProcessEntry};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum PortSection {
    Listening,
    Forwarding,
    Udp,
    Connections,
}

impl PortSection {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Listening => "Listening",
            Self::Forwarding => "Port Forwarding & Tunnels",
            Self::Udp => "UDP",
            Self::Connections => "Outgoing Connections",
        }
    }
}

/// Who can reach a listening port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Exposure {
    /// Loopback only: this Mac.
    Localhost,
    /// A wildcard address: every network this Mac is on.
    AllInterfaces,
    /// One or more specific non-loopback addresses.
    Specific,
}

/// One row on the Open Ports screen.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PortRow {
    pub section: PortSection,
    pub protocol: SocketProtocol,
    /// The local port (listening, forwarding, UDP) or the remote one (connections).
    pub port: u16,
    pub pid: i32,
    pub process: String,
    /// The `.app` bundle when the process is a running app, for its icon and graceful quit.
    pub app_path: Option<PathBuf>,
    pub is_app: bool,
    /// Bound addresses (listening/UDP) or the remote address (connections).
    pub addrs: Vec<IpAddr>,
    pub exposure: Exposure,
    /// Accepted connections (listening) or parallel connections (outgoing).
    pub connections: usize,
    /// What kind of forward or tunnel this listener is, when recognisable.
    pub forward: Option<&'static str>,
}

impl PortRow {
    /// `localhost:3000`, `*:5353`, `140.82.112.3:443`.
    pub(crate) fn address_label(&self) -> String {
        let host = match self.section {
            PortSection::Connections => self
                .addrs
                .first()
                .map_or_else(|| "?".to_owned(), |a| bracket(*a)),
            _ => match self.exposure {
                Exposure::Localhost => "localhost".to_owned(),
                Exposure::AllInterfaces => "*".to_owned(),
                Exposure::Specific => self
                    .addrs
                    .iter()
                    .find(|a| !a.is_loopback())
                    .map_or_else(|| "?".to_owned(), |a| bracket(*a)),
            },
        };
        format!("{host}:{}", self.port)
    }

    /// The URL to open a listener in the browser.
    pub(crate) fn local_url(&self) -> Option<String> {
        (self.protocol == SocketProtocol::Tcp && self.section != PortSection::Connections)
            .then(|| format!("http://localhost:{}", self.port))
    }

    /// `IPv4 + IPv6` / `IPv4` / `IPv6`.
    pub(crate) fn families(&self) -> &'static str {
        let v4 = self.addrs.iter().any(IpAddr::is_ipv4);
        let v6 = self.addrs.iter().any(IpAddr::is_ipv6);
        match (v4, v6) {
            (true, true) => "IPv4 + IPv6",
            (false, true) => "IPv6",
            _ => "IPv4",
        }
    }
}

fn bracket(addr: IpAddr) -> String {
    match addr {
        IpAddr::V6(v6) => format!("[{v6}]"),
        IpAddr::V4(v4) => v4.to_string(),
    }
}

fn exposure_of(addrs: &[IpAddr]) -> Exposure {
    if addrs.iter().any(IpAddr::is_unspecified) {
        Exposure::AllInterfaces
    } else if addrs.iter().all(IpAddr::is_loopback) {
        Exposure::Localhost
    } else {
        Exposure::Specific
    }
}

/// Recognises forwarding and tunnel processes by name.
pub(crate) fn forward_kind(process: &str) -> Option<&'static str> {
    let p = process.to_ascii_lowercase();
    match p.as_str() {
        "ssh" => Some("SSH tunnel"),
        "kubectl" | "kubefwd" => Some("kubectl port-forward"),
        "cloudflared" => Some("Cloudflare Tunnel"),
        "ngrok" => Some("ngrok"),
        "tailscaled" | "tailscale" => Some("Tailscale"),
        "socat" => Some("socat relay"),
        "limactl" | "colima" => Some("VM port forward"),
        _ if p.starts_with("com.docker") || p.starts_with("vpnkit") || p == "docker" => {
            Some("Docker")
        }
        _ if p.contains("orbstack") => Some("OrbStack"),
        _ => None,
    }
}

/// Groups raw sockets into screen rows, each section sorted by port (connections by
/// process). `names` resolves a PID to its short name; `apps` are the running apps.
pub(crate) fn build_rows(
    sockets: &[SocketInfo],
    apps: &[ProcessEntry],
    mut names: impl FnMut(i32) -> Option<String>,
) -> Vec<PortRow> {
    let app_by_pid: HashMap<i32, &ProcessEntry> = apps.iter().map(|a| (a.pid, a)).collect();
    let mut name_cache: HashMap<i32, String> = HashMap::new();
    let mut name_of = |pid: i32| -> String {
        name_cache
            .entry(pid)
            .or_insert_with(|| {
                app_by_pid
                    .get(&pid)
                    .map(|a| a.name.clone())
                    .or_else(|| names(pid))
                    .unwrap_or_else(|| format!("PID {pid}"))
            })
            .clone()
    };

    // (pid, port) -> addrs, for TCP listeners and bound UDP sockets.
    let mut listeners: BTreeMap<(i32, u16), Vec<IpAddr>> = BTreeMap::new();
    let mut udp: BTreeMap<(i32, u16), Vec<IpAddr>> = BTreeMap::new();
    for s in sockets {
        match (s.protocol, s.tcp_state) {
            (SocketProtocol::Tcp, Some(TcpState::Listen)) if s.local_port != 0 => listeners
                .entry((s.pid, s.local_port))
                .or_default()
                .push(s.local_addr),
            (SocketProtocol::Udp, _) if s.local_port != 0 && s.remote_addr.is_none() => udp
                .entry((s.pid, s.local_port))
                .or_default()
                .push(s.local_addr),
            _ => {}
        }
    }

    // Established TCP: accepted (local port is one of the pid's listeners) or outgoing.
    let mut accepted: HashMap<(i32, u16), usize> = HashMap::new();
    let mut outgoing: BTreeMap<(String, i32, IpAddr, u16), usize> = BTreeMap::new();
    for s in sockets {
        if s.protocol != SocketProtocol::Tcp || s.tcp_state != Some(TcpState::Established) {
            continue;
        }
        let Some(remote) = s.remote_addr else {
            continue;
        };
        if listeners.contains_key(&(s.pid, s.local_port)) {
            *accepted.entry((s.pid, s.local_port)).or_default() += 1;
        } else {
            let name = name_of(s.pid);
            *outgoing
                .entry((name.to_lowercase(), s.pid, remote, s.remote_port))
                .or_default() += 1;
        }
    }

    let mut rows = Vec::new();
    let mut push =
        |section, protocol, pid: i32, port, mut addrs: Vec<IpAddr>, conns, name: String| {
            addrs.sort();
            addrs.dedup();
            let app = app_by_pid.get(&pid);
            rows.push(PortRow {
                section,
                protocol,
                port,
                pid,
                forward: (section != PortSection::Connections)
                    .then(|| forward_kind(&name))
                    .flatten(),
                exposure: exposure_of(&addrs),
                process: name,
                app_path: app.and_then(|a| a.bundle_path.clone()),
                is_app: app.is_some(),
                addrs,
                connections: conns,
            });
        };
    for ((pid, port), addrs) in listeners {
        let name = name_of(pid);
        let section = if forward_kind(&name).is_some() {
            PortSection::Forwarding
        } else {
            PortSection::Listening
        };
        let conns = accepted.get(&(pid, port)).copied().unwrap_or(0);
        push(section, SocketProtocol::Tcp, pid, port, addrs, conns, name);
    }
    for ((pid, port), addrs) in udp {
        let name = name_of(pid);
        push(
            PortSection::Udp,
            SocketProtocol::Udp,
            pid,
            port,
            addrs,
            0,
            name,
        );
    }
    for ((_, pid, remote, port), count) in outgoing {
        let name = name_of(pid);
        push(
            PortSection::Connections,
            SocketProtocol::Tcp,
            pid,
            port,
            vec![remote],
            count,
            name,
        );
    }
    rows.sort_by(|a, b| {
        a.section.cmp(&b.section).then_with(|| match a.section {
            PortSection::Connections => std::cmp::Ordering::Equal, // keep process order
            _ => a.port.cmp(&b.port).then(a.pid.cmp(&b.pid)),
        })
    });
    rows
}

fn simulated() -> bool {
    cfg!(test) || rune::is_headless()
}

/// Reads every open socket the user can see and groups it into rows.
pub(crate) fn scan(apps: &[ProcessEntry]) -> Vec<PortRow> {
    if simulated() {
        return build_rows(&sample_sockets(), apps, sample_name);
    }
    build_rows(
        &launch_macos_ffi::open_sockets(),
        apps,
        launch_macos_ffi::process_name,
    )
}

// ----- stopping ------------------------------------------------------------------------------

/// One recorded stop request from a unit test or headless run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StopRequest {
    pub pid: i32,
    pub force: bool,
}

thread_local! {
    static RECORDED: RefCell<Vec<StopRequest>> = const { RefCell::new(Vec::new()) };
}

/// Stops the process behind a row: running apps are asked to quit (or force quit) through
/// AppKit like Kill Process; other processes get `SIGTERM` (or `SIGKILL`). The PID must still
/// be `row.process`, so a recycled PID is never signalled.
pub(crate) fn stop(row: &PortRow, force: bool) -> Result<(), String> {
    if simulated() {
        RECORDED.with(|r| {
            r.borrow_mut().push(StopRequest {
                pid: row.pid,
                force,
            });
        });
        return Ok(());
    }
    if row.is_app {
        // An app row shows the app's name, so check the PID is still that app instead.
        return match processes::list()
            .iter()
            .find(|e| e.pid == row.pid && e.bundle_path == row.app_path)
        {
            Some(entry) => processes::terminate_entry(entry, force),
            None => Err(format!("{} already exited", row.process)),
        };
    }
    match launch_macos_ffi::process_name(row.pid) {
        Some(name) if name == row.process => {}
        _ => return Err(format!("{} already exited", row.process)),
    }
    launch_macos_ffi::signal_process(row.pid, force).map_err(|err| match err {
        SignalError::NoSuchProcess => format!("{} already exited", row.process),
        SignalError::NotPermitted => format!("Not allowed to stop {}", row.process),
        SignalError::Refused => format!("Launch won't stop {}", row.process),
    })
}

/// Takes and clears the stop requests recorded during tests or headless runs.
#[allow(dead_code)]
pub(crate) fn take_requests() -> Vec<StopRequest> {
    RECORDED.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

// ----- sample data ---------------------------------------------------------------------------

fn sample_name(pid: i32) -> Option<String> {
    Some(
        match pid {
            59446 => "node",
            1207 => "postgres",
            2310 => "ssh",
            2455 => "com.docker.backend",
            3102 => "python3.12",
            _ => return None,
        }
        .to_owned(),
    )
}

fn sample_sockets() -> Vec<SocketInfo> {
    use std::net::{Ipv4Addr, Ipv6Addr};
    let v4 = |a, b, c, d| IpAddr::V4(Ipv4Addr::new(a, b, c, d));
    let any4 = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
    let any6 = IpAddr::V6(Ipv6Addr::UNSPECIFIED);
    let lo4 = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let lo6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
    let listen = |pid, addr, port| SocketInfo {
        pid,
        protocol: SocketProtocol::Tcp,
        local_addr: addr,
        local_port: port,
        remote_addr: None,
        remote_port: 0,
        tcp_state: Some(TcpState::Listen),
    };
    let est = |pid, port, remote, rport| SocketInfo {
        pid,
        protocol: SocketProtocol::Tcp,
        local_addr: lo4,
        local_port: port,
        remote_addr: Some(remote),
        remote_port: rport,
        tcp_state: Some(TcpState::Established),
    };
    let udp = |pid, addr, port| SocketInfo {
        pid,
        protocol: SocketProtocol::Udp,
        local_addr: addr,
        local_port: port,
        remote_addr: None,
        remote_port: 0,
        tcp_state: None,
    };
    vec![
        listen(59446, any4, 3000),
        listen(59446, any6, 3000),
        est(59446, 3000, lo4, 52011),
        est(59446, 3000, lo4, 52012),
        listen(1207, lo4, 5432),
        listen(1207, lo6, 5432),
        listen(3102, v4(192, 168, 1, 23), 8000),
        listen(2310, lo4, 8080),
        listen(2455, any6, 6379),
        est(612, 50433, v4(17, 253, 144, 10), 443),
        est(612, 50434, v4(17, 253, 144, 10), 443),
        est(612, 50440, v4(140, 82, 112, 3), 443),
        est(2310, 50501, v4(203, 0, 113, 7), 22),
        udp(733, any4, 5353),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<PortRow> {
        build_rows(&sample_sockets(), &processes::list(), sample_name)
    }

    #[test]
    fn groups_sockets_into_sections() {
        let rows = rows();
        let summary: Vec<(PortSection, String, &str)> = rows
            .iter()
            .map(|r| (r.section, r.address_label(), r.process.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                (PortSection::Listening, "*:3000".to_owned(), "node"),
                (
                    PortSection::Listening,
                    "localhost:5432".to_owned(),
                    "postgres"
                ),
                (
                    PortSection::Listening,
                    "192.168.1.23:8000".to_owned(),
                    "python3.12"
                ),
                (
                    PortSection::Forwarding,
                    "*:6379".to_owned(),
                    "com.docker.backend"
                ),
                (PortSection::Forwarding, "localhost:8080".to_owned(), "ssh"),
                (PortSection::Udp, "*:5353".to_owned(), "Music"),
                (
                    PortSection::Connections,
                    "17.253.144.10:443".to_owned(),
                    "Safari"
                ),
                (
                    PortSection::Connections,
                    "140.82.112.3:443".to_owned(),
                    "Safari"
                ),
                (PortSection::Connections, "203.0.113.7:22".to_owned(), "ssh"),
            ]
        );
    }

    #[test]
    fn listener_details() {
        let rows = rows();
        let node = &rows[0];
        assert_eq!(node.exposure, Exposure::AllInterfaces);
        assert_eq!(node.families(), "IPv4 + IPv6");
        assert_eq!(node.connections, 2, "two accepted connections");
        assert!(!node.is_app);
        assert_eq!(node.local_url().as_deref(), Some("http://localhost:3000"));
        let pg = &rows[1];
        assert_eq!(pg.exposure, Exposure::Localhost);
        assert_eq!(pg.connections, 0);
        assert_eq!(rows[2].exposure, Exposure::Specific);
        assert_eq!(rows[4].forward, Some("SSH tunnel"));
        assert_eq!(rows[3].forward, Some("Docker"));
        let safari = &rows[6];
        assert!(safari.is_app);
        assert_eq!(safari.connections, 2, "two parallel connections");
        assert_eq!(safari.local_url(), None);
    }

    #[test]
    fn recognises_forwarders() {
        assert_eq!(forward_kind("ssh"), Some("SSH tunnel"));
        assert_eq!(forward_kind("kubectl"), Some("kubectl port-forward"));
        assert_eq!(forward_kind("com.docker.backend"), Some("Docker"));
        assert_eq!(forward_kind("OrbStack Helper"), Some("OrbStack"));
        assert_eq!(forward_kind("node"), None);
    }
}
