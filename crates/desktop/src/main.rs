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
    // Same schema validation `ui::tokens()` applies to the shipped tokens:
    // malformed JSON or a schema-invalid document is an error the caller
    // can render, never a panic or silently accepted tokens.
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("Invalid design tokens: {e}"))?;
    ui::validate_tokens(&value).map_err(|e| format!("Invalid design tokens: {e}"))?;
    Ok(value)
}

/// Bilingual (both languages: this boundary has no UI-language context
/// yet) rejection for a malformed request value.
const INVALID_REQUEST: &str =
    "Invalid request value. Nothing was changed. / مقدار درخواست نامعتبر است. چیزی تغییر نکرد.";

/// The action and its value from a request. `a` must be a string and
/// `v`, when present, must be a string; a wrong-typed value is rejected
/// instead of being coerced to an empty action/value.
fn action_value(request: &Value) -> Result<(&str, &str), String> {
    let action = request["a"].as_str().ok_or(INVALID_REQUEST)?;
    let val = match request.get("v") {
        None => "",
        Some(Value::String(v)) => v,
        _ => return Err(INVALID_REQUEST.into()),
    };
    Ok((action, val))
}

/// Optional typed fields the view sends with dispatch requests. When
/// present they must have the expected type; a malformed `seq`, `fa` or
/// `hwnd` is rejected instead of being coerced (echoed as null, read as
/// English, or treated as no window).
fn check_dispatch_fields(request: &Value) -> Result<(), String> {
    if let Some(seq) = request.get("seq")
        && seq.as_i64().is_none()
    {
        return Err(INVALID_REQUEST.into());
    }
    if let Some(fa) = request.get("fa")
        && fa.as_bool().is_none()
    {
        return Err(INVALID_REQUEST.into());
    }
    if let Some(hwnd) = request.get("hwnd")
        && hwnd.as_i64().is_none()
    {
        return Err(INVALID_REQUEST.into());
    }
    Ok(())
}

/// Glass parameters: absent/null detaches (the view's explicit signal),
/// otherwise exactly four numbers. A malformed value is rejected
/// instead of being coerced to a detach.
fn glass_params(request: &Value) -> Result<Option<[f32; 4]>, String> {
    match &request["params"] {
        Value::Null => Ok(None),
        params => serde_json::from_value(params.clone())
            .map(Some)
            .map_err(|_| INVALID_REQUEST.to_string()),
    }
}

/// Traffic counters cross the bridge as decimal strings, never JSON
/// numbers: the view's JSON parser reads numbers through a double, so a
/// u64 counter above 2^53 would lose its low bits before the view ever
/// saw it. The view parses the strings back to an exact integer.
fn counters_json(rx: u64, tx: u64) -> Value {
    json!({"rx":rx.to_string(),"tx":tx.to_string()})
}

fn handle(request: Value) -> Result<Value, String> {
    let (action, val) = action_value(&request)?;
    match action {
        "counters" => {
            if !request["v"].is_string() {
                return Err(INVALID_REQUEST.into());
            }
            let (rx, tx) = deck_windows::network::counters(val)?;
            return Ok(counters_json(rx, tx));
        }
        "tokens" => {
            let tokens = parse_tokens(ui::TOKENS)?;
            return Ok(
                json!({"tokens":tokens,"theme":ui::look::theme(),"lang":ui::look::language(),"path":ui::look::path(),"debug":cfg!(debug_assertions)}),
            );
        }
        "glass" => {
            let params = glass_params(&request)?;
            let h = request["hwnd"].as_i64().ok_or(INVALID_REQUEST)? as isize;
            let dark = request["dark"].as_bool().ok_or(INVALID_REQUEST)?;
            let running = deck_windows::glass(h, dark, params);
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
    check_dispatch_fields(&request)?;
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
/// The documented uninstall contract (docs/addon.md, exercised by
/// packaging/test-addon.ps1) is `--uninstall` as the sole argument: the
/// host asks the add-on to exit so it can be removed. Anywhere else it
/// is not an uninstall request — a CLI invocation mentioning it must
/// fail as an unknown argument, and host theme/language arguments must
/// still launch the GUI — never a silent exit that looks like success.
fn is_uninstall(args: &[String]) -> bool {
    args == ["--uninstall"]
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if is_uninstall(&args) {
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
    fn malformed_request_values_are_rejected_not_coerced() {
        assert_eq!(
            action_value(&json!({"a": "mode", "v": "1"})),
            Ok(("mode", "1"))
        );
        // `v` may be omitted (tokens/stop), but not wrong-typed.
        assert_eq!(action_value(&json!({"a": "tokens"})), Ok(("tokens", "")));
        for bad in [
            json!({}),
            json!({"a": 3, "v": "1"}),
            json!({"a": null}),
            json!({"a": "mode", "v": 1}),
            json!({"a": "mode", "v": true}),
            json!({"a": "mode", "v": null}),
            json!("mode"),
        ] {
            assert!(action_value(&bad).is_err(), "{bad}");
        }
        // Dispatch fields: absent is fine, wrong-typed is not.
        assert!(check_dispatch_fields(&json!({"a": "start"})).is_ok());
        assert!(check_dispatch_fields(&json!({"seq": 4, "fa": true, "hwnd": 12})).is_ok());
        for bad in [
            json!({"seq": "4"}),
            json!({"seq": 1.5}),
            json!({"fa": "yes"}),
            json!({"hwnd": "12"}),
            json!({"hwnd": null}),
        ] {
            assert!(check_dispatch_fields(&bad).is_err(), "{bad}");
        }
        // Glass: null/absent detaches, four numbers attach, anything
        // else is rejected instead of detaching.
        assert_eq!(glass_params(&json!({"a": "glass"})), Ok(None));
        assert_eq!(glass_params(&json!({"params": null})), Ok(None));
        assert_eq!(
            glass_params(&json!({"params": [1, 2.5, 3, 4]})),
            Ok(Some([1.0, 2.5, 3.0, 4.0]))
        );
        for bad in [
            json!({"params": [1, 2, 3]}),
            json!({"params": [1, 2, 3, 4, 5]}),
            json!({"params": "glass"}),
            json!({"params": [1, "2", 3, 4]}),
        ] {
            assert!(glass_params(&bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn counters_cross_the_bridge_as_exact_strings() {
        // 2^53 + 1 is the first integer a JSON number read through a
        // double cannot represent; as a string it survives exactly.
        let value = counters_json((1 << 53) + 1, u64::MAX);
        assert_eq!(value["rx"], json!("9007199254740993"));
        assert_eq!(value["tx"], json!("18446744073709551615"));
        assert!(value["rx"].is_string() && value["tx"].is_string());
    }
    #[test]
    fn uninstall_is_only_the_standalone_argument() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_uninstall(&args(&["--uninstall"])));
        for other in [
            args(&[]),
            args(&["--uninstall", "extra"]),
            args(&["controls", "--uninstall"]),
            args(&["--theme", "system", "--uninstall"]),
            args(&["--uninstall=true"]),
        ] {
            assert!(!is_uninstall(&other), "{other:?}");
        }
    }
    #[test]
    fn invalid_tokens_are_an_error_not_a_panic() {
        assert!(parse_tokens("not json").is_err());
        // Valid JSON that violates the token schema is also an error.
        assert!(parse_tokens(r#"{"a":1}"#).is_err());
        assert!(parse_tokens(ui::TOKENS).is_ok());
    }
}
