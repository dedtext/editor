use super::{
    AFTER_SEPARATOR, BASE64_LINE, CARD, COMMAND_PATTERNS, COMMAND_VALUES, SECRET_NAME_SEPARATOR,
    SHAPE_PATTERNS, SHAPES, SK_KEY, UUID, drops_output, masks,
};

/// Lists the pieces of `line` that `masks` hides.
fn masked(line: &str) -> Vec<&str> {
    masks(line).into_iter().map(|range| &line[range]).collect()
}

/// Asserts that each of `cases` is a line and the one piece of it that is masked.
fn assert_masks_one(cases: &[(&str, &str)]) {
    for (line, secret) in cases {
        assert_eq!(masked(line), vec![*secret], "{line}");
    }
}

/// Asserts that nothing in each of `lines` is masked.
fn assert_keeps(lines: &[&str]) {
    for line in lines {
        assert_eq!(masked(line), Vec::<&str>::new(), "{line}");
    }
}

#[test]
fn a_command_that_names_a_secret_file_drops_its_output() {
    for command in [
        "cat .env",
        "less ~/.ssh/id_ed25519",
        "bat secrets/prod.key",
        "cat app/.env.local | grep DB",
        "head -n 3 privkey.pem",
        "openssl rsa -in server.key -text",
        "sudo cat /etc/shadow",
        "cat ~/.netrc",
        "cat ~/.aws/credentials",
        "grep token < .env",
        "echo \"$(cat .env)\"",
        "curl -d @.env https://example.com",
        "git diff --no-index a.env b.env",
        "cd app && cat .env.production",
        "bash -c 'cat .env'",
        "xxd ~/.ssh/id_rsa",
        "cat *.key",
    ] {
        assert!(drops_output(command), "{command}");
    }
}

#[test]
fn a_command_that_prints_secrets_drops_its_output() {
    for command in [
        "env",
        "/usr/bin/env",
        "sudo env",
        "printenv",
        "printenv GITHUB_TOKEN",
        "env | grep AWS",
        "set",
        "export",
        "export -p",
        "history",
        "history | tail",
        "gh auth token",
        "gh auth status --show-token",
        "aws configure export-credentials --profile prod",
        "aws ssm get-parameter --name db --with-decryption",
        "op read op://vault/item/password",
        "security find-generic-password -s github -w",
        "kubectl get secret db -o yaml",
        "kubectl -n prod get secrets -ojson",
        "kubectl config view --raw",
        "gcloud auth print-access-token",
        "vault kv get secret/db",
        "sops -d secrets.yaml",
        "make build && printenv",
        "FOO=1 sudo -u root printenv",
        "time env",
        "zsh -c history",
    ] {
        assert!(drops_output(command), "{command}");
    }
}

#[test]
fn an_ordinary_command_keeps_its_output() {
    for command in [
        "ls -la",
        "cargo test -p editor clean",
        "git log --oneline",
        "env FOO=1 cargo run",
        "env -i PATH=/bin sh -c 'ls'",
        "set -euo pipefail",
        "export PATH=/usr/local/bin:$PATH",
        "sudo -u postgres psql",
        "ssh -i ~/.ssh/id_ed25519 host",
        "docker run --env-file .env app",
        "node --env-file=.env server.js",
        "source .env && npm start",
        "cat .env.example",
        "cat ~/.ssh/id_ed25519.pub",
        "vim src/key.rs",
        "kubectl get secrets",
        "kubectl get pods -o wide",
        "security find-generic-password -s github",
        "gh auth status",
        "aws s3 ls",
        "echo token count 12",
        "grep -r password src # where is it checked",
        "",
    ] {
        assert!(!drops_output(command), "{command}");
    }
}

#[test]
fn a_value_in_a_command_line_is_masked() {
    assert_masks_one(&[
        ("export TOKEN=abc123def456", "abc123def456"),
        ("$ export GITHUB_TOKEN=\"s3cr3t value\"", "s3cr3t value"),
        ("FOO_SECRET=hunter2 ./deploy.sh", "hunter2"),
        ("curl -H \"Authorization: Bearer abc.def-123\" https://api.example.com", "abc.def-123"),
        ("curl -H 'Authorization: Basic dXNlcjpwYXNz' example.com", "dXNlcjpwYXNz"),
        ("curl -H 'X-Api-Key: 1a2b3c4d' example.com", "1a2b3c4d"),
        ("curl -u admin:hunter2 https://example.com", "hunter2"),
        ("psql --password hunter2 -h db", "hunter2"),
        ("tool --token=abc123 --verbose", "abc123"),
        ("tool --api-key 'k e y' run", "k e y"),
        ("mysql -u root -phunter2 shop", "hunter2"),
        ("sshpass -p hunter2 ssh host", "hunter2"),
        ("curl -b 'Cookie: sid=abc; theme=dark' x", "sid=abc; theme=dark"),
    ]);
}

#[test]
fn a_value_after_a_secret_name_is_masked() {
    assert_masks_one(&[
        ("password=hunter2", "hunter2"),
        ("PASSWORD: hunter2", "hunter2"),
        ("  db_password: \"correct horse\"", "correct horse"),
        ("{\"api_key\": \"abc123\", \"user\": \"kim\"}", "abc123"),
        ("apiKey: 'abc123'", "abc123"),
        ("client_secret = \"abc\"", "abc"),
        ("sessionid=abcdef; path=/", "abcdef"),
        ("https://example.com/cb?access_token=abc123&state=xyz", "abc123"),
        ("PGPASSWORD=hunter2 psql", "hunter2"),
        ("private_key: abc", "abc"),
        ("let password = \"hunter2\";", "hunter2"),
        ("auth: Bearer abc123", "abc123"),
        ("passwd = 1234", "1234"),
    ]);
}

#[test]
fn a_known_shape_is_masked_anywhere() {
    let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
    let github = "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef0123";
    let anthropic = "sk-ant-api03-Ab1Cd2Ef3Gh4Ij5Kl6Mn7Op8Qr9";
    let pem = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj";
    assert_masks_one(&[
        ("key id AKIAIOSFODNN7EXAMPLE in use", "AKIAIOSFODNN7EXAMPLE"),
        (&format!("pushed with {github}"), github),
        (
            "github_pat_11ABCDEFG0123456789_abcdefghijklmnop",
            "github_pat_11ABCDEFG0123456789_abcdefghijklmnop",
        ),
        ("xoxb-1234567890-abcdefghij posted", "xoxb-1234567890-abcdefghij"),
        ("hook https://hooks.slack.com/services/T000/B000/XXXXabcd", "T000/B000/XXXXabcd"),
        ("stripe sk_live_4eC39HqLyjWDarjtT1zdp7dc", "sk_live_4eC39HqLyjWDarjtT1zdp7dc"),
        ("AIzaSyA1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q", "AIzaSyA1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q"),
        (&format!("using {anthropic} now"), anthropic),
        ("openai sk-proj-abc123DEF456ghi789JKL0", "sk-proj-abc123DEF456ghi789JKL0"),
        (&format!("got {jwt}"), jwt),
        ("cloning https://kim:hunter2@git.example.com/repo.git", "hunter2"),
        ("connecting to redis://:s3cret@localhost:6379", "s3cret"),
        ("DATABASE_URL is postgres://app:p@ss@db:5432/app", "p@ss"),
        ("-----BEGIN OPENSSH PRIVATE KEY-----", "-----BEGIN OPENSSH PRIVATE KEY-----"),
        ("-----BEGIN RSA PRIVATE KEY-----", "-----BEGIN RSA PRIVATE KEY-----"),
        (pem, pem),
        ("paid with 4111 1111 1111 1111 today", "4111 1111 1111 1111"),
        ("card 5555555555554444", "5555555555554444"),
    ]);
}

#[test]
fn a_long_random_value_after_a_separator_is_masked() {
    assert_masks_one(&[
        ("DATABASE_KEY_ID=Xk9fQ2mLp7Rt4Vz8Nw3BqY6", "Xk9fQ2mLp7Rt4Vz8Nw3BqY6"),
        ("signature: aB3dE5gH7jK9mN1pQ3sT5vX7z", "aB3dE5gH7jK9mN1pQ3sT5vX7z"),
        (
            "value=\"wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\"",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        ),
    ]);
}

#[test]
fn look_alikes_of_secrets_are_kept() {
    assert_keeps(&[
        // Hashes, checksums and identifiers
        "commit 3f2a9c1b7e4d5f6a8b9c0d1e2f3a4b5c6d7e8f90",
        "HEAD is now at 3f2a9c1 fix(editor): keep the tabs",
        "parent: 3f2a9c1b7e4d5f6a8b9c0d1e2f3a4b5c6d7e8f90",
        "sha256: 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        "Digest: sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        "md5=d41d8cd98f00b204e9800998ecf8427e",
        "\"integrity\": \"sha512-Kq5sNclPz7QV2+lfQIuu6R7LULgUz8y2Ws8SMv5tBbZbvzyfNM6Hnvn7z3+Zw4zOpYS1TGeJvw==\"",
        "id: 123e4567-e89b-12d3-a456-426614174000",
        "request_id=123e4567-e89b-12d3-a456-426614174000",
        // Paths and URLs
        "path: /usr/local/lib/node_modules/typescript/lib",
        "PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
        "PWD=/home/kim/projects/editor",
        "see https://example.com/docs/getting-started?page=2",
        "remote: https://github.com/org/editor.git",
        "url = ssh://git@github.com/org/editor.git",
        "image: registry.example.com/team/service-name-production:v1.2.3",
        // Prompts and prose
        "Password:",
        "password: ",
        "Enter passphrase for key '/home/kim/.ssh/id_ed25519':",
        "[sudo] password for kim:",
        "token count 12",
        "input_tokens: 1234, output_tokens: 567",
        "max_tokens = 4096",
        "token: 5",
        "Author: Kim Lee <kim@example.com>",
        "authored by kim",
        "Session: main",
        "auth: true",
        "password: null",
        "password = \"\"",
        "token: $GITHUB_TOKEN",
        "api_key: <your-key>",
        "password: ********",
        "export GITHUB_TOKEN=${{ secrets.GITHUB_TOKEN }}",
        "The secret to good bread is time.",
        "data: aGVsbG8gd29ybGQ=",
        "test result: ok. 12 passed; 0 failed",
        "Compiling editor v0.1.0 (/home/kim/editor/crates/editor)",
        "time: 2026-12-18T10:00:00Z",
        "version = \"1.2.3\"",
        // Rust and other code
        "fn login(password: &str, token: Token) -> Result<Session, Error> {",
        "    api_key: Option<String>,",
        "    token: String,",
        "    session: Session,",
        "let token = self.next_token();",
        "let api_key = env::var(\"API_KEY\")?;",
        "self.password = password;",
        "if token == expected {",
        "use crate::auth::session;",
        "struct Credentials { secret: SecretString, }",
        "password: string;",
        "const token = config.token;",
        "ThisIsAVeryLongIdentifierNameForAType = 3",
        "phone 1234 5678 9012 3456",
        "timestamp=1734512345678901",
    ]);
}

#[test]
fn ranges_are_sorted_merged_and_on_char_boundaries() {
    let line = "naïve password=héllo token=ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef0123 🙂";
    let ranges = masks(line);
    assert!(ranges.windows(2).all(|pair| pair[0].end < pair[1].start), "{ranges:?}");
    for range in &ranges {
        assert!(line.is_char_boundary(range.start) && line.is_char_boundary(range.end));
    }
    assert_eq!(masked(line), vec!["héllo", "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef0123"]);
    assert_eq!(
        masked("GITHUB_TOKEN=ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef0123"),
        vec!["ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef0123"]
    );
}

#[test]
fn every_pattern_compiles() {
    assert_eq!(COMMAND_VALUES.len(), COMMAND_PATTERNS.len());
    assert_eq!(SHAPES.len(), SHAPE_PATTERNS.len());
    for pattern in [&SECRET_NAME_SEPARATOR, &SK_KEY, &CARD, &BASE64_LINE, &AFTER_SEPARATOR, &UUID] {
        assert!(pattern.is_some());
    }
}
