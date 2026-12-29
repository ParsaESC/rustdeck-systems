//! Explicit opt-in GPU backdrop. The caller must keep an opaque alternative
//! until Running, and detach on transparency policy changes and before close.
use rf_glass::{GlassState, LookParams};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND},
        System::Threading::GetCurrentProcessId,
        UI::WindowsAndMessaging::{GetPropW, IsWindow, RemovePropW, SetPropW},
    },
    core::w,
};

/// Window property carrying the incarnation token of the cached tint. A
/// window property lives and dies with its window, so a recycled HWND does
/// not carry the previous window's token and a stale cache entry can never
/// validate against the new window. The version is in the name: another
/// meaning of the value would be another name.
macro_rules! tint_prop {
    () => {
        w!("RustDeck.GlassTint.v1")
    };
}

#[derive(Clone, Copy)]
struct Tint {
    dark: bool,
    /// Token stamped on the window when this entry was recorded. Zero means
    /// stamping failed; such an entry is never trusted to skip set_dark.
    token: usize,
}

thread_local! {
    // Called on the window thread. Avoid queuing GPU commands on every paint.
    static TINTS: RefCell<BTreeMap<isize, Tint>> = const { RefCell::new(BTreeMap::new()) };
    static NEXT_TOKEN: Cell<u32> = const { Cell::new(1) };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cache {
    /// No entry for this HWND; nothing cached can be reused.
    Absent,
    /// Entry token matches the token stamped on the live window: the entry
    /// belongs to this window incarnation.
    Validated,
    /// Entry exists but could not be stamped, so it cannot be tied to this
    /// incarnation; never skip set_dark on its word.
    Unvalidated,
    /// Entry token does not match the live window: the HWND was recycled
    /// (or the stamp was removed) and the entry is stale.
    Stale,
}

fn classify(cached: Option<Tint>, stamped: usize) -> Cache {
    match cached {
        None => Cache::Absent,
        Some(tint) if tint.token == 0 => Cache::Unvalidated,
        Some(tint) if tint.token == stamped => Cache::Validated,
        Some(_) => Cache::Stale,
    }
}

/// Whether the tint must be (re)sent to the engine. Only a validated entry
/// for the same window incarnation with the same tint may skip it.
fn tint_needs_update(cache: Cache, cached: Option<Tint>, dark: bool) -> bool {
    !(cache == Cache::Validated && cached.is_some_and(|tint| tint.dark == dark))
}

fn handle(hwnd: isize) -> HWND {
    HWND(hwnd as *mut _)
}

fn window_alive(hwnd: isize) -> bool {
    // SAFETY: IsWindow only validates the opaque handle.
    hwnd != 0 && unsafe { IsWindow(Some(handle(hwnd))) }.as_bool()
}

fn stamped_token(hwnd: isize) -> usize {
    // SAFETY: GetPropW reads a property value; it retains nothing. A missing
    // property reads back as a null handle, i.e. token zero.
    unsafe { GetPropW(handle(hwnd), tint_prop!()) }.0 as usize
}

/// Stamp a fresh incarnation token on the window and return it, or zero if
/// the stamp failed (the caller then records an unvalidated entry).
fn stamp(hwnd: isize) -> usize {
    // The process id in the high half keeps another RustDeck process's
    // stamp on a recycled HWND from validating against this cache.
    let sequence = NEXT_TOKEN.with(|next| {
        let mut sequence = next.get();
        if sequence == 0 {
            sequence = 1;
        }
        next.set(sequence.wrapping_add(1));
        sequence
    });
    // SAFETY: reads the calling process id; no pointers are involved.
    let token = ((unsafe { GetCurrentProcessId() } as usize) << 32) | sequence as usize;
    // SAFETY: the token is an opaque value stored on the window; it is never
    // dereferenced and dies with the window.
    let stamped = unsafe { SetPropW(handle(hwnd), tint_prop!(), Some(HANDLE(token as *mut _))) };
    if stamped.is_ok() { token } else { 0 }
}

/// Remove our stamp, but only while it still carries our token: a recycled
/// window's property is not ours to remove.
fn unstamp(hwnd: isize, token: usize) {
    if token != 0 && stamped_token(hwnd) == token {
        // SAFETY: removes the property value stamped above; nothing is freed.
        let _ = unsafe { RemovePropW(handle(hwnd), tint_prop!()) };
    }
}

fn cached_tint(hwnd: isize) -> Option<Tint> {
    TINTS.with_borrow(|map| map.get(&hwnd).copied())
}

fn record_tint(hwnd: isize, dark: bool, token: usize) {
    TINTS.with_borrow_mut(|map| map.insert(hwnd, Tint { dark, token }));
}

fn forget_tint(hwnd: isize) {
    TINTS.with_borrow_mut(|map| map.remove(&hwnd));
}

/// Drop cache and engine state that cannot belong to the live window at
/// this HWND. Returns the cache classification to proceed with.
fn drop_stale(hwnd: isize) -> Cache {
    let cached = cached_tint(hwnd);
    let cache = classify(cached, stamped_token(hwnd));
    if cache == Cache::Stale {
        // The HWND was recycled: the engine state keyed by it belongs to
        // the previous window, so clear it before it can be mistaken for
        // this window's glass, and never reuse the cached tint.
        rf_glass::detach(hwnd);
        forget_tint(hwnd);
        return Cache::Absent;
    }
    cache
}

/// Values are percentages in the order frost, tint, refraction, saturation.
/// A failed attachment stays failed until an explicit detach and retry.
/// Call on the window thread, as the tint cache is thread-local.
pub fn glass(hwnd: isize, dark: bool, params: Option<[f32; 4]>) -> bool {
    if !window_alive(hwnd) {
        // The window is gone; its cache entry and any engine state keyed by
        // the handle are stale and must not greet a recycled HWND.
        forget_tint(hwnd);
        if !matches!(rf_glass::state(hwnd), GlassState::Off) {
            rf_glass::detach(hwnd);
        }
        return false;
    }
    // Prune entries whose windows have died so the cache cannot grow or
    // outlive its windows. A recycled handle is caught by drop_stale.
    TINTS.with_borrow_mut(|map| map.retain(|&other, _| other == hwnd || window_alive(other)));
    let cache = drop_stale(hwnd);
    let cached = cached_tint(hwnd);
    let state = rf_glass::state(hwnd);
    let Some([frost, tint, refraction, saturation]) = params else {
        if !matches!(state, GlassState::Off) {
            rf_glass::detach(hwnd);
        }
        // Always clear the entry and stamp, even when the engine was
        // already Off: leaving them behind is what lets a recycled HWND
        // inherit a stale tint.
        if let Some(tint) = cached {
            unstamp(hwnd, tint.token);
        }
        forget_tint(hwnd);
        return false;
    };
    if matches!(state, GlassState::Failed(_)) {
        if cache == Cache::Absent {
            // Tie the failure to this window incarnation, so a recycled
            // HWND is detected as stale and may retry, while this window
            // stays failed until an explicit detach.
            let token = stamp(hwnd);
            record_tint(hwnd, dark, token);
        }
        return false;
    }
    rf_glass::set_look(LookParams {
        frost,
        tint,
        refraction,
        saturation,
    });
    if matches!(state, GlassState::Off) {
        if !rf_glass::attach(hwnd, dark) {
            let token = stamp(hwnd);
            record_tint(hwnd, dark, token);
            return false;
        }
        rf_glass::set_freeze_when_behind(true);
        rf_glass::set_freezable(hwnd, true);
        // A validated entry already carries this window's stamp; any other
        // entry gets a fresh token for this incarnation.
        let token = match (cache, cached) {
            (Cache::Validated, Some(tint)) => tint.token,
            _ => stamp(hwnd),
        };
        record_tint(hwnd, dark, token);
    } else {
        if tint_needs_update(cache, cached, dark) {
            rf_glass::set_dark(hwnd, dark);
        }
        let token = match (cache, cached) {
            (Cache::Validated, Some(tint)) => tint.token,
            // Absent or unvalidated: stamp now so later calls can validate
            // against this incarnation. The tint above was sent regardless.
            _ => stamp(hwnd),
        };
        record_tint(hwnd, dark, token);
    }
    matches!(rf_glass::state(hwnd), GlassState::Running)
}

/// Poll briefly while true. Stop polling on both success and failure.
pub fn glass_starting(hwnd: isize) -> bool {
    if !window_alive(hwnd) {
        forget_tint(hwnd);
        if !matches!(rf_glass::state(hwnd), GlassState::Off) {
            rf_glass::detach(hwnd);
        }
        return false;
    }
    // A recycled handle's stale engine state is cleared, not reported as
    // this window starting.
    let _ = drop_stale(hwnd);
    matches!(rf_glass::state(hwnd), GlassState::Starting)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_window_never_opens_capture() {
        assert!(!glass(0, true, Some([50.; 4])));
        assert!(!glass(0, true, None));
        assert!(!glass_starting(0));
    }

    #[test]
    fn recycled_hwnd_cannot_reuse_stale_tint() {
        let cached = Some(Tint {
            dark: true,
            token: 7,
        });
        // Same window incarnation: the stamp still matches.
        assert_eq!(classify(cached, 7), Cache::Validated);
        assert!(!tint_needs_update(Cache::Validated, cached, true));
        assert!(tint_needs_update(Cache::Validated, cached, false));
        // Recycled HWND: the new window carries no stamp, or a different
        // one. Even with the same tint, the cached entry must not be reused.
        for stamped in [0, 8] {
            assert_eq!(classify(cached, stamped), Cache::Stale);
            assert!(tint_needs_update(Cache::Stale, cached, true));
        }
        // An entry that could not be stamped is never trusted, and an
        // absent entry has nothing to reuse.
        let unstamped = Some(Tint {
            dark: true,
            token: 0,
        });
        assert_eq!(classify(unstamped, 0), Cache::Unvalidated);
        assert!(tint_needs_update(Cache::Unvalidated, unstamped, true));
        assert_eq!(classify(None, 7), Cache::Absent);
        assert!(tint_needs_update(Cache::Absent, None, true));
    }
}
