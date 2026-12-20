//! Network availability and power (sleep/wake) monitoring.

use crate::manager::Manager;

/// Keeps OS registrations alive; dropping it unregisters them.
pub struct Monitors {
    #[cfg(windows)]
    _inner: windows_impl::Registrations,
}

pub fn start(mgr: Manager) -> Monitors {
    #[cfg(windows)]
    {
        Monitors { _inner: windows_impl::start(mgr) }
    }
    #[cfg(not(windows))]
    {
        let _ = mgr;
        Monitors {}
    }
}

#[cfg(windows)]
mod windows_impl {
    use crate::manager::Manager;
    use std::ffi::c_void;
    use std::sync::Mutex;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, HANDLE, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        CancelMibChangeNotify2, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
        GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH, MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE,
        NotifyIpInterfaceChange,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6};
    use windows_sys::Win32::System::Power::{
        DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY, PowerRegisterSuspendResumeNotification,
        PowerUnregisterSuspendResumeNotification,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    };

    const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;

    struct Shared {
        mgr: Manager,
        last_online: Mutex<bool>,
        /// Bumped by every change notification; the debounce thread only acts on the latest.
        pending: Mutex<u64>,
    }

    pub struct Registrations {
        notify: HANDLE,
        power: HPOWERNOTIFY,
        _params: Box<DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS>,
    }

    unsafe impl Send for Registrations {}

    impl Drop for Registrations {
        fn drop(&mut self) {
            unsafe {
                if !self.notify.is_null() {
                    CancelMibChangeNotify2(self.notify);
                }
                if self.power != 0 {
                    PowerUnregisterSuspendResumeNotification(self.power);
                }
            }
        }
    }

    pub fn start(mgr: Manager) -> Registrations {
        // Like v1.0, only transitions change the manager's state (it starts out online).
        let online = has_active_interface();
        // Leaked on purpose: OS callbacks may still fire while unregistering.
        let shared: &'static Shared =
            Box::leak(Box::new(Shared { mgr, last_online: Mutex::new(online), pending: Mutex::new(0) }));
        let ctx = shared as *const Shared as *const c_void;

        let mut notify: HANDLE = std::ptr::null_mut();
        unsafe {
            NotifyIpInterfaceChange(AF_UNSPEC, Some(on_interface_change), ctx, false, &mut notify);
        }

        let mut params = Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(on_power_event),
            Context: ctx as *mut c_void,
        });
        let mut power: HPOWERNOTIFY = 0;
        unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                &mut *params as *mut DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS as HANDLE,
                &mut power as *mut HPOWERNOTIFY as *mut *mut c_void,
            );
        }

        // Light fallback in case an adapter silently loses its address.
        std::thread::Builder::new()
            .name("netmon-poll".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(15));
                    evaluate(shared);
                }
            })
            .ok();

        Registrations { notify, power, _params: params }
    }

    fn evaluate(shared: &Shared) {
        let online = has_active_interface();
        let mut last = shared.last_online.lock().unwrap_or_else(|e| e.into_inner());
        if *last != online {
            *last = online;
            drop(last);
            shared.mgr.set_online(online);
        }
    }

    unsafe extern "system" fn on_interface_change(ctx: *const c_void, _row: *const MIB_IPINTERFACE_ROW, _kind: MIB_NOTIFICATION_TYPE) {
        let shared: &'static Shared = unsafe { &*(ctx as *const Shared) };
        // Debounce bursts: evaluate once the network settles for 1.2 s.
        let ticket = {
            let mut pending = shared.pending.lock().unwrap_or_else(|e| e.into_inner());
            *pending += 1;
            *pending
        };
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1200));
            if *shared.pending.lock().unwrap_or_else(|e| e.into_inner()) == ticket {
                evaluate(shared);
            }
        });
    }

    unsafe extern "system" fn on_power_event(ctx: *const c_void, kind: u32, _setting: *const c_void) -> u32 {
        let shared: &Shared = unsafe { &*(ctx as *const Shared) };
        match kind {
            PBT_APMSUSPEND => shared.mgr.set_sleeping(true),
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => shared.mgr.set_sleeping(false),
            _ => {}
        }
        0
    }

    /// True when some non-loopback adapter is up with a routable (non link-local) address.
    fn has_active_interface() -> bool {
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size: u32 = 16 * 1024;
        for _ in 0..3 {
            let mut buf: Vec<u64> = vec![0; (size as usize).div_ceil(8)];
            let first = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
            let rc = unsafe { GetAdaptersAddresses(AF_UNSPEC as u32, flags, std::ptr::null(), first, &mut size) };
            if rc == ERROR_BUFFER_OVERFLOW {
                continue;
            }
            if rc != NO_ERROR {
                return true;
            }
            let mut adapter = first as *const IP_ADAPTER_ADDRESSES_LH;
            while !adapter.is_null() {
                let a = unsafe { &*adapter };
                if a.OperStatus == IfOperStatusUp && a.IfType != IF_TYPE_SOFTWARE_LOOPBACK {
                    let mut unicast = a.FirstUnicastAddress;
                    while !unicast.is_null() {
                        let u = unsafe { &*unicast };
                        if is_routable(u.Address.lpSockaddr as *const c_void) {
                            return true;
                        }
                        unicast = u.Next;
                    }
                }
                adapter = a.Next;
            }
            return false;
        }
        true
    }

    fn is_routable(sockaddr: *const c_void) -> bool {
        if sockaddr.is_null() {
            return false;
        }
        unsafe {
            let family = *(sockaddr as *const u16);
            if family == AF_INET {
                let sin = &*(sockaddr as *const SOCKADDR_IN);
                let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                !ip.is_loopback() && !ip.is_link_local()
            } else if family == AF_INET6 {
                let sin6 = &*(sockaddr as *const SOCKADDR_IN6);
                let ip = std::net::Ipv6Addr::from(sin6.sin6_addr.u.Byte);
                !ip.is_loopback() && !ip.is_unicast_link_local()
            } else {
                false
            }
        }
    }

}
