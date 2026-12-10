//! Linux backends for the crate's cross-platform API: System Monitor counters and Open Ports,
//! read from `/proc` (plain file reads), and process signals through `rustix`'s safe
//! `kill_process`. No `unsafe`, no child processes, no network.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use crate::{
    CpuTicks, MemoryUsage, ProcessUsage, SignalError, SocketInfo, SocketProtocol, TcpState,
};

/// Cumulative CPU time across all cores from `/proc/stat`'s `cpu` line, in clock ticks.
pub(crate) fn cpu_ticks() -> Option<CpuTicks> {
    parse_cpu_ticks(&std::fs::read_to_string("/proc/stat").ok()?)
}

fn parse_cpu_ticks(stat: &str) -> Option<CpuTicks> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .map(|f| f.parse().unwrap_or(0))
        .collect();
    // user nice system idle iowait irq softirq steal (guest time is already inside user).
    let total: u64 = fields.iter().take(8).sum();
    let idle = fields.get(3).copied().unwrap_or(0) + fields.get(4).copied().unwrap_or(0);
    (total > 0).then(|| CpuTicks {
        busy: total.saturating_sub(idle),
        total,
    })
}

/// Memory in use (`MemTotal - MemAvailable`, what `free` calls used) and installed memory.
pub(crate) fn memory() -> Option<MemoryUsage> {
    parse_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

fn parse_meminfo(text: &str) -> Option<MemoryUsage> {
    let total = status_kb(text, "MemTotal")? * 1024;
    let available = status_kb(text, "MemAvailable")? * 1024;
    Some(MemoryUsage {
        used_bytes: total.saturating_sub(available),
        total_bytes: total,
    })
}

/// CPU time (user + system) and resident memory of `pid`.
pub(crate) fn process(pid: i32) -> Option<ProcessUsage> {
    if pid <= 0 {
        return None;
    }
    let dir = Path::new("/proc").join(pid.to_string());
    let stat = std::fs::read_to_string(dir.join("stat")).ok()?;
    let ticks = parse_process_ticks(&stat)?;
    let hz = rustix::param::clock_ticks_per_second().max(1);
    let status = std::fs::read_to_string(dir.join("status")).unwrap_or_default();
    Some(ProcessUsage {
        cpu_time_ns: ticks.saturating_mul(1_000_000_000) / hz,
        footprint_bytes: status_kb(&status, "VmRSS").unwrap_or(0) * 1024,
    })
}

/// `utime + stime` from `/proc/<pid>/stat`. The name in parentheses may contain spaces, so
/// fields are counted from its closing `)`.
fn parse_process_ticks(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After ')': state is field 3, so utime (14) and stime (15) are at 11 and 12.
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some(utime + stime)
}

/// A `Key:   123 kB` line's number (`/proc/meminfo`, `/proc/<pid>/status`).
fn status_kb(status: &str, key: &str) -> Option<u64> {
    status
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// The executable's file name (`node`, `python3.12`), else `comm`.
pub(crate) fn process_name(pid: i32) -> Option<String> {
    if pid <= 0 {
        return None;
    }
    let dir = Path::new("/proc").join(pid.to_string());
    if let Ok(exe) = std::fs::read_link(dir.join("exe"))
        && let Some(name) = exe.file_name().and_then(|n| n.to_str())
    {
        let name = name.strip_suffix(" (deleted)").unwrap_or(name);
        if !name.is_empty() {
            return Some(name.to_owned());
        }
    }
    let comm = std::fs::read_to_string(dir.join("comm")).ok()?;
    let comm = comm.trim();
    (!comm.is_empty()).then(|| comm.to_owned())
}

/// TCP and UDP sockets of the user's own processes: `/proc/net/{tcp,tcp6,udp,udp6}` give the
/// sockets, `/proc/<pid>/fd` links (`socket:[inode]`, readable only for own processes) say
/// whose they are.
pub(crate) fn open_sockets() -> Vec<SocketInfo> {
    let tables: Vec<(String, SocketProtocol)> = [
        ("/proc/net/tcp", SocketProtocol::Tcp),
        ("/proc/net/tcp6", SocketProtocol::Tcp),
        ("/proc/net/udp", SocketProtocol::Udp),
        ("/proc/net/udp6", SocketProtocol::Udp),
    ]
    .into_iter()
    .filter_map(|(file, protocol)| Some((std::fs::read_to_string(file).ok()?, protocol)))
    .collect();
    let wanted: HashSet<u64> = tables
        .iter()
        .flat_map(|(table, _)| table.lines().skip(1))
        .filter_map(|line| line.split_whitespace().nth(9)?.parse().ok())
        .filter(|inode| *inode != 0)
        .collect();
    let owners = socket_owners(&wanted);
    if owners.is_empty() {
        return Vec::new();
    }
    tables
        .iter()
        .flat_map(|(table, protocol)| parse_socket_table(table, *protocol, &owners))
        .collect()
}

/// This user's processes, from `/proc` (other users' `fd` and `exe` can't be read anyway).
pub(crate) fn own_pids() -> Vec<i32> {
    use std::os::unix::fs::MetadataExt;
    let Ok(own_uid) = std::fs::metadata("/proc/self").map(|m| m.uid()) else {
        return Vec::new();
    };
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    procs
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<i32>().ok()?;
            (entry.metadata().ok()?.uid() == own_uid).then_some(pid)
        })
        .collect()
}

/// Socket inode → owning PID for the `wanted` inodes, from this user's processes' `fd` links.
/// Stops as soon as every wanted socket has an owner.
fn socket_owners(wanted: &HashSet<u64>) -> HashMap<u64, i32> {
    let mut owners = HashMap::new();
    if wanted.is_empty() {
        return owners;
    }
    for pid in own_pids() {
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            if let Ok(target) = std::fs::read_link(fd.path())
                && let Some(inode) = target
                    .to_str()
                    .and_then(|t| t.strip_prefix("socket:["))
                    .and_then(|t| t.strip_suffix(']'))
                    .and_then(|t| t.parse::<u64>().ok())
                && wanted.contains(&inode)
            {
                owners.entry(inode).or_insert(pid);
            }
        }
        if owners.len() == wanted.len() {
            break;
        }
    }
    owners
}

fn parse_socket_table(
    table: &str,
    protocol: SocketProtocol,
    owners: &HashMap<u64, i32>,
) -> Vec<SocketInfo> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (local_addr, local_port) = parse_endpoint(f.get(1)?)?;
            let (remote_addr, remote_port) = parse_endpoint(f.get(2)?)?;
            let state = u8::from_str_radix(f.get(3)?, 16).ok()?;
            let inode: u64 = f.get(9)?.parse().ok()?;
            let pid = *owners.get(&inode)?;
            let connected = remote_port != 0 || !remote_addr.is_unspecified();
            Some(SocketInfo {
                pid,
                protocol,
                local_addr,
                local_port,
                remote_addr: connected.then_some(remote_addr),
                remote_port,
                tcp_state: (protocol == SocketProtocol::Tcp).then(|| tcp_state(state)),
            })
        })
        .collect()
}

/// `0100007F:1F90` → `127.0.0.1:8080`. Addresses are 32-bit words in host byte order;
/// IPv4-mapped IPv6 addresses come back as IPv4.
fn parse_endpoint(field: &str) -> Option<(IpAddr, u16)> {
    let (addr, port) = field.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let ip = match addr.len() {
        8 => IpAddr::V4(Ipv4Addr::from(
            u32::from_str_radix(addr, 16).ok()?.to_ne_bytes(),
        )),
        32 => {
            let mut bytes = [0u8; 16];
            for (i, chunk) in bytes.chunks_mut(4).enumerate() {
                let word = u32::from_str_radix(addr.get(i * 8..i * 8 + 8)?, 16).ok()?;
                chunk.copy_from_slice(&word.to_ne_bytes());
            }
            let v6 = Ipv6Addr::from(bytes);
            v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4)
        }
        _ => return None,
    };
    Some((ip, port))
}

fn tcp_state(state: u8) -> TcpState {
    match state {
        0x01 => TcpState::Established,
        0x02 => TcpState::SynSent,
        0x03 => TcpState::SynReceived,
        0x04 => TcpState::FinWait1,
        0x05 => TcpState::FinWait2,
        0x06 => TcpState::TimeWait,
        0x07 => TcpState::Closed,
        0x08 => TcpState::CloseWait,
        0x09 => TcpState::LastAck,
        0x0A => TcpState::Listen,
        0x0B => TcpState::Closing,
        other => TcpState::Other(i32::from(other)),
    }
}

/// `SIGTERM`, or `SIGKILL` when `force`, to exactly one process. Refuses PID <= 1 and Launch
/// itself; the kernel refuses other users' processes.
/// Callers go through `signal_process`, which refuses PID <= 1 and Launch itself first.
pub(crate) fn signal(pid: i32, force: bool) -> Result<(), SignalError> {
    let target = rustix::process::Pid::from_raw(pid).ok_or(SignalError::Refused)?;
    let sig = if force {
        rustix::process::Signal::KILL
    } else {
        rustix::process::Signal::TERM
    };
    rustix::process::kill_process(target, sig).map_err(|err| match err {
        rustix::io::Errno::SRCH => SignalError::NoSuchProcess,
        rustix::io::Errno::PERM => SignalError::NotPermitted,
        _ => SignalError::Refused,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_and_memory_counters_parse() {
        let stat = "cpu  100 5 50 800 20 3 2 0 0 0\ncpu0 1 2 3 4\n";
        assert_eq!(
            parse_cpu_ticks(stat),
            Some(CpuTicks {
                busy: 160,
                total: 980
            })
        );
        let meminfo = "MemTotal:       16000 kB\nMemFree:  1000 kB\nMemAvailable:   6000 kB\n";
        assert_eq!(
            parse_meminfo(meminfo),
            Some(MemoryUsage {
                used_bytes: 10_000 * 1024,
                total_bytes: 16_000 * 1024
            })
        );
    }

    #[test]
    fn process_ticks_skip_names_with_spaces() {
        let stat = "4242 (Web Content (x)) S 1 2 3 4 5 6 7 8 9 10 250 40 0 0 20 0";
        assert_eq!(parse_process_ticks(stat), Some(290));
    }

    #[test]
    fn socket_tables_map_to_owners() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   \
            0: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 111 1\n   \
            1: 0100007F:0BB8 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0 222 1\n   \
            2: 00000000:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 999 1\n";
        let owners = HashMap::from([(111, 7), (222, 7)]);
        let rows = parse_socket_table(tcp, SocketProtocol::Tcp, &owners);
        assert_eq!(rows.len(), 2, "root's sshd socket has no visible owner");
        if cfg!(target_endian = "little") {
            assert_eq!(rows[0].local_addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
        }
        assert_eq!(rows[0].local_port, 3000);
        assert_eq!(rows[0].tcp_state, Some(TcpState::Listen));
        assert_eq!(rows[0].remote_addr, None);
        assert_eq!(rows[1].tcp_state, Some(TcpState::Established));
        assert_eq!(rows[1].remote_port, 0xD431);
        assert!(rows[1].remote_addr.is_some());
    }

    #[test]
    fn ipv6_wildcard_and_mapped_addresses() {
        let any = parse_endpoint("00000000000000000000000000000000:1F90").unwrap();
        assert_eq!(any, (IpAddr::V6(Ipv6Addr::UNSPECIFIED), 8080));
        if cfg!(target_endian = "little") {
            let mapped = parse_endpoint("0000000000000000FFFF00000100007F:0050").unwrap();
            assert_eq!(mapped, (IpAddr::V4(Ipv4Addr::LOCALHOST), 80));
        }
    }

    #[test]
    fn refuses_init_and_itself() {
        assert_eq!(crate::signal_process(1, false), Err(SignalError::Refused));
        assert_eq!(
            crate::signal_process(std::process::id() as i32, true),
            Err(SignalError::Refused)
        );
    }
}
