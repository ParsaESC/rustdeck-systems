//! Push-only MMDevice and endpoint volume notifications.
//! No callbacks hold Rust window pointers, query a device or wait on a lock.
use crate::{Apartment, audio, error};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, PROPERTYKEY, WPARAM},
        Media::Audio::{Endpoints::*, *},
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
    core::{PCWSTR, implement},
};

#[implement(IMMNotificationClient, IAudioEndpointVolumeCallback)]
struct Listener {
    window: isize,
    message: u32,
}

impl Listener {
    fn post(&self, kind: usize) -> windows::core::Result<()> {
        // SAFETY: user32 validates the opaque HWND. No pointers or borrowed
        // callback buffers cross threads, and stale messages carry no data.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(self.window as *mut _)),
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
    _apartment: Apartment,
}

impl Drop for Subscription {
    fn drop(&mut self) {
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
    let apartment = Apartment::new()?;
    let devices = audio::enumerator()?;
    let notifier: IMMNotificationClient = Listener {
        window: hwnd,
        message: msg,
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
        _apartment: apartment,
    };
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
            subscription.refresh().unwrap();
        }
        unsafe { DestroyWindow(hidden) }.unwrap();
    }
}
