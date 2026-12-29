//! Push-only MMDevice and endpoint volume notifications.
//! No callbacks hold Rust window pointers, query a device or wait on a lock.
//! A callback only checks that the target window is still the same live
//! window incarnation that subscribed, then posts a data-free message.
use crate::{Apartment, audio, error};
use std::sync::atomic::{AtomicU32, Ordering};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, PROPERTYKEY, WPARAM},
        Media::Audio::{Endpoints::*, *},
        System::Threading::GetCurrentProcessId,
        UI::WindowsAndMessaging::{
            GetPropW, GetWindowThreadProcessId, IsWindow, PostMessageW, RemovePropW, SetPropW,
            WM_APP,
        },
    },
    core::{PCWSTR, implement, w},
};

/// Window property carrying the subscription's incarnation token. A window
/// property lives and dies with its window, so a recycled HWND does not
/// carry the previous window's token. The version is in the name: another
/// meaning of the value would be another name.
macro_rules! event_prop {
    () => {
        w!("RustDeck.Events.v1")
    };
}

/// Identity of the subscribing window, captured once at subscribe time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct WindowIdentity {
    pid: u32,
    tid: u32,
    /// Token stamped on the window as a property. Never zero.
    token: usize,
}

static NEXT_TOKEN: AtomicU32 = AtomicU32::new(1);

fn next_token(pid: u32) -> usize {
    // The process id in the high half keeps another RustDeck process's
    // stamp on a recycled HWND from validating against this subscription.
    loop {
        let sequence = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
        if sequence != 0 {
            return ((pid as usize) << 32) | sequence as usize;
        }
    }
}

fn handle(window: isize) -> HWND {
    HWND(window as *mut _)
}

/// Process and thread owning the live window at this handle, if any.
fn window_owner(window: isize) -> Option<(u32, u32)> {
    // SAFETY: both calls only validate and describe the opaque handle; the
    // process id output is a live writable u32 for the call.
    unsafe {
        if window == 0 || !IsWindow(Some(handle(window))).as_bool() {
            return None;
        }
        let mut pid = 0;
        let tid = GetWindowThreadProcessId(handle(window), Some(&mut pid));
        (tid != 0 && pid != 0).then_some((pid, tid))
    }
}

fn stamped_token(window: isize) -> usize {
    // SAFETY: GetPropW reads a property value; it retains nothing. A missing
    // property reads back as a null handle, i.e. token zero.
    unsafe { GetPropW(handle(window), event_prop!()) }.0 as usize
}

/// Whether a callback may post to the window now. The window must still be
/// alive, still belong to the subscribing process and thread, and still
/// carry this subscription's stamp. A destroyed window, or a recycled HWND
/// now owned by another window (even in this process and thread), fails
/// the stamp check and receives nothing.
fn may_post(captured: WindowIdentity, current: Option<(u32, u32)>, stamped: usize) -> bool {
    captured.token != 0
        && current == Some((captured.pid, captured.tid))
        && stamped == captured.token
}

/// Remove our stamp, but only while it still carries our token: a recycled
/// window's property is not ours to remove.
fn unstamp(window: isize, token: usize) {
    if token != 0 && stamped_token(window) == token {
        // SAFETY: removes the property value stamped at subscribe time;
        // nothing is freed.
        let _ = unsafe { RemovePropW(handle(window), event_prop!()) };
    }
}

/// Stamp guard for subscribe(): removes the stamp again if subscribing
/// fails partway, so a failed subscription leaves the window untouched.
struct StampGuard {
    window: isize,
    token: usize,
    armed: bool,
}

impl Drop for StampGuard {
    fn drop(&mut self) {
        if self.armed {
            unstamp(self.window, self.token);
        }
    }
}

#[implement(IMMNotificationClient, IAudioEndpointVolumeCallback)]
struct Listener {
    window: isize,
    message: u32,
    identity: WindowIdentity,
}

impl Listener {
    fn post(&self, kind: usize) -> windows::core::Result<()> {
        // Validate before posting: the subscription may outlive its window,
        // and the handle may since have been recycled for another window.
        // These are short user32 reads with no lock and no device query, as
        // callbacks require. Dropping the subscription before destroying
        // the window remains the caller's contract; this check covers a
        // window that is already gone when a callback fires.
        if !may_post(
            self.identity,
            window_owner(self.window),
            stamped_token(self.window),
        ) {
            return Ok(());
        }
        // SAFETY: the handle was just validated as our live window. No
        // pointers or borrowed callback buffers cross threads, and the
        // message carries no data beyond the notification kind.
        let _ = unsafe {
            PostMessageW(
                Some(handle(self.window)),
                self.message,
                WPARAM(kind),
                LPARAM(0),
            )
        };
        Ok(())
    }
}

impl IMMNotificationClient_Impl for Listener_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        self.post(1)
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        self.post(1)
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        self.post(1)
    }
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        _: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender {
            self.post(1)
        } else {
            Ok(())
        }
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, key: &PROPERTYKEY) -> windows::core::Result<()> {
        if *key == windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName {
            self.post(1)
        } else {
            Ok(())
        }
    }
}
impl IAudioEndpointVolumeCallback_Impl for Listener_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        self.post(2)
    }
}

/// Drop on the creating thread before destroying the window. All COM references
/// are fields declared before the apartment, so the apartment is released last.
pub struct Subscription {
    notifier: IMMNotificationClient,
    callback: IAudioEndpointVolumeCallback,
    endpoints: Vec<IAudioEndpointVolume>,
    devices: IMMDeviceEnumerator,
    window: isize,
    message: u32,
    identity: WindowIdentity,
    _apartment: Apartment,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // Remove the stamp first, so a callback already in flight on an
        // audio thread fails validation instead of posting to a window
        // whose subscription is going away.
        unstamp(self.window, self.identity.token);
        // SAFETY: all registrations are paired and both callback references
        // remain alive until the last unregister call has completed.
        unsafe {
            let _ = self
                .devices
                .UnregisterEndpointNotificationCallback(&self.notifier);
            for endpoint in &self.endpoints {
                let _ = endpoint.UnregisterControlChangeNotify(&self.callback);
            }
        }
    }
}

/// On wParam 1, renew this guard to cover newly attached endpoints.
/// On wParam 2, refresh the current output without changing its identity.
pub fn subscribe(hwnd: isize, msg: u32) -> Result<Subscription, String> {
    use windows::core::Interface;
    if hwnd == 0 || !(WM_APP..=0xbfff).contains(&msg) {
        return Err("2: Expected a private window message".into());
    }
    // The target must be a live window of this process: callbacks validate
    // against this identity before posting, so a stale or foreign handle
    // is rejected here instead of silently receiving nothing (or, after
    // recycling, posting into another window).
    let (pid, tid) = window_owner(hwnd).ok_or("2: Expected a live window")?;
    // SAFETY: reads the calling process id; no pointers are involved.
    if pid != unsafe { GetCurrentProcessId() } {
        return Err("2: Expected a window owned by this process".into());
    }
    let identity = WindowIdentity {
        pid,
        tid,
        token: next_token(pid),
    };
    // SAFETY: the token is an opaque value stored on the window; it is
    // never dereferenced and dies with the window.
    unsafe {
        SetPropW(
            handle(hwnd),
            event_prop!(),
            Some(HANDLE(identity.token as *mut _)),
        )
    }
    .map_err(|e| error("SetPropW (event window)", e))?;
    // Until the Subscription exists, any failure removes the stamp again.
    let mut stamp = StampGuard {
        window: hwnd,
        token: identity.token,
        armed: true,
    };
    let apartment = Apartment::new()?;
    let devices = audio::enumerator()?;
    let notifier: IMMNotificationClient = Listener {
        window: hwnd,
        message: msg,
        identity,
    }
    .into();
    let callback = notifier
        .cast()
        .map_err(|e| error("IAudioEndpointVolumeCallback", e))?;
    // SAFETY: Subscription keeps both the enumerator and listener alive.
    unsafe { devices.RegisterEndpointNotificationCallback(&notifier) }
        .map_err(|e| error("RegisterEndpointNotificationCallback", e))?;
    let mut guard = Subscription {
        notifier,
        callback,
        endpoints: Vec::new(),
        devices,
        window: hwnd,
        message: msg,
        identity,
        _apartment: apartment,
    };
    // The subscription now owns the stamp and removes it on drop. Note the
    // refresh below may still fail; dropping the guard then unstamps.
    stamp.armed = false;
    // Initial per-endpoint failures do not fail the whole subscription; the
    // device notifier still reports topology changes and a later refresh
    // retries. Only an enumeration failure above is fatal here.
    let _ = guard.refresh()?;
    Ok(guard)
}

impl Subscription {
    /// Refresh device subscriptions in response to a topology change.
    ///
    /// New registrations are made first, under a fresh callback, and the old
    /// set is unregistered only once its replacement exists. Unregistering
    /// first and then failing to re-register used to leave volume state
    /// silently stale. Per-endpoint failures are returned as `skipped`
    /// reasons instead of being swallowed; if every new registration fails
    /// while an old set exists, the old set stays in place and the caller is
    /// told, so the UI can mark the state stale rather than trust it.
    pub fn refresh(&mut self) -> Result<Vec<String>, String> {
        use windows::core::Interface;
        let (devices, mut skipped) = audio::active(&self.devices)?;
        let listener: IMMNotificationClient = Listener {
            window: self.window,
            message: self.message,
            identity: self.identity,
        }
        .into();
        let callback: IAudioEndpointVolumeCallback = listener
            .cast()
            .map_err(|e| error("IAudioEndpointVolumeCallback", e))?;
        let mut fresh = Vec::new();
        // SAFETY: all changes happen outside callbacks in the parent
        // apartment. The fresh callback is a distinct object from the old
        // one, so unregistering the old set cannot remove a new registration
        // on the same underlying endpoint.
        unsafe {
            for device in &devices {
                match audio::activate(device).and_then(|endpoint| {
                    endpoint
                        .RegisterControlChangeNotify(&callback)
                        .map(|()| endpoint)
                        .map_err(|e| error("RegisterControlChangeNotify", e))
                }) {
                    Ok(endpoint) => fresh.push(endpoint),
                    Err(e) => skipped.push(e),
                }
            }
            if fresh.is_empty() && !self.endpoints.is_empty() && !skipped.is_empty() {
                // Keep the working old subscriptions; report why the new
                // set could not replace them.
                return Ok(skipped);
            }
            for endpoint in self.endpoints.drain(..) {
                let _ = endpoint.UnregisterControlChangeNotify(&self.callback);
            }
        }
        self.callback = callback;
        self.endpoints = fresh;
        Ok(skipped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callbacks_never_post_to_a_stale_or_recycled_window() {
        let captured = WindowIdentity {
            pid: 10,
            tid: 20,
            token: 30,
        };
        // The same live window incarnation may be posted to.
        assert!(may_post(captured, Some((10, 20)), 30));
        // Destroyed window: no owner, no stamp.
        assert!(!may_post(captured, None, 0));
        // Recycled HWND in the same process and thread: owner matches, but
        // the new window does not carry this subscription's stamp.
        assert!(!may_post(captured, Some((10, 20)), 0));
        assert!(!may_post(captured, Some((10, 20)), 31));
        // Recycled HWND owned by another process or thread.
        assert!(!may_post(captured, Some((11, 20)), 30));
        assert!(!may_post(captured, Some((10, 21)), 30));
        // A zero token is never a valid stamp.
        let unstamped = WindowIdentity {
            token: 0,
            ..captured
        };
        assert!(!may_post(unstamped, Some((10, 20)), 0));
    }
    #[test]
    #[ignore = "read-only Core Audio subscription on an interactive Windows desktop"]
    fn register_refresh_and_unsubscribe() {
        use windows::{Win32::UI::WindowsAndMessaging::*, core::w};
        // SAFETY: private message-only window created and destroyed on this
        // test thread. No callback survives the subscription scope.
        let hidden = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                WINDOW_STYLE(0),
                0,
                0,
                1,
                1,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .unwrap();
        {
            let mut subscription = subscribe(hidden.0 as isize, WM_APP + 100).unwrap();
            assert_ne!(stamped_token(hidden.0 as isize), 0);
            subscription.refresh().unwrap();
        }
        // Dropping the subscription removes its stamp from the window.
        assert_eq!(stamped_token(hidden.0 as isize), 0);
        unsafe { DestroyWindow(hidden) }.unwrap();
        // A destroyed handle is rejected instead of subscribed.
        assert!(subscribe(hidden.0 as isize, WM_APP + 100).is_err());
    }
}
