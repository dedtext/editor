//! Keys and certificates, told apart by name into those that are safe to share and those that must stay secret.

use ui::Hue;
use ui::tree::{Mark, Tag};

/// The secrecy of a file of keys or certificates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Credential {
    /// A certificate, a public key or a request to sign one.
    Public,
    /// A private key or a keystore.
    Secret,
}

impl Credential {
    /// The credential in the file at `path`.
    ///
    /// A `.pem` file may be either. One whose name has `key` in it is secret, as `privkey.pem` is, and any other is
    /// taken for a certificate, as `fullchain.pem` is.
    pub fn from_path(path: &str) -> Option<Credential> {
        let name = crate::workspace::paths::name(path).to_ascii_lowercase();
        if let Some(credential) = Credential::by_name(&name) {
            return Some(credential);
        }
        let (stem, extension) = name.rsplit_once('.')?;
        if stem.is_empty() {
            return None;
        }
        match extension {
            "pem" if stem.contains("key") => Some(Credential::Secret),
            "pem" | "crt" | "cer" | "cert" | "der" | "p7b" | "p7c" | "csr" | "crl" | "pub" => {
                Some(Credential::Public)
            }
            "key" | "p8" | "pk8" | "p12" | "pfx" | "jks" | "keystore" | "bks" | "ppk" | "pvk"
            | "kdbx" => Some(Credential::Secret),
            _ => None,
        }
    }

    /// Classifies a file by its whole name, such as `.env`, `id_ed25519`, `ssh_host_rsa_key` or `authorized_keys`.
    fn by_name(name: &str) -> Option<Credential> {
        match name {
            _ if dotenv(name) => (!template(name)).then_some(Credential::Secret),
            "authorized_keys" | "authorized_keys2" | "known_hosts" | "allowed_signers" => {
                Some(Credential::Public)
            }
            _ if ssh_private_key(name) => Some(Credential::Secret),
            _ => None,
        }
    }

    /// The tag on the corner of the glyph of a file with this credential in it.
    pub fn tag(self) -> Tag {
        match self {
            Credential::Public => Tag { mark: Mark::Glyph(ui::icon::CERTIFICATE), hue: Hue::Teal },
            Credential::Secret => Tag { mark: Mark::Glyph(ui::icon::KEY), hue: Hue::Yellow },
        }
    }
}

/// Whether `name` is an OpenSSH private key.
pub fn ssh_private_key(name: &str) -> bool {
    (name.starts_with("id_") && !name.contains('.'))
        || (name.starts_with("ssh_host_") && name.ends_with("_key"))
}

/// Whether `name` is a dotenv file, such as `.env`, `.env.local`, `.env.example` or `prod.env`, in any case.
pub fn dotenv(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == ".env" || name.starts_with(".env.") || name.ends_with(".env")
}

/// Whether the dotenv file `name` is a template, such as `.env.example`.
fn template(name: &str) -> bool {
    let suffix = name.rsplit('.').next().unwrap_or(name);
    matches!(suffix, "example" | "sample" | "template" | "tmpl" | "dist" | "defaults")
}

#[cfg(test)]
mod tests {
    use super::Credential::{self, Public, Secret};
    use super::dotenv;

    #[test]
    fn a_certificate_or_public_key_is_public() {
        for path in [
            "tls/server.crt",
            "ca.CER",
            "root.der",
            "fullchain.pem",
            "certs/ca.pem",
            "bundle.p7b",
            "server.csr",
            "revoked.crl",
            "~/.ssh/id_ed25519.pub",
            ".ssh/authorized_keys",
            ".ssh/known_hosts",
        ] {
            assert_eq!(Credential::from_path(path), Some(Public), "{path}");
        }
    }

    #[test]
    fn a_private_key_or_keystore_is_secret() {
        for path in [
            "tls/server.key",
            "privkey.pem",
            "localhost-key.pem",
            "ca-key.PEM",
            "AuthKey_ABC123.p8",
            "client.p12",
            "client.pfx",
            "release.jks",
            "debug.keystore",
            "putty.ppk",
            "vault.kdbx",
            "~/.ssh/id_rsa",
            "~/.ssh/id_ed25519_sk",
            "/etc/ssh/ssh_host_ed25519_key",
            ".env",
            "app/.env.local",
            ".ENV.production",
            "prod.env",
        ] {
            assert_eq!(Credential::from_path(path), Some(Secret), "{path}");
        }
    }

    #[test]
    fn a_file_that_only_resembles_a_credential_is_neither() {
        for path in [
            "src/key.rs",
            "pem",
            ".pem",
            "id_card.txt",
            "ssh_host_rsa_key.pub.bak",
            "notes.md",
            ".env.example",
            ".env.sample",
            "environment.rs",
        ] {
            assert_eq!(Credential::from_path(path), None, "{path}");
        }
    }

    #[test]
    fn a_dotenv_file_is_known_by_its_name_whether_or_not_it_is_a_template() {
        for name in [".env", ".env.local", ".env.example", "prod.env"] {
            assert!(dotenv(name), "{name}");
        }
        for name in ["env", ".envrc", "environment", "a.envy"] {
            assert!(!dotenv(name), "{name}");
        }
    }
}
