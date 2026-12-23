use enigo::{Direction, Key, Keyboard};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) struct Stroke {
    key: String,
    primary: bool,
    shift: bool,
    alt: bool,
    ctrl: bool,
}

fn named(s: &str) -> Option<Key> {
    Some(match s {
        "Enter" => Key::Return,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "Tab" => Key::Tab,
        "ArrowUp" => Key::UpArrow,
        "ArrowDown" => Key::DownArrow,
        "ArrowLeft" => Key::LeftArrow,
        "ArrowRight" => Key::RightArrow,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        _ => return None,
    })
}

// One complete chord per packet, so a lost key-up cannot leave a modifier held.
pub(super) fn type_key(kb: &mut impl Keyboard, s: &Stroke) -> Result<(), ()> {
    let key = if let Some(key) = named(&s.key) {
        key
    } else {
        let mut chars = s.key.chars();
        let ch = chars.next().filter(|c| !c.is_control()).ok_or(())?;
        if chars.next().is_some() {
            return Err(());
        }
        if !s.primary && !s.alt && !s.ctrl {
            return kb.text(&s.key).map_err(|_| ());
        }
        Key::Unicode(ch.to_ascii_lowercase())
    };
    let mac = cfg!(target_os = "macos");
    let mut held = Vec::new();
    let mut result = (|| {
        for (enabled, modifier) in [
            (s.primary && mac, Key::Meta),
            (s.ctrl || (s.primary && !mac), Key::Control),
            (s.alt, Key::Alt),
            (s.shift, Key::Shift),
        ] {
            if enabled {
                kb.key(modifier, Direction::Press).map_err(|_| ())?;
                held.push(modifier);
            }
        }
        kb.key(key, Direction::Click).map_err(|_| ())
    })();
    for modifier in held.into_iter().rev() {
        if kb.key(modifier, Direction::Release).is_err() {
            result = Err(());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_navigation_but_reserves_escape() {
        assert_eq!(named("ArrowUp"), Some(Key::UpArrow));
        assert_eq!(named("Enter"), Some(Key::Return));
        assert_eq!(named("Escape"), None);
        assert_eq!(named("Control"), None);
    }

    #[derive(Default)]
    struct Device(Vec<(Key, Direction)>);
    impl Keyboard for Device {
        fn fast_text(&mut self, _: &str) -> enigo::InputResult<Option<()>> {
            Ok(Some(()))
        }
        fn raw(&mut self, _: u16, _: Direction) -> enigo::InputResult<()> {
            unreachable!()
        }
        fn key(&mut self, key: Key, action: Direction) -> enigo::InputResult<()> {
            self.0.push((key, action));
            if action == Direction::Click {
                return Err(enigo::InputError::Simulate("failed"));
            }
            Ok(())
        }
    }
    #[test]
    fn failed_shortcut_releases_all_modifiers() {
        let mut kb = Device::default();
        let s = Stroke {
            key: "c".into(),
            primary: true,
            shift: true,
            ctrl: false,
            alt: false,
        };
        assert!(type_key(&mut kb, &s).is_err());
        let main = if cfg!(target_os = "macos") {
            Key::Meta
        } else {
            Key::Control
        };
        assert_eq!(
            kb.0,
            [
                (main, Direction::Press),
                (Key::Shift, Direction::Press),
                (Key::Unicode('c'), Direction::Click),
                (Key::Shift, Direction::Release),
                (main, Direction::Release)
            ]
        );
    }
}
