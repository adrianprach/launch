//! COM for the Windows backends: each thread that calls Core Audio or WMI joins the
//! multithreaded apartment once and leaves it when the thread ends. A thread that already
//! chose a single-threaded apartment (a UI thread) keeps it; COM calls work there too.

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

struct Apartment {
    /// Whether this thread's `CoInitializeEx` succeeded and must be paired with
    /// `CoUninitialize` when the thread ends.
    joined: bool,
    usable: bool,
}

impl Apartment {
    #[allow(unsafe_code)]
    fn join() -> Self {
        // SAFETY: `CoInitializeEx` with no reserved pointer only changes this thread's COM state;
        // it is called once per thread (thread-local below) and paired with `CoUninitialize` in
        // `Drop` only when it succeeded. `RPC_E_CHANGED_MODE` means the thread is already in
        // another apartment, which stays usable and must not be uninitialized by us.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            joined: hr.is_ok(),
            usable: hr.is_ok() || hr == RPC_E_CHANGED_MODE,
        }
    }
}

impl Drop for Apartment {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if self.joined {
            // SAFETY: pairs the successful `CoInitializeEx` in `join` on this same thread (a
            // thread-local destructor runs on its own thread); COM objects made by this module's
            // callers never outlive the call that made them.
            unsafe { CoUninitialize() };
        }
    }
}

thread_local! {
    static APARTMENT: Apartment = Apartment::join();
}

/// Makes sure this thread may make COM calls. `false` if COM could not be initialized.
pub(crate) fn ensure() -> bool {
    APARTMENT.with(|a| a.usable)
}
