#![windows_subsystem = "windows"]
mod internet;
mod pages;
mod runtime;
mod state;
use serde_json::{Value, json};
use state::App;
use std::cell::RefCell;
thread_local! { static STATE:RefCell<Option<App>>=const{RefCell::new(None)}; }

const REENTRANT: &str = "RustDeck is already handling a request.";

/// Borrow the app slot without panicking. The dispatch entry point is called
/// from managed code under `panic = "abort"`, so a nested call while a
/// dispatch is in flight (or any other double borrow) must come back as an
/// error the caller can render, never as a RefCell panic that kills the app.
fn with_slot<T, R>(
    cell: &RefCell<Option<T>>,
    f: impl FnOnce(&mut Option<T>) -> Result<R, String>,
) -> Result<R, String> {
    match cell.try_borrow_mut() {
        Ok(mut slot) => f(&mut slot),
        Err(_) => Err(REENTRANT.into()),
    }
}

fn parse_tokens(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| format!("Invalid design tokens: {e}"))
}

fn handle(request: Value) -> Result<Value, String> {
    let action = request["a"].as_str().unwrap_or_default();
    let val = request["v"].as_str().unwrap_or_default();
    match action {
        "counters" => {
            let (rx, tx) = deck_windows::network::counters(val)?;
            return Ok(json!({"rx":rx,"tx":tx}));
        }
        "tokens" => {
            let tokens = parse_tokens(ui::TOKENS)?;
            return Ok(
                json!({"tokens":tokens,"theme":ui::look::theme(),"lang":ui::look::language(),"path":ui::look::path(),"debug":cfg!(debug_assertions)}),
            );
        }
        "glass" => {
            let params = serde_json::from_value(request["params"].clone()).ok();
            let h = request["hwnd"].as_i64().unwrap_or_default() as isize;
            let running = deck_windows::glass(h, request["dark"] == true, params);
            return Ok(json!({"starting":deck_windows::glass_starting(h),"running":running}));
        }
        "stop" => {
            // Drop the app after releasing the borrow, as before.
            let taken = STATE.with(|s| with_slot(s, |slot| Ok(slot.take())))?;
            drop(taken);
            return Ok(json!({}));
        }
        _ => {}
    }
    STATE.with(|s| {
        with_slot(s, |slot| {
            if slot.is_none() {
                *slot = Some(App::new(&request)?);
            }
            match slot.as_mut() {
                Some(app) => app.dispatch(action, val, &request),
                None => Err("RustDeck state is unavailable.".into()),
            }
        })
    })
}
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--uninstall") {
        return;
    }
    if !args.is_empty()
        && !args.iter().any(|a| {
            a == "--theme"
                || a == "--lang"
                || a.starts_with("--theme=")
                || a.starts_with("--lang=")
                || a == "--settings"
        })
    {
        // SAFETY: attach only to the caller's console. No new console is created.
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(u32::MAX);
        }
        std::process::exit(deck_cli::run());
    }
    if let Err(e) = runtime::run() {
        runtime::failure(&e);
    }
}
mod edit;
mod history;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_dispatch_is_an_error_not_a_panic() {
        let cell = RefCell::new(Some(1));
        let outer = with_slot(&cell, |slot| {
            // A nested call while the slot is borrowed must be refused.
            let nested = with_slot(&cell, |_| Ok::<(), String>(()));
            assert_eq!(nested, Err(REENTRANT.to_string()));
            *slot = Some(2);
            Ok::<_, String>(())
        });
        assert_eq!(outer, Ok(()));
        assert_eq!(*cell.borrow(), Some(2));
    }
    #[test]
    fn invalid_tokens_are_an_error_not_a_panic() {
        assert!(parse_tokens("not json").is_err());
        assert_eq!(parse_tokens(r#"{"a":1}"#), Ok(json!({"a": 1})));
    }
}
