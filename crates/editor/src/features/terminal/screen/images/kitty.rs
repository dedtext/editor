//! The control data of a command of the kitty graphics protocol.
//!
//! A command is `key=value` pairs parted by commas. A feature query reads every key.

/// The keys of one command.
///
/// A key that the command leaves out takes the protocol's default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Keys {
    /// The action (`a`).
    pub(crate) action: u8,
    /// Which replies the app does not want (`q`). 1 drops `OK`, and 2 drops errors too.
    pub(crate) quiet: u32,
    /// The action that a feature query asks about (`e`).
    pub(crate) feature: Option<u8>,
    /// The format of the pixels (`f`): 24 for RGB, 32 for RGBA and 100 for PNG.
    pub(crate) format: u32,
    /// Where the data comes from (`t`).
    ///
    /// Only `d` is read, which is data in the payload.
    pub(crate) medium: u8,
    /// The width and height of RGB or RGBA data in pixels (`s`, `v`).
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// The image id (`i`).
    pub(crate) id: u32,
    /// The image number (`I`).
    pub(crate) number: u32,
    /// The placement id (`p`).
    pub(crate) placement: u32,
    /// Whether the data is compressed with zlib (`o=z`).
    pub(crate) zlib: bool,
    /// Whether more chunks of the data follow (`m=1`).
    pub(crate) more: bool,
    /// The part of the image to show, in pixels (`x`, `y`, `w`, `h`).
    ///
    /// The delete action reads `x` and `y` as a cell, or as the ends of a range of ids.
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) w: u32,
    pub(crate) h: u32,
    /// The offset in pixels within the first cell (`X`, `Y`).
    pub(crate) offset: (u32, u32),
    /// The columns and rows to show the image over (`c`, `r`).
    pub(crate) cols: u32,
    pub(crate) rows: u32,
    /// Whether the cursor stays where it is (`C=1`).
    pub(crate) still: bool,
    /// Whether the placement is virtual, for Unicode placeholders (`U=1`).
    pub(crate) virtual_: bool,
    /// The stacking order (`z`).
    pub(crate) z: i32,
    /// Whether the placement is relative to another (`P`).
    pub(crate) relative: bool,
    /// What the delete action deletes (`d`).
    pub(crate) delete: u8,
    /// The pairs of the command as written.
    pub(crate) pairs: Vec<(u8, String)>,
}

impl Default for Keys {
    fn default() -> Keys {
        Keys {
            action: b't',
            quiet: 0,
            feature: None,
            format: 32,
            medium: b'd',
            width: 0,
            height: 0,
            id: 0,
            number: 0,
            placement: 0,
            zlib: false,
            more: false,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            offset: (0, 0),
            cols: 0,
            rows: 0,
            still: false,
            virtual_: false,
            z: 0,
            relative: false,
            delete: b'a',
            pairs: Vec::new(),
        }
    }
}

impl Keys {
    /// Reads the control data of a command.
    ///
    /// A value that is not a number where a number belongs makes the command invalid, and the error names the key.
    pub(crate) fn parse(control: &[u8]) -> Result<Keys, String> {
        let mut keys = Keys::default();
        let text = std::str::from_utf8(control).map_err(|_| "the control data is not text")?;
        for pair in text.split(',').filter(|pair| !pair.is_empty()) {
            let Some((key, value)) = pair.split_once('=') else {
                return Err(format!("{pair} has no value"));
            };
            let &[key] = key.as_bytes() else {
                return Err(format!("{key} is not a key"));
            };
            keys.pairs.push((key, value.to_string()));
            let number =
                || value.parse::<u32>().map_err(|_| format!("{} is not a number", key as char));
            let letter = || match value.as_bytes() {
                &[letter] => Ok(letter),
                _ => Err(format!("{} is not one letter", key as char)),
            };
            match key {
                b'a' => keys.action = letter()?,
                b'q' => keys.quiet = number()?,
                b'e' => keys.feature = Some(letter()?),
                b'f' => keys.format = number()?,
                b't' => keys.medium = letter()?,
                b's' => keys.width = number()?,
                b'v' => keys.height = number()?,
                b'i' => keys.id = number()?,
                b'I' => keys.number = number()?,
                b'p' => keys.placement = number()?,
                b'o' => keys.zlib = letter()? == b'z',
                b'm' => keys.more = number()? == 1,
                b'x' => keys.x = number()?,
                b'y' => keys.y = number()?,
                b'w' => keys.w = number()?,
                b'h' => keys.h = number()?,
                b'X' => keys.offset.0 = number()?,
                b'Y' => keys.offset.1 = number()?,
                b'c' => keys.cols = number()?,
                b'r' => keys.rows = number()?,
                b'C' => keys.still = number()? == 1,
                b'U' => keys.virtual_ = number()? == 1,
                b'z' => keys.z = value.parse().map_err(|_| "z is not a number")?,
                b'P' => keys.relative = number()? != 0,
                b'd' => keys.delete = letter()?,
                _ => {}
            }
        }
        Ok(keys)
    }

    /// Whether the command only continues a chunked transmission.
    ///
    /// Such a command has only the keys `m` and `q`.
    pub(crate) fn continues(&self) -> bool {
        self.pairs.iter().all(|(key, _)| matches!(key, b'm' | b'q'))
    }

    /// Lists each `key=value` of a feature query that the screen supports.
    ///
    /// It is none where the screen does not support the action that the query asks about.
    pub(crate) fn supported(&self) -> Option<Vec<String>> {
        let action = self.feature?;
        let supports = |key: u8, value: &str| match (action, key) {
            (b't' | b'T' | b'p' | b'q', b'f') => matches!(value, "24" | "32" | "100"),
            (b't' | b'T' | b'q', b't') => value == "d",
            (b't' | b'T' | b'q', b'o') => value == "z",
            (b't' | b'T' | b'p' | b'q', b's' | b'v' | b'p') => true,
            (b'T' | b'p', b'x' | b'y' | b'w' | b'h' | b'X' | b'Y' | b'c' | b'r' | b'z') => true,
            (b'T' | b'p', b'C' | b'U') => value == "1",
            (b'd', b'd') => value.len() == 1 && "aAiInNcCpPqQxXyYzZrR".contains(value),
            (b'd', b'x' | b'y' | b'z' | b'p') => true,
            _ => false,
        };
        if !matches!(action, b't' | b'T' | b'p' | b'q' | b'd') {
            return None;
        }
        let mut found = vec![format!("e={}", action as char)];
        for (key, value) in &self.pairs {
            let skipped = matches!(key, b'a' | b'e' | b'i' | b'I' | b'm' | b'q');
            if !skipped && supports(*key, value) {
                found.push(format!("{}={value}", *key as char));
            }
        }
        Some(found)
    }
}

#[cfg(test)]
mod tests {
    use super::Keys;

    #[test]
    fn keys_take_their_values_and_defaults_fill_the_rest() {
        let keys = Keys::parse(b"a=T,f=100,i=31,C=1,z=-5,X=2").unwrap();
        assert_eq!((keys.action, keys.format, keys.id), (b'T', 100, 31));
        assert_eq!((keys.still, keys.z, keys.offset), (true, -5, (2, 0)));
        assert_eq!((keys.medium, keys.delete, keys.more), (b'd', b'a', false));
    }

    #[test]
    fn a_value_that_is_not_a_number_makes_the_command_invalid() {
        assert!(Keys::parse(b"i=x").is_err());
        assert!(Keys::parse(b"i").is_err());
    }

    #[test]
    fn a_feature_query_lists_only_the_supported_keys_it_gave() {
        let keys = Keys::parse(b"a=q,i=31,e=T,U=1,C=1,t=f").unwrap();
        assert_eq!(keys.supported(), Some(vec!["e=T".into(), "U=1".into(), "C=1".into()]));
        assert_eq!(Keys::parse(b"a=q,i=31,e=f").unwrap().supported(), None);
    }
}
