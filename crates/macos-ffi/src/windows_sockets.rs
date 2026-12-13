//! Windows Open Ports: `GetExtendedTcpTable` (`TCP_TABLE_OWNER_PID_ALL`) and
//! `GetExtendedUdpTable` (`UDP_TABLE_OWNER_PID`) for IPv4 and IPv6. Rows are parsed by
//! [`crate::windows_logic::parse_table`]; only sockets of processes in Launch's own session
//! (the signed-in user's, not services in session 0) are kept, as macOS and Linux list only
//! the user's own processes.

use std::collections::HashMap;

use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};

use crate::SocketInfo;
use crate::windows_logic::{Table, parse_table};
use crate::windows_usage::session_of;

/// One table's raw bytes, grown and retried while the system says the buffer is too small
/// (sockets open between the size query and the read).
#[allow(unsafe_code)]
fn read_table(table: Table) -> Option<Vec<u8>> {
    let mut size = 0u32;
    for _ in 0..4 {
        // `u32` words keep the buffer 4-byte aligned like the MIB structs.
        let mut words = vec![0u32; (size as usize).div_ceil(4).max(1)];
        let mut len = (words.len() * 4) as u32;
        let ptr = Some(words.as_mut_ptr().cast());
        // SAFETY: `ptr` points to `len` writable bytes owned by `words`; the API writes at
        // most `len` bytes and stores the needed size in `len` when that is too small.
        let rc = unsafe {
            match table {
                Table::Tcp4 | Table::Tcp6 => GetExtendedTcpTable(
                    ptr,
                    &mut len,
                    false,
                    table.family(),
                    TCP_TABLE_OWNER_PID_ALL,
                    0,
                ),
                Table::Udp4 | Table::Udp6 => GetExtendedUdpTable(
                    ptr,
                    &mut len,
                    false,
                    table.family(),
                    UDP_TABLE_OWNER_PID,
                    0,
                ),
            }
        };
        if rc == NO_ERROR.0 {
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
            return Some(bytes[..(len as usize).min(bytes.len())].to_vec());
        }
        if rc != ERROR_INSUFFICIENT_BUFFER.0 {
            return None;
        }
        size = len.saturating_add(1024);
    }
    None
}

pub(crate) fn open_sockets() -> Vec<SocketInfo> {
    let Some(mine) = session_of(std::process::id()) else {
        return Vec::new();
    };
    let mut sessions: HashMap<i32, bool> = HashMap::new();
    [Table::Tcp4, Table::Tcp6, Table::Udp4, Table::Udp6]
        .into_iter()
        .filter_map(read_table_rows)
        .flatten()
        .filter(|s| {
            *sessions.entry(s.pid).or_insert_with(|| {
                s.pid > 4 && u32::try_from(s.pid).is_ok_and(|pid| session_of(pid) == Some(mine))
            })
        })
        .collect()
}

fn read_table_rows(table: Table) -> Option<Vec<SocketInfo>> {
    read_table(table).map(|buf| parse_table(table, &buf))
}
