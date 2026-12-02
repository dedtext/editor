//! The server of Java, jdtls, and the ways in which it differs from the protocol.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use ropey::Rope;
use ui::code::Inlay;

use crate::features::lsp::dialect::{Dialect, Tier};
use crate::features::lsp::lambdas::{Lambdas, arrow};
use crate::filetype::Install::Guide;
use crate::filetype::ServerSpec;
use crate::workspace::project::Ancestors;

/// The server of Java by Eclipse.
pub(crate) static JDTLS: ServerSpec = ServerSpec::new(
    "jdtls",
    &["jdtls"],
    Guide("https://github.com/eclipse-jdtls/eclipse.jdt.ls#installation"),
    &Jdtls,
);

/// The dialect of jdtls.
pub(crate) struct Jdtls;

impl Dialect for Jdtls {
    fn arguments(&self, root: &Path) -> Vec<String> {
        let data = self.cache(root).unwrap_or_default();
        vec!["-data".into(), crate::workspace::paths::native(&data)]
    }

    /// jdtls builds the state of a project again where its folder is gone.
    ///
    /// The rebuild costs an index of the project.
    fn caches(&self) -> Option<PathBuf> {
        Some(crate::system::storage::cache().join("jdtls"))
    }

    /// jdtls keeps the state of a project in a folder named by a hash of the whole path.
    fn cache(&self, root: &Path) -> Option<PathBuf> {
        let hash = crate::system::storage::hash(root.as_os_str().as_encoded_bytes());
        Some(self.caches()?.join(format!("{hash:016x}")))
    }

    /// jdtls answers a definition in a library class only where the client can then ask for the class's text.
    fn initialization(&self) -> Option<Value> {
        Some(json!({"extendedClientCapabilities": {"classFileContentsSupport": true}}))
    }

    fn library(&self) -> Option<&'static str> {
        Some("java/classFileContents")
    }

    fn hint(&self, inlay: &mut Inlay, source: Option<&str>, text: &Rope) -> Tier {
        LAMBDAS.hint(inlay, source, text)
    }
}

/// The lambdas of Java.
static LAMBDAS: Lambdas =
    Lambdas { names: &["f", "fn", "func", "callback", "lambda"], body: |text| arrow(text, "->") };

/// The servers of its languages, the default first.
pub(crate) const SERVERS: &[&crate::filetype::ServerSpec] = &[&JDTLS];

/// Picks the folder that a Java file's project starts at, by Gradle's settings, the outermost Maven module or a build.
pub(crate) fn project<'a>(a: &Ancestors<'a>) -> Option<&'a Path> {
    let settings = a.nearest(&["settings.gradle", "settings.gradle.kts"]);
    settings
        .or_else(|| a.outermost("pom.xml"))
        .or_else(|| a.nearest(&["build.gradle", "build.gradle.kts"]))
}

#[cfg(test)]
mod tests {
    use super::LAMBDAS;
    use crate::features::lsp::lambdas::assert_hides;

    #[test]
    fn a_lambda_is_an_arrow() {
        let hidden = ["go(1, ^x -> x)", "go(1, ^(a, b) -> a)"];
        assert_hides(&LAMBDAS, "f:", &hidden, &["go(1, ^this::run)", "go(1, ^(a))"]);
    }
}
