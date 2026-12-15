//! Single-instance lock and IPC handoff across invocations.
//!
//! Currently backed by `windows_single_instance` on Windows; non-Windows targets are no-ops
//! (Linux uses `crates/app/src/single_instance.rs` over a Unix socket).

use std::path::Path;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstanceCommand {
    Show = 1,
    Toggle = 2,
    Clipboard = 3,
    Snippets = 4,
    Panel = 5,
}

impl InstanceCommand {
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub(crate) fn from_usize(value: usize) -> Option<Self> {
        match value {
            1 => Some(Self::Show),
            2 => Some(Self::Toggle),
            3 => Some(Self::Clipboard),
            4 => Some(Self::Snippets),
            5 => Some(Self::Panel),
            _ => None,
        }
    }
}

pub struct InstanceLock {
    #[cfg(target_os = "windows")]
    inner: crate::windows_single_instance::LockInner,
}

pub struct InstanceGuard {
    #[cfg(target_os = "windows")]
    _inner: crate::windows_single_instance::ListenerInner,
}

#[allow(unused_variables)]
pub fn try_acquire_or_notify(data_dir: &Path, command: InstanceCommand) -> Option<InstanceLock> {
    #[cfg(target_os = "windows")]
    {
        crate::windows_single_instance::try_acquire_or_notify(data_dir, command)
            .map(|inner| InstanceLock { inner })
    }
    #[cfg(not(target_os = "windows"))]
    {
        Some(InstanceLock {})
    }
}

impl InstanceLock {
    #[allow(unused_variables)]
    pub fn listen(
        self,
        on_command: impl Fn(InstanceCommand) + Send + 'static,
    ) -> Option<InstanceGuard> {
        #[cfg(target_os = "windows")]
        {
            crate::windows_single_instance::listen(self.inner, on_command)
                .map(|inner| InstanceGuard { _inner: inner })
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }
}
