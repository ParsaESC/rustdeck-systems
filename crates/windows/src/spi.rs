//! SystemParametersInfoW actions have different conventions even for scalars.
//! See https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-systemparametersinfow
use serde_json::{Value, json};
use windows::Win32::UI::WindowsAndMessaging::*;

enum Encoding {
    Ui,
    Pv,
    // Most Boolean actions use pvParam, but a few require uiParam.
    Bool,
    UiBool,
    Lines,
}

struct Action {
    get: SYSTEM_PARAMETERS_INFO_ACTION,
    set: SYSTEM_PARAMETERS_INFO_ACTION,
    encoding: Encoding,
}

fn action(id: &str) -> Result<Action, String> {
    use Encoding::*;
    let (get, set, encoding) = match id {
        "mouse.speed" => (SPI_GETMOUSESPEED, SPI_SETMOUSESPEED, Pv),
        "mouse.lines" => (SPI_GETWHEELSCROLLLINES, SPI_SETWHEELSCROLLLINES, Lines),
        "mouse.chars" => (SPI_GETWHEELSCROLLCHARS, SPI_SETWHEELSCROLLCHARS, Ui),
        "mouse.locate" => (SPI_GETMOUSESONAR, SPI_SETMOUSESONAR, Bool),
        "mouse.hideTyping" => (SPI_GETMOUSEVANISH, SPI_SETMOUSEVANISH, Bool),
        "keyboard.delay" => (SPI_GETKEYBOARDDELAY, SPI_SETKEYBOARDDELAY, Ui),
        "keyboard.rate" => (SPI_GETKEYBOARDSPEED, SPI_SETKEYBOARDSPEED, Ui),
        "keyboard.cues" => (SPI_GETKEYBOARDCUES, SPI_SETKEYBOARDCUES, Bool),
        "mouse.snap" => (SPI_GETSNAPTODEFBUTTON, SPI_SETSNAPTODEFBUTTON, UiBool),
        "mouse.clickLock" => (SPI_GETMOUSECLICKLOCK, SPI_SETMOUSECLICKLOCK, Bool),
        "mouse.shadow" => (SPI_GETCURSORSHADOW, SPI_SETCURSORSHADOW, Bool),
        "mouse.hoverTime" => (SPI_GETMOUSEHOVERTIME, SPI_SETMOUSEHOVERTIME, Ui),
        "mouse.hoverWidth" => (SPI_GETMOUSEHOVERWIDTH, SPI_SETMOUSEHOVERWIDTH, Ui),
        "mouse.hoverHeight" => (SPI_GETMOUSEHOVERHEIGHT, SPI_SETMOUSEHOVERHEIGHT, Ui),
        "keyboard.preference" => (SPI_GETKEYBOARDPREF, SPI_SETKEYBOARDPREF, UiBool),
        "accessibility.animations" => {
            (SPI_GETCLIENTAREAANIMATION, SPI_SETCLIENTAREAANIMATION, Bool)
        }
        "accessibility.showSounds" => (SPI_GETSHOWSOUNDS, SPI_SETSHOWSOUNDS, UiBool),
        "accessibility.focusWidth" => (SPI_GETFOCUSBORDERWIDTH, SPI_SETFOCUSBORDERWIDTH, Pv),
        "accessibility.focusHeight" => (SPI_GETFOCUSBORDERHEIGHT, SPI_SETFOCUSBORDERHEIGHT, Pv),
        "accessibility.messageDuration" => (SPI_GETMESSAGEDURATION, SPI_SETMESSAGEDURATION, Pv),
        "effects.comboAnimation" => (SPI_GETCOMBOBOXANIMATION, SPI_SETCOMBOBOXANIMATION, Bool),
        "effects.smoothLists" => (
            SPI_GETLISTBOXSMOOTHSCROLLING,
            SPI_SETLISTBOXSMOOTHSCROLLING,
            Bool,
        ),
        "effects.menuAnimation" => (SPI_GETMENUANIMATION, SPI_SETMENUANIMATION, Bool),
        "effects.menuFade" => (SPI_GETMENUFADE, SPI_SETMENUFADE, Bool),
        "effects.selectionFade" => (SPI_GETSELECTIONFADE, SPI_SETSELECTIONFADE, Bool),
        "effects.tooltipAnimation" => (SPI_GETTOOLTIPANIMATION, SPI_SETTOOLTIPANIMATION, Bool),
        "effects.tooltipFade" => (SPI_GETTOOLTIPFADE, SPI_SETTOOLTIPFADE, Bool),
        "effects.menuDelay" => (SPI_GETMENUSHOWDELAY, SPI_SETMENUSHOWDELAY, Ui),
        "effects.dropShadow" => (SPI_GETDROPSHADOW, SPI_SETDROPSHADOW, Bool),
        "system.beep" => (SPI_GETBEEP, SPI_SETBEEP, UiBool),
        "display.smoothing" => (SPI_GETFONTSMOOTHING, SPI_SETFONTSMOOTHING, UiBool),
        "accessibility.caretWidth" => (SPI_GETCARETWIDTH, SPI_SETCARETWIDTH, Pv),
        "system.arrange" => (SPI_GETWINARRANGING, SPI_SETWINARRANGING, Bool),
        "system.dock" => (SPI_GETDOCKMOVING, SPI_SETDOCKMOVING, Bool),
        "system.dragRestore" => (SPI_GETDRAGFROMMAXIMIZE, SPI_SETDRAGFROMMAXIMIZE, Bool),
        "system.snapSize" => (SPI_GETSNAPSIZING, SPI_SETSNAPSIZING, Bool),
        "system.dragContent" => (SPI_GETDRAGFULLWINDOWS, SPI_SETDRAGFULLWINDOWS, UiBool),
        _ => return Err(format!("3: Unknown SPI action for {id}")),
    };
    Ok(Action { get, set, encoding })
}

impl Action {
    fn decode(&self, bits: u32) -> Value {
        match self.encoding {
            Encoding::Bool | Encoding::UiBool => json!(bits != 0),
            Encoding::Lines if bits == u32::MAX => json!({"mode":"page"}),
            Encoding::Lines => json!({"mode":"lines","count":bits}),
            _ => json!(bits),
        }
    }

    fn params(&self, id: &str, value: &Value) -> Result<(u32, u32), String> {
        fn word(id: &str, value: &Value) -> Result<u32, String> {
            value
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| format!("2: Expected unsigned DWORD for {id}"))
        }
        let boolean = |value: &Value| {
            value
                .as_bool()
                .ok_or_else(|| format!("2: Expected boolean for {id}"))
        };
        Ok(match self.encoding {
            Encoding::Bool => (0, u32::from(boolean(value)?)),
            Encoding::UiBool => (u32::from(boolean(value)?), 0),
            Encoding::Pv => (0, word(id, value)?),
            Encoding::Ui => (word(id, value)?, 0),
            Encoding::Lines if value["mode"] == "page" => (u32::MAX, 0),
            Encoding::Lines => (word(id, &value["count"])?, 0),
        })
    }
}

/// Operation label for SPI errors. The setting id is part of the label so a
/// failure names the setting it belongs to, not just the API that failed.
fn spi_label(operation: &str, id: &str) -> String {
    format!("{operation} {id}")
}

pub(super) fn read(id: &str) -> Result<Value, String> {
    let action = action(id)?;
    let mut bits = 0_u32;
    // SAFETY: every listed GET returns one four-byte INT, UINT or BOOL.
    // The aligned destination is live until this synchronous call returns.
    unsafe {
        SystemParametersInfoW(
            action.get,
            0,
            Some((&raw mut bits).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .map_err(|e| super::error(&spi_label("SPI_GET", id), e))?;
    Ok(action.decode(bits))
}

pub(super) fn write(id: &str, value: &Value) -> Result<(), String> {
    let action = action(id)?;
    let (ui, pv) = action.params(id, value)?;
    // SAFETY: these specific SET actions take an integer value in pvParam
    // (not a pointer to a value) or ignore it. No address escapes the call.
    unsafe {
        SystemParametersInfoW(
            action.set,
            ui,
            Some(std::ptr::without_provenance_mut(pv as usize)),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    }
    .map_err(|e| super::write_error(&spi_label("SPI_SET", id), e))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spi_errors_name_the_setting() {
        assert_eq!(spi_label("SPI_GET", "mouse.speed"), "SPI_GET mouse.speed");
        assert_eq!(spi_label("SPI_SET", "mouse.speed"), "SPI_SET mouse.speed");
        let unknown = action("mouse.nope").err().unwrap();
        assert!(unknown.contains("mouse.nope"), "{unknown}");
        let bad_bool = action("mouse.locate")
            .unwrap()
            .params("mouse.locate", &json!(1))
            .unwrap_err();
        assert!(bad_bool.contains("mouse.locate"), "{bad_bool}");
        let bad_word = action("keyboard.delay")
            .unwrap()
            .params("keyboard.delay", &json!(-1))
            .unwrap_err();
        assert!(bad_word.contains("keyboard.delay"), "{bad_word}");
    }
    #[test]
    fn catalog_actions_are_distinct_and_round_trip_without_writing() {
        let mut actions = std::collections::BTreeSet::new();
        for entry in catalog::entries()
            .iter()
            .filter(|e| e.kind == "direct" && !e.id.starts_with("audio."))
        {
            let id = entry.id;
            let act = action(id).unwrap();
            assert!(actions.insert(act.get.0), "shared getter for {id}");
            assert!(actions.insert(act.set.0), "shared setter for {id}");
            let (lo, hi) = if id == "mouse.lines" {
                (0, u32::MAX)
            } else {
                domain::numeric_bounds(id).unwrap_or((0, 1))
            };
            for bits in [lo, hi] {
                let v = act.decode(bits);
                domain::validate_write(id, &v).unwrap();
                let (ui, pv) = act.params(id, &v).unwrap();
                assert_eq!(ui | pv, bits, "{id}");
                assert_eq!(ui & pv, 0, "{id}");
            }
        }
        assert_eq!(actions.len(), 74);
    }

    #[test]
    fn exact_spi_parameter_slots() {
        for (id, value, ui, pv) in [
            ("mouse.speed", json!(7), 0, 7),
            ("mouse.lines", json!({"mode":"page"}), u32::MAX, 0),
            ("mouse.lines", json!({"mode":"lines","count":0}), 0, 0),
            ("mouse.lines", json!({"mode":"lines","count":900}), 900, 0),
            ("mouse.chars", json!(100), 100, 0),
            ("mouse.locate", json!(true), 0, 1),
            ("mouse.hideTyping", json!(false), 0, 0),
            ("keyboard.cues", json!(true), 0, 1),
            ("keyboard.delay", json!(3), 3, 0),
            ("keyboard.rate", json!(31), 31, 0),
            ("mouse.snap", json!(true), 1, 0),
            ("mouse.clickLock", json!(true), 0, 1),
            ("mouse.shadow", json!(true), 0, 1),
            ("mouse.hoverTime", json!(11), 11, 0),
            ("mouse.hoverWidth", json!(2), 2, 0),
            ("mouse.hoverHeight", json!(2), 2, 0),
            ("keyboard.preference", json!(true), 1, 0),
            ("accessibility.animations", json!(true), 0, 1),
            ("accessibility.showSounds", json!(true), 1, 0),
            ("accessibility.focusWidth", json!(2), 0, 2),
            ("accessibility.focusHeight", json!(2), 0, 2),
            ("accessibility.messageDuration", json!(6), 0, 6),
            ("effects.comboAnimation", json!(true), 0, 1),
            ("effects.smoothLists", json!(true), 0, 1),
            ("effects.menuAnimation", json!(true), 0, 1),
            ("effects.menuFade", json!(true), 0, 1),
            ("effects.selectionFade", json!(true), 0, 1),
            ("effects.tooltipAnimation", json!(true), 0, 1),
            ("effects.tooltipFade", json!(true), 0, 1),
            ("effects.menuDelay", json!(1), 1, 0),
            ("effects.dropShadow", json!(true), 0, 1),
            ("system.beep", json!(true), 1, 0),
            ("display.smoothing", json!(true), 1, 0),
            ("accessibility.caretWidth", json!(2), 0, 2),
            ("system.arrange", json!(true), 0, 1),
            ("system.dock", json!(true), 0, 1),
            ("system.dragRestore", json!(true), 0, 1),
            ("system.snapSize", json!(true), 0, 1),
            ("system.dragContent", json!(true), 1, 0),
        ] {
            let action = action(id).unwrap();
            assert_eq!(action.params(id, &value).unwrap(), (ui, pv), "{id}");
            assert_eq!(action.decode(ui | pv), value);
        }
        assert!(
            action("keyboard.delay")
                .unwrap()
                .params("keyboard.delay", &json!(4294967296u64))
                .is_err()
        );
    }
}
