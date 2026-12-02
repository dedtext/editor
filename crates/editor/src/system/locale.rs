//! The locale of a terminal's shell on macOS.
//!
//! An app opened from the Finder does not have a locale in its environment.

use std::path::Path;

use objc2_foundation::NSLocale;

/// The folder with a folder for each locale that the C library knows.
const LOCALES: &str = "/usr/share/locale";

/// Picks the `LANG` of a shell from the language and region in System Settings.
///
/// Gives none where the environment of the editor names a locale already.
pub(crate) fn lang() -> Option<String> {
    let is_set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if ["LC_ALL", "LC_CTYPE", "LANG"].into_iter().any(is_set) {
        return None;
    }
    let locale = NSLocale::currentLocale();
    #[expect(deprecated, reason = "its successor `regionCode` needs macOS 14")]
    let region = locale.countryCode().map(|region| region.to_string());
    Some(installed(&locale.languageCode().to_string(), region.as_deref()))
}

/// Picks the UTF-8 locale for `language` and `region`, or a neutral one if the C library does not know it.
///
/// An older macOS does not have `C.UTF-8`.
fn installed(language: &str, region: Option<&str>) -> String {
    let regional = region.map(|region| format!("{language}_{region}.UTF-8"));
    regional
        .into_iter()
        .chain(["C.UTF-8".into()])
        .find(|name| Path::new(LOCALES).join(name).is_dir())
        .unwrap_or_else(|| "en_US.UTF-8".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_and_region_name_their_utf_8_locale() {
        assert_eq!(installed("en", Some("US")), "en_US.UTF-8");
        assert_eq!(installed("ja", Some("JP")), "ja_JP.UTF-8");
    }

    #[test]
    fn a_locale_that_is_not_installed_falls_back_to_c() {
        assert_eq!(installed("en", Some("DE")), "C.UTF-8");
        assert_eq!(installed("en", None), "C.UTF-8");
    }
}
