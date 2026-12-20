//! Key combos -> Linux input-event codes (same table as `src/waydive/input.py`).

pub fn keycode(name: &str) -> Option<u16> {
    Some(match name {
        "esc" | "escape" => 1,
        "1" => 2, "2" => 3, "3" => 4, "4" => 5, "5" => 6, "6" => 7, "7" => 8, "8" => 9, "9" => 10, "0" => 11,
        "minus" | "-" => 12, "equal" | "=" => 13, "backspace" => 14, "tab" => 15,
        "q" => 16, "w" => 17, "e" => 18, "r" => 19, "t" => 20, "y" => 21, "u" => 22, "i" => 23, "o" => 24, "p" => 25,
        "bracketleft" | "[" => 26, "bracketright" | "]" => 27, "enter" | "return" => 28,
        "ctrl" | "control" | "leftctrl" => 29,
        "a" => 30, "s" => 31, "d" => 32, "f" => 33, "g" => 34, "h" => 35, "j" => 36, "k" => 37, "l" => 38,
        "semicolon" | ";" => 39, "apostrophe" | "'" => 40, "grave" | "`" => 41,
        "shift" | "leftshift" => 42, "backslash" | "\\" => 43,
        "z" => 44, "x" => 45, "c" => 46, "v" => 47, "b" => 48, "n" => 49, "m" => 50,
        "comma" | "," => 51, "period" | "." => 52, "slash" | "/" => 53, "rightshift" => 54,
        "alt" | "leftalt" => 56, "space" | " " => 57, "capslock" => 58,
        "f1" => 59, "f2" => 60, "f3" => 61, "f4" => 62, "f5" => 63, "f6" => 64, "f7" => 65, "f8" => 66, "f9" => 67, "f10" => 68,
        "f11" => 87, "f12" => 88, "rightctrl" => 97, "altgr" | "rightalt" => 100,
        "home" => 102, "up" => 103, "pageup" | "page_up" => 104, "left" => 105, "right" => 106, "end" => 107,
        "down" => 108, "pagedown" | "page_down" => 109, "insert" => 110, "delete" | "del" => 111,
        "super" | "meta" | "win" | "leftmeta" => 125, "menu" => 127,
        _ => return None,
    })
}

/// `"ctrl+shift+t"` -> keycodes in press order.
pub fn parse_combo(combo: &str) -> Result<Vec<u16>, String> {
    let keys: Vec<String> = combo.split('+').map(|k| k.trim().to_lowercase()).filter(|k| !k.is_empty()).collect();
    if keys.is_empty() {
        return Err("empty key combo".into());
    }
    keys.iter().map(|k| keycode(k).ok_or_else(|| format!("unknown key {k:?}"))).collect()
}

/// (code, pressed) events: press all in order, release in reverse.
pub fn combo_events(combo: &str) -> Result<Vec<(u16, bool)>, String> {
    let codes = parse_combo(combo)?;
    let mut ev: Vec<(u16, bool)> = codes.iter().map(|&c| (c, true)).collect();
    ev.extend(codes.iter().rev().map(|&c| (c, false)));
    Ok(ev)
}

pub fn is_ascii_typable(text: &str) -> bool {
    text.chars().all(|c| (' '..='~').contains(&c) || c == '\n' || c == '\t')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn press_release_order() {
        assert_eq!(
            combo_events("ctrl+shift+t").unwrap(),
            vec![(29, true), (42, true), (20, true), (20, false), (42, false), (29, false)]
        );
        assert_eq!(parse_combo("Enter").unwrap(), vec![28]);
        assert!(parse_combo("ctrl+nosuchkey").is_err());
        assert!(parse_combo(" + ").is_err());
    }

    #[test]
    fn ascii_detection() {
        assert!(is_ascii_typable("hello world\n"));
        assert!(!is_ascii_typable("žluťoučký"));
    }
}
