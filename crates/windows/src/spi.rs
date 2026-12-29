//! SystemParametersInfoW actions have different conventions even for scalars.
//! See https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-systemparametersinfow
use serde_json::{Value, json};
use windows::Win32::UI::WindowsAndMessaging::*;

enum Encoding {
    Ui,
    Pv,
    Bool,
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
        _ => return Err("3: Unknown SPI action".into()),
    };
    Ok(Action { get, set, encoding })
}

impl Action {
    fn decode(&self, bits: u32) -> Value {
        match self.encoding {
            Encoding::Bool => json!(bits != 0),
            Encoding::Lines if bits == u32::MAX => json!({"mode":"page"}),
            Encoding::Lines => json!({"mode":"lines","count":bits}),
            _ => json!(bits),
        }
    }

    fn params(&self, value: &Value) -> Result<(u32, u32), String> {
        fn word(value: &Value) -> Result<u32, String> {
            value
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| "2: Expected unsigned DWORD".into())
        }
        Ok(match self.encoding {
            Encoding::Bool => (0, u32::from(value.as_bool().ok_or("2: Expected boolean")?)),
            Encoding::Pv => (0, word(value)?),
            Encoding::Ui => (word(value)?, 0),
            Encoding::Lines if value["mode"] == "page" => (u32::MAX, 0),
            Encoding::Lines => (word(&value["count"])?, 0),
        })
    }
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
    .map_err(|e| super::error("SPI_GET", e))?;
    Ok(action.decode(bits))
}

pub(super) fn write(id: &str, value: &Value) -> Result<(), String> {
    let action = action(id)?;
    let (ui, pv) = action.params(value)?;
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
    .map_err(|e| super::write_error("SPI_SET", e))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_spi_parameter_slots() {
        for (id, value, ui, pv) in [
            ("mouse.speed", json!(7), 0, 7),
            ("mouse.lines", json!({"mode":"page"}), u32::MAX, 0),
            ("mouse.lines", json!({"mode":"lines","count":0}), 0, 0),
            ("mouse.lines", json!({"mode":"lines","count":900}), 900, 0),
            ("mouse.chars", json!(u32::MAX), u32::MAX, 0),
            ("mouse.locate", json!(true), 0, 1),
            ("mouse.hideTyping", json!(false), 0, 0),
            ("keyboard.cues", json!(true), 0, 1),
            ("keyboard.delay", json!(3), 3, 0),
            ("keyboard.rate", json!(31), 31, 0),
        ] {
            let action = action(id).unwrap();
            assert_eq!(action.params(&value).unwrap(), (ui, pv), "{id}");
            assert_eq!(action.decode(ui | pv), value);
        }
        assert!(
            action("keyboard.delay")
                .unwrap()
                .params(&json!(4294967296u64))
                .is_err()
        );
    }
}
