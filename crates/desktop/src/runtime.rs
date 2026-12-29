//! Windows presentation boundary. Hosts a framework view on the original STA.
//! Input from the presentation assembly is plain data, never markup or commands.
use serde_json::{Value, json};
use std::{ffi::c_void, os::windows::ffi::OsStrExt, ptr::null_mut};
use windows_sys::{
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemAlloc, CoUninitialize},
            LibraryLoader::{
                LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
                SetDefaultDllDirectories, SetDllDirectoryW,
            },
        },
        UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW},
    },
    core::GUID,
};
type Host = *mut *const *const c_void;
#[link(name = "mscoree", kind = "raw-dylib")]
unsafe extern "system" {
    fn CorBindToRuntimeEx(
        version: *const u16,
        flavor: *const u16,
        flags: u32,
        class: *const GUID,
        iid: *const GUID,
        host: *mut Host,
    ) -> i32;
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Largest dispatch response, in UTF-16 code units, that may cross to
/// the view. Matches the `MaxJsonLength` the view's JSON parser is
/// configured with in view/Bridge.cs; keep the two in sync. A response
/// past the cap is replaced by an error the view can render instead of
/// handing the parser a document it would reject with a raw exception
/// (or allocating without bound on either side of the bridge). The
/// message is bilingual because this boundary has no UI-language
/// context, like the other boundary errors.
const MAX_RESPONSE_UNITS: usize = 16_777_216;
const RESPONSE_TOO_LARGE: &str = "The response was too large to display. The request itself may have completed; check the current state before repeating it. / پاسخ برای نمایش بیش از حد بزرگ بود. ممکن است خود درخواست انجام شده باشد؛ پیش از تکرار، وضعیت فعلی را بررسی کنید.";

fn response_text(answer: &Value, limit: usize) -> String {
    let text = answer.to_string();
    if text.encode_utf16().count() > limit {
        json!({"error":RESPONSE_TOO_LARGE}).to_string()
    } else {
        text
    }
}
pub fn failure(s: &str) {
    // SAFETY: both UTF-16 buffers are terminated and live through MessageBoxW.
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(s).as_ptr(),
            wide("RustDeck Systems").as_ptr(),
            MB_ICONERROR,
        );
    }
}
extern "system" fn dispatch(p: *const u16, n: i32) -> *mut u16 {
    if p.is_null() || !(0..=1048576).contains(&n) {
        return null_mut();
    }
    // SAFETY: the managed delegate pins its LPWStr for this call and passes UTF-16 code units.
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, n as usize) });
    let answer = serde_json::from_str::<Value>(&text)
        .map_err(|e| e.to_string())
        .and_then(super::handle)
        .unwrap_or_else(|e| json!({"error":e}));
    let buf = wide(&response_text(&answer, MAX_RESPONSE_UNITS));
    // SAFETY: ownership of this buffer passes to Marshal.FreeCoTaskMem on return.
    unsafe {
        let dest = CoTaskMemAlloc(buf.len() * 2).cast::<u16>();
        if !dest.is_null() {
            std::ptr::copy_nonoverlapping(buf.as_ptr(), dest, buf.len());
        }
        dest
    }
}
/// What CoInitializeEx left us responsible for. S_OK and S_FALSE both own a
/// balancing CoUninitialize; RPC_E_CHANGED_MODE means another apartment mode
/// already owns this thread, so we must neither uninitialize nor pretend the
/// STA the WPF view needs was established.
#[derive(Debug, PartialEq)]
enum ComInit {
    Owned,
    ChangedMode,
    Failed(i32),
}

fn classify_com(hr: i32) -> ComInit {
    if hr >= 0 {
        ComInit::Owned
    } else if hr == RPC_E_CHANGED_MODE {
        ComInit::ChangedMode
    } else {
        ComInit::Failed(hr)
    }
}

/// A managed entry point that returns nonzero, or a host that never ran, is a
/// startup failure even when every HRESULT along the way succeeded.
fn startup_result(hr: i32, managed: Option<u32>) -> Result<(), String> {
    if hr < 0 {
        return Err(format!(
            "Windows presentation could not start (0x{hr:08X}). Check .NET Framework 4.8 and the portable files.\nنمایش ویندوز شروع نشد. ‎.NET Framework 4.8‎ و فایل‌های نسخهٔ portable را بررسی کنید."
        ));
    }
    match managed {
        Some(0) => Ok(()),
        Some(code) => Err(format!(
            "The RustDeck view exited with code {code} instead of running. Check .NET Framework 4.8 and the portable files.\nنمای RustDeck به‌جای اجرا با کد {code} خارج شد. ‎.NET Framework 4.8‎ و فایل‌های نسخهٔ portable را بررسی کنید."
        )),
        None => Err(
            "Windows presentation could not start: the runtime host was unavailable. Check .NET Framework 4.8 and the portable files.\nنمایش ویندوز شروع نشد: میزبان runtime در دسترس نبود. ‎.NET Framework 4.8‎ و فایل‌های نسخهٔ portable را بررسی کنید."
                .into(),
        ),
    }
}

/// Keep native DLL resolution to the application directory and System32:
/// never the current directory or PATH, where a planted DLL in a download
/// folder could otherwise shadow a system library. The view assembly itself
/// is loaded by absolute path beside the executable, so the portable layout
/// is unchanged. Residual risk, documented in the README: anyone who can
/// write to the portable folder can still replace the unsigned view DLL.
fn restrict_dll_search() {
    // SAFETY: both calls take only flags / a terminated empty string and
    // affect only this process. Failure leaves the OS default search order;
    // startup continues rather than failing on a hardening step.
    unsafe {
        let _ = SetDllDirectoryW(wide("").as_ptr());
        let _ = SetDefaultDllDirectories(
            LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
    }
}

pub fn run() -> Result<(), String> {
    restrict_dll_search();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let path = exe.with_file_name("RustDeck.View.dll");
    if !path.is_file() {
        return Err(
            "RustDeck.View.dll is missing. Extract the complete package before starting.\nفایل RustDeck.View.dll وجود ندارد. پیش از اجرا، کل بسته را استخراج کنید.".into(),
        );
    }
    let file: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut host: Host = null_mut();
    let cls = GUID::from_u128(0x90f1a06e_7712_4762_86b5_7a5eba6bdb02);
    let iid = GUID::from_u128(0x90f1a06c_7712_4762_86b5_7a5eba6bdb02);
    // SAFETY: ICLRRuntimeHost inherits IUnknown. Slots 3 and 11 are Start and
    // ExecuteInDefaultAppDomain. The pinned function address is valid for this process.
    unsafe {
        let init = classify_com(CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32));
        if init != ComInit::Owned {
            // ChangedMode: the thread already belongs to another apartment;
            // starting an STA WPF view here would fail obscurely inside the
            // CLR, so report it plainly. Nothing was initialized by us, so
            // there is no CoUninitialize to balance.
            let code = match init {
                ComInit::ChangedMode => RPC_E_CHANGED_MODE,
                ComInit::Failed(hr) => hr,
                ComInit::Owned => unreachable!(),
            };
            return Err(format!(
                "Windows presentation could not start: COM initialization failed (0x{code:08X}).\nنمایش ویندوز شروع نشد: راه‌اندازی COM ناموفق بود."
            ));
        }
        let mut managed = None;
        let mut hr = CorBindToRuntimeEx(
            wide("v4.0.30319").as_ptr(),
            wide("wks").as_ptr(),
            0,
            &cls,
            &iid,
            &mut host,
        );
        if hr >= 0 && !host.is_null() {
            let vt = *host;
            let start: extern "system" fn(Host) -> i32 = std::mem::transmute(*vt.add(3));
            let execute: extern "system" fn(
                Host,
                *const u16,
                *const u16,
                *const u16,
                *const u16,
                *mut u32,
            ) -> i32 = std::mem::transmute(*vt.add(11));
            let release: extern "system" fn(Host) -> u32 = std::mem::transmute(*vt.add(2));
            hr = start(host);
            if hr >= 0 {
                let mut ret = 0;
                hr = execute(
                    host,
                    file.as_ptr(),
                    wide("RustDeck.View").as_ptr(),
                    wide("Run").as_ptr(),
                    wide(&(dispatch as *const () as usize).to_string()).as_ptr(),
                    &mut ret,
                );
                if hr >= 0 {
                    managed = Some(ret);
                }
            }
            release(host);
        }
        CoUninitialize();
        startup_result(hr, managed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn com_initialization_outcomes_are_classified() {
        assert_eq!(classify_com(0), ComInit::Owned); // S_OK
        assert_eq!(classify_com(1), ComInit::Owned); // S_FALSE, still balanced
        assert_eq!(classify_com(RPC_E_CHANGED_MODE), ComInit::ChangedMode);
        assert_eq!(classify_com(-2147467259), ComInit::Failed(-2147467259));
    }
    #[test]
    fn oversized_responses_become_a_renderable_error() {
        let small = json!({"error":"nope"});
        assert_eq!(response_text(&small, 64), small.to_string());
        // Exactly at the limit still crosses; one unit past it does not.
        let exact = json!("12345678");
        assert_eq!(response_text(&exact, 10), exact.to_string());
        let over = json!("123456789");
        let capped: Value = serde_json::from_str(&response_text(&over, 10)).unwrap();
        assert_eq!(capped["error"], json!(RESPONSE_TOO_LARGE));
        // The cap counts UTF-16 units, as the view's parser does: an
        // astral character is two units, not one.
        let astral = json!("\u{1F600}\u{1F600}\u{1F600}");
        assert!(response_text(&astral, 7).contains("too large"));
        assert_eq!(response_text(&astral, 8), astral.to_string());
        // The replacement itself is far below the real cap.
        assert!(json!({"error":RESPONSE_TOO_LARGE}).to_string().len() < MAX_RESPONSE_UNITS);
    }
    #[test]
    fn managed_failure_is_not_reported_as_success() {
        assert!(startup_result(0, Some(0)).is_ok());
        assert!(startup_result(0, Some(1)).is_err());
        assert!(startup_result(0, None).is_err());
        assert!(startup_result(-2147467259, Some(0)).is_err());
    }
}
