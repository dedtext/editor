//! Finds the secrets in the output of a terminal, so that the kept output leaves them out.
//!
//! The cleaner lowers the chance of a leak but cannot rule one out.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::filetype::credential::Credential;

/// Whether the output of `command` (the command line as typed at a prompt) is dropped whole.
pub(crate) fn drops_output(command: &str) -> bool {
    segments(command).iter().any(|words| {
        let words = unwrap(words);
        let Some(program) = words.first() else { return false };
        if let Some(script) = shell_script(&words) {
            return drops_output(script);
        }
        let names_secret_file = !USES_FILES.contains(&program.as_str())
            && words[1..].iter().any(|word| names_secret(word));
        let substitutes = words.iter().any(|word| substitution(word).is_some_and(drops_output));
        names_secret_file || substitutes || PRINTERS.iter().any(|printer| printer.matches(&words))
    })
}

/// Locates each secret in `line` by its byte range, so that the secret is shown as `••••`.
///
/// `line` is one logical line of plain text, with its wrapped rows joined.
pub(crate) fn masks(line: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    command_values(line, &mut ranges);
    values_after_names(line, &mut ranges);
    shapes(line, &mut ranges);
    random_values(line, &mut ranges);
    merge(ranges)
}

// Commands

/// The programs that use a secret file without printing the file.
///
/// `ssh -i ~/.ssh/id_ed25519` is one.
const USES_FILES: &[&str] = &[
    "ssh", "scp", "sftp", "mosh", "rsync", "ssh-add", "ssh-copy-id", "docker", "podman", "node",
    "deno", "bun", "dotenv", "dotenvx", "source", ".",
];

/// The names of secret files beyond those of `Credential`.
const SECRET_NAMES: &[&str] =
    &[".netrc", "_netrc", ".pgpass", ".git-credentials", ".npmrc", ".pypirc", ".vault-token"];

/// The ends of paths of secret files beyond those of `Credential`.
const SECRET_PATHS: &[&str] = &[
    ".aws/credentials",
    ".docker/config.json",
    ".kube/config",
    "gh/hosts.yml",
    "/etc/shadow",
    "/etc/gshadow",
    "/environ",
];

/// The arguments that a printer needs after its words.
enum Args {
    /// Any arguments or none.
    Any,
    /// No arguments beyond its words.
    Bare,
    /// An argument that starts with one of these.
    Flag(&'static [&'static str]),
}

/// A command that prints secrets.
struct Printer {
    /// The program and then the words that follow the program in order.
    ///
    /// Other words may come between them.
    words: &'static [&'static str],
    args: Args,
}

impl Printer {
    fn matches(&self, words: &[String]) -> bool {
        let Some((program, rest)) = self.words.split_first() else { return false };
        let Some((first, args)) = words.split_first() else { return false };
        if first != program {
            return false;
        }
        match self.args {
            Args::Bare => args.iter().map(String::as_str).eq(rest.iter().copied()),
            Args::Any => in_order(args, rest),
            Args::Flag(flags) => {
                in_order(args, rest)
                    && args.iter().any(|arg| flags.iter().any(|flag| arg.starts_with(flag)))
            }
        }
    }
}

/// Whether each of `expected` is among `args`, in order.
fn in_order(args: &[String], expected: &[&str]) -> bool {
    let mut args = args.iter();
    expected.iter().all(|word| args.any(|arg| arg == word))
}

const fn any(words: &'static [&'static str]) -> Printer {
    Printer { words, args: Args::Any }
}

const fn bare(words: &'static [&'static str]) -> Printer {
    Printer { words, args: Args::Bare }
}

const fn flag(words: &'static [&'static str], flags: &'static [&'static str]) -> Printer {
    Printer { words, args: Args::Flag(flags) }
}

/// The commands that print secrets.
const PRINTERS: &[Printer] = &[
    // The environment and the history of the shell
    bare(&["env"]),
    any(&["printenv"]),
    bare(&["set"]),
    bare(&["export"]),
    bare(&["export", "-p"]),
    bare(&["declare"]),
    bare(&["declare", "-p"]),
    bare(&["declare", "-x"]),
    bare(&["typeset"]),
    bare(&["typeset", "-x"]),
    any(&["history"]),
    flag(&["fc"], &["-l"]),
    // Command lines of cloud providers
    any(&["gh", "auth", "token"]),
    flag(&["gh", "auth", "status"], &["-t", "--show-token"]),
    any(&["aws", "configure", "export-credentials"]),
    any(&["aws", "configure", "get"]),
    any(&["aws", "sts", "get-session-token"]),
    any(&["aws", "sts", "assume-role"]),
    any(&["aws", "secretsmanager", "get-secret-value"]),
    any(&["aws", "ecr", "get-login-password"]),
    any(&["aws", "codeartifact", "get-authorization-token"]),
    flag(&["aws", "ssm", "get-parameter"], &["--with-decryption"]),
    flag(&["aws", "ssm", "get-parameters"], &["--with-decryption"]),
    any(&["gcloud", "auth", "print-access-token"]),
    any(&["gcloud", "auth", "print-identity-token"]),
    any(&["gcloud", "secrets", "versions", "access"]),
    any(&["az", "account", "get-access-token"]),
    any(&["az", "keyvault", "secret", "show"]),
    any(&["heroku", "config"]),
    any(&["heroku", "config:get"]),
    flag(&["kubectl", "get", "secret"], &["-o", "--output"]),
    flag(&["kubectl", "get", "secrets"], &["-o", "--output"]),
    flag(&["kubectl", "config", "view"], &["--raw"]),
    any(&["kubectl", "create", "token"]),
    flag(&["terraform", "output"], &["-raw", "-json"]),
    // Password managers and vaults
    any(&["op", "read"]),
    any(&["op", "item", "get"]),
    any(&["op", "inject"]),
    any(&["pass", "show"]),
    any(&["gopass", "show"]),
    any(&["vault", "read"]),
    any(&["vault", "kv", "get"]),
    any(&["vault", "login"]),
    any(&["vault", "token", "create"]),
    any(&["vault", "print", "token"]),
    any(&["doppler", "secrets"]),
    flag(&["security", "find-generic-password"], &["-w", "-g"]),
    flag(&["security", "find-internet-password"], &["-w", "-g"]),
    flag(&["security", "dump-keychain"], &["-d"]),
    any(&["git", "credential", "fill"]),
    // Decryption and the clipboard
    flag(&["gpg"], &["-d", "--decrypt"]),
    flag(&["sops"], &["-d", "--decrypt"]),
    flag(&["age"], &["-d", "--decrypt"]),
    any(&["ansible-vault", "view"]),
    any(&["ansible-vault", "decrypt"]),
    any(&["pbpaste"]),
    any(&["wl-paste"]),
];

/// The programs that run the command after them.
///
/// Each comes with the flags that take a value.
const WRAPPERS: &[(&str, &[&str])] = &[
    ("sudo", &["-u", "-g", "-C", "-D", "-h", "-p", "-r", "-t", "-U"]),
    ("doas", &["-u", "-C"]),
    ("env", &["-u", "-C", "-S"]),
    ("nice", &["-n"]),
    ("watch", &["-n", "-d"]),
    ("timeout", &["-s", "-k"]),
    ("xargs", &["-I", "-n", "-P", "-L", "-d", "-E", "-s"]),
    ("command", &[]),
    ("builtin", &[]),
    ("exec", &[]),
    ("nohup", &[]),
    ("time", &[]),
    ("noglob", &[]),
    ("then", &[]),
    ("do", &[]),
    ("else", &[]),
    ("!", &[]),
    ("{", &[]),
];

/// Splits `command` into the words of each simple command.
///
/// A pipe, a list or a subshell ends a simple command.
fn segments(command: &str) -> Vec<Vec<String>> {
    let mut segments = Vec::new();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = command.chars();
    let end_word = |words: &mut Vec<String>, word: &mut String, in_word: &mut bool| {
        if *in_word && word != "$" {
            words.push(std::mem::take(word));
        }
        word.clear();
        *in_word = false;
    };
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                word.extend(chars.by_ref().take_while(|&c| c != '\''));
            }
            '"' => {
                in_word = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => word.extend(chars.next()),
                        _ => word.push(c),
                    }
                }
            }
            '\\' => {
                in_word = true;
                word.extend(chars.next().filter(|&c| c != '\n'));
            }
            '#' if !in_word => break,
            '|' | '&' | ';' | '(' | ')' | '`' | '\n' => {
                end_word(&mut words, &mut word, &mut in_word);
                if !words.is_empty() {
                    segments.push(std::mem::take(&mut words));
                }
            }
            c if c.is_whitespace() || c == '<' || c == '>' => {
                end_word(&mut words, &mut word, &mut in_word)
            }
            _ => {
                in_word = true;
                word.push(c);
            }
        }
    }
    end_word(&mut words, &mut word, &mut in_word);
    if !words.is_empty() {
        segments.push(words);
    }
    segments
}

/// Skips the wrappers and assignments at the start of `words`.
///
/// The program in the result is given by its file name.
fn unwrap(words: &[String]) -> Vec<String> {
    let mut index = 0;
    while let Some(word) = words.get(index) {
        let name = program_name(word);
        if let Some((_, valued)) = WRAPPERS.iter().find(|(wrapper, _)| *wrapper == name) {
            index += 1;
            while let Some(word) = words.get(index) {
                if valued.contains(&word.as_str()) {
                    index += 2;
                } else if word.starts_with('-') || (name == "env" && assignment(word)) {
                    index += 1;
                } else {
                    break;
                }
            }
            if name == "timeout" {
                index += 1;
            }
            if name == "env" && index >= words.len() {
                return vec!["env".to_owned()];
            }
        } else if assignment(word) {
            index += 1;
        } else {
            break;
        }
    }
    let mut words = words.get(index..).unwrap_or_default().to_vec();
    if let Some(program) = words.first_mut() {
        *program = program_name(program).to_owned();
    }
    words
}

/// Strips the folders from the program `word`, so that `/usr/bin/env` becomes `env`.
fn program_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// Whether `word` sets a variable, as in `TOKEN=abc`.
fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Finds the script in `sh -c 'script'`.
fn shell_script(words: &[String]) -> Option<&str> {
    let shell = matches!(words[0].as_str(), "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish");
    let flag = words.iter().position(|word| word.starts_with('-') && word.ends_with('c'))?;
    shell.then(|| words.get(flag + 1).map(String::as_str)).flatten()
}

/// Finds the command inside `$(…)` in `word`.
///
/// The tokenizer keeps such a command whole inside quotes.
fn substitution(word: &str) -> Option<&str> {
    word.find("$(").map(|start| &word[start + 2..])
}

/// Whether `word` names a secret file, as itself, after `=` or after `@`.
fn names_secret(word: &str) -> bool {
    let candidates =
        [Some(word), word.split_once('=').map(|(_, path)| path), word.strip_prefix('@')];
    candidates.into_iter().flatten().any(|path| {
        let path = path.trim_end_matches([')', ',']);
        if path.is_empty() || path.starts_with('-') {
            return false;
        }
        let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
        Credential::from_path(path) == Some(Credential::Secret)
            || SECRET_NAMES.contains(&name.as_str())
            || SECRET_PATHS.iter().any(|end| path.ends_with(end))
    })
}

// Values in a command line

/// The patterns of a value in a command line.
///
/// The first group of each is the value.
const COMMAND_PATTERNS: &[&str] = &[
    r#"(?i)\b(?:proxy-)?authorization\s*:\s*(?:(?:bearer|basic|token|bot)\s+)?([^\s"',]+)"#,
    r#"(?i)\b(?:set-)?cookie\s*:\s*([^"'\r\n]+)"#,
    r#"(?i)\bx-[a-z0-9-]*(?:key|token|secret|auth)[a-z0-9-]*\s*:\s*([^\s"',]+)"#,
    r#"(?i)(?:^|\s)--?(?:password|passwd|pass|passphrase|token|api-?key|secret|client-secret|auth-token|access-token|storepass|keypass)(?:=|\s+)("[^"]*"|'[^']*'|[^\s"']+)"#,
    r#"(?:^|\s)(?:-u|--user)(?:\s+|=)["']?[^\s:"'@]+:([^\s"'@]+)"#,
    r#"\b(?:mysql|mysqldump|mysqladmin|mariadb|mariadb-dump)\b[^|;&]*?\s-p([^\s"']+)"#,
    r#"\bsshpass\s+-p\s*([^\s"']+)"#,
];

static COMMAND_VALUES: LazyLock<Vec<Regex>> = LazyLock::new(|| compile(COMMAND_PATTERNS));

fn command_values(line: &str, ranges: &mut Vec<Range<usize>>) {
    for pattern in COMMAND_VALUES.iter() {
        for captures in pattern.captures_iter(line) {
            let Some(value) = captures.get(1) else { continue };
            let range = unquote(line, value.range());
            let text = line[range.clone()].trim_end();
            if !text.is_empty() && !placeholder(text) && !text.bytes().all(|b| b.is_ascii_digit()) {
                ranges.push(range.start..range.start + text.len());
            }
        }
    }
}

/// `range` without the quotes around it.
fn unquote(line: &str, range: Range<usize>) -> Range<usize> {
    let text = &line[range.clone()];
    let quoted = text.len() >= 2
        && (text.starts_with('"') && text.ends_with('"')
            || text.starts_with('\'') && text.ends_with('\''));
    if quoted { range.start + 1..range.end - 1 } else { range }
}

// Values after a name

/// A name, then the separator of its value.
static SECRET_NAME_SEPARATOR: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"\b([A-Za-z_][A-Za-z0-9_.-]*)["']?[ \t]*(:=|=>|==|::|=|:)"#).ok()
});

/// The values that are not secrets after any name.
const PLAIN_VALUES: &[&str] = &[
    "true", "false", "null", "none", "nil", "undefined", "redacted", "hidden", "masked", "yes",
    "no", "on", "off", "required", "optional", "empty",
];

/// The types that follow a name in code, as in `password: &str` or `token: string`.
const TYPES: &[&str] = &[
    "str", "string", "bool", "boolean", "number", "int", "integer", "float", "double", "char",
    "bytes", "any", "unknown", "void", "object", "i8", "i16", "i32", "i64", "i128", "isize", "u8",
    "u16", "u32", "u64", "u128", "usize",
];

fn values_after_names(line: &str, ranges: &mut Vec<Range<usize>>) {
    for captures in SECRET_NAME_SEPARATOR.iter().flat_map(|pattern| pattern.captures_iter(line)) {
        let (Some(name), Some(separator)) = (captures.get(1), captures.get(2)) else { continue };
        if matches!(separator.as_str(), "==" | "::") {
            continue;
        }
        let parts = name_parts(name.as_str());
        if !secret_name(&parts) {
            continue;
        }
        let spaced = line[..separator.start()].ends_with([' ', '\t'])
            && line[separator.end()..].starts_with([' ', '\t']);
        let Some(value) = value_after(line, separator.end()) else { continue };
        let text = &line[value.range.clone()];
        if keeps(text, &value, &parts, spaced) {
            continue;
        }
        ranges.push(value.range);
    }
}

/// A value that follows a separator.
struct Value {
    range: Range<usize>,
    quoted: bool,
    /// The character after an unquoted value.
    next: Option<char>,
}

/// The value after the blanks at `start`, without the quotes around the value.
fn value_after(line: &str, start: usize) -> Option<Value> {
    let start = start + line[start..].len() - line[start..].trim_start_matches([' ', '\t']).len();
    let rest = &line[start..];
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''));
    if let Some(quote) = quote {
        let body = &rest[1..];
        let mut escaped = false;
        let end = body
            .char_indices()
            .find(|&(_, c)| {
                let closes = c == quote && !escaped;
                escaped = c == '\\' && !escaped;
                closes
            })
            .map_or(body.len(), |(index, _)| index);
        let range = start + 1..start + 1 + end;
        return (!range.is_empty()).then_some(Value { range, quoted: true, next: None });
    }
    let delimiter =
        |c: char| c.is_whitespace() || matches!(c, ',' | ';' | '&' | '"' | '\'' | '}' | ']' | ')');
    let mut start = start;
    let mut rest = rest;
    let mut end = rest.find(delimiter).unwrap_or(rest.len());
    // The scheme of a header is not the secret, as in `auth: Bearer abc`.
    if matches!(rest[..end].to_ascii_lowercase().as_str(), "bearer" | "basic" | "token") {
        let after = rest[end..].trim_start_matches(' ');
        start += rest.len() - after.len();
        rest = after;
        end = rest.find(delimiter).unwrap_or(rest.len());
    }
    let next = rest[end..].chars().next();
    (end > 0).then_some(Value { range: start..start + end, quoted: false, next })
}

/// Whether the value `text` after the name of `parts` is not a secret, such as a placeholder, a type or code.
fn keeps(text: &str, value: &Value, parts: &[String], spaced: bool) -> bool {
    let lower = text.to_ascii_lowercase();
    if placeholder(text) || PLAIN_VALUES.contains(&lower.as_str()) {
        return true;
    }
    let password = parts.iter().any(|part| {
        ["password", "passwd", "passphrase", "pwd"].iter().any(|word| part.contains(word))
    });
    if !password && text.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if value.quoted {
        return false;
    }
    let identifier = |s: &str| {
        s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    let type_name = text.starts_with(|c: char| c.is_ascii_uppercase())
        && identifier(text)
        && matches!(value.next, Some(',' | ';' | ')' | '{' | '>'));
    let dotted = text.contains('.') && text.split('.').all(identifier);
    let same_name = parts.last().is_some_and(|last| *last == lower);
    let code_assignment = spaced && identifier(text) && matches!(value.next, Some(';' | ',' | ')'));
    TYPES.contains(&lower.as_str())
        || text.contains(['(', '<', '['])
        || text.contains("::")
        || type_name
        || dotted
        || same_name
        || code_assignment
}

/// Whether `text` stands in for a value, as `$TOKEN`, `<token>`, `{{ token }}` or `****` do.
fn placeholder(text: &str) -> bool {
    text.starts_with(['$', '<', '{', '%', '&', '*', '!'])
        || text.chars().all(|c| matches!(c, '*' | '•' | '.' | '…' | 'x' | 'X' | '#' | '-' | '_'))
}

/// Splits the identifier `name` into lowercase words.
///
/// A word ends at punctuation and where an upper letter follows a lower one.
fn name_parts(name: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut previous_lower = false;
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() {
            parts.extend((!part.is_empty()).then(|| std::mem::take(&mut part)));
            previous_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && previous_lower {
            parts.push(std::mem::take(&mut part));
        }
        previous_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        part.push(c.to_ascii_lowercase());
    }
    parts.extend((!part.is_empty()).then_some(part));
    parts
}

/// The words that name a secret alone.
const SECRET_WORDS: &[&str] = &[
    "token", "auth", "cookie", "cookies", "sessionid", "credential", "credentials", "apikey",
    "authorization", "privatekey", "accesskey", "secretkey", "bearer", "jwt",
];

/// The pairs of words that name a secret together.
const SECRET_PAIRS: &[(&str, &str)] = &[
    ("api", "key"),
    ("access", "key"),
    ("private", "key"),
    ("session", "id"),
    ("signing", "key"),
    ("encryption", "key"),
    ("master", "key"),
];

/// Whether the name of `parts` names a secret, as `password`, `GITHUB_TOKEN` and `apiKey` do and `author` does not.
fn secret_name(parts: &[String]) -> bool {
    let words = parts.iter().any(|part| {
        ["password", "passwd", "passphrase", "secret"].iter().any(|word| part.contains(word))
            || SECRET_WORDS.contains(&part.as_str())
            || part.ends_with("token")
            || (part == "pwd" && parts.len() > 1)
    });
    words
        || parts.windows(2).any(|pair| SECRET_PAIRS.contains(&(pair[0].as_str(), pair[1].as_str())))
}

// Known shapes

/// The shapes of secrets.
///
/// A shape is masked in its first group, or whole without one.
const SHAPE_PATTERNS: &[&str] = &[
    // Amazon Web Services
    r"\b((?:AKIA|ASIA|ABIA|ACCA)[A-Z0-9]{16})\b",
    // GitHub and GitLab
    r"\b(gh[pousr]_[A-Za-z0-9]{36,255})\b",
    r"\b(github_pat_[A-Za-z0-9_]{22,255})\b",
    r"\b(glpat-[A-Za-z0-9_-]{20,})",
    // Slack
    r"\b(xox[abposr]-[A-Za-z0-9-]{10,})",
    r"hooks\.slack\.com/services/([A-Za-z0-9/_]+)",
    // Stripe, Google, npm, PyPI, Hugging Face, SendGrid, DigitalOcean and Shopify
    r"\b((?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,})",
    r"\b(AIza[0-9A-Za-z_-]{35})",
    r"\b(npm_[A-Za-z0-9]{36})\b",
    r"\b(pypi-[A-Za-z0-9_-]{50,})",
    r"\b(hf_[A-Za-z0-9]{30,})\b",
    r"\b(SG\.[A-Za-z0-9_-]{22}\.[A-Za-z0-9_-]{43})",
    r"\b(do[opr]_v1_[a-f0-9]{64})\b",
    r"\b(shp(?:at|ca|pa|ss)_[a-fA-F0-9]{32})\b",
    // JSON Web Tokens
    r"\b(eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*)",
    // The password in a URL, up to the last `@` before the path, since a password may hold a raw `@`
    r"[A-Za-z][A-Za-z0-9+.-]*://[^\s:/@]*:([^\s/]+)@",
    // The header of a private key
    r"-----BEGIN[A-Z ]* PRIVATE KEY(?: BLOCK)?-----",
];

static SHAPES: LazyLock<Vec<Regex>> = LazyLock::new(|| compile(SHAPE_PATTERNS));

/// The keys of OpenAI and Anthropic.
///
/// A key needs a digit, so that a long word after `sk-` is kept.
static SK_KEY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\bsk-[A-Za-z0-9_-]{20,}").ok());

/// A run of digits that could be the number of a card.
static CARD: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"\b(?:\d{4}[ -]\d{4}[ -]\d{4}[ -]\d{1,7}|\d{4}[ -]\d{6}[ -]\d{5}|\d{13,19})\b").ok()
});

/// A line of base64 alone, as in the body of a key.
static BASE64_LINE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s*([A-Za-z0-9+/]{40,}={0,2})\s*$").ok());

fn shapes(line: &str, ranges: &mut Vec<Range<usize>>) {
    for pattern in SHAPES.iter() {
        for captures in pattern.captures_iter(line) {
            let Some(found) = captures.get(1).or_else(|| captures.get(0)) else { continue };
            if !placeholder(found.as_str()) {
                ranges.push(found.range());
            }
        }
    }
    ranges.extend(
        SK_KEY
            .iter()
            .flat_map(|pattern| pattern.find_iter(line))
            .filter(|found| found.as_str().bytes().any(|b| b.is_ascii_digit()))
            .map(|found| found.range()),
    );
    for found in CARD.iter().flat_map(|pattern| pattern.find_iter(line)) {
        let digits: Vec<u32> = found.as_str().chars().filter_map(|c| c.to_digit(10)).collect();
        let issuer = match digits[..] {
            [3..=6, ..] => true,
            [2, second, ..] => (2..=7).contains(&second),
            _ => false,
        };
        if (13..=19).contains(&digits.len()) && issuer && luhn(&digits) {
            ranges.push(found.range());
        }
    }
    if let Some(body) = BASE64_LINE
        .as_ref()
        .and_then(|pattern| pattern.captures(line))
        .and_then(|captures| captures.get(1))
        && random(body.as_str())
    {
        ranges.push(body.range());
    }
}

/// Whether `digits` pass the check of Luhn.
fn luhn(digits: &[u32]) -> bool {
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(index, &digit)| match index % 2 {
            0 => digit,
            _ if digit * 2 > 9 => digit * 2 - 9,
            _ => digit * 2,
        })
        .sum();
    sum.is_multiple_of(10)
}

// Random values

/// A run of 20 or more characters of a key after `=` or `:`.
static AFTER_SEPARATOR: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"[=:][ \t]*["']?([A-Za-z0-9+/_\-.~]{20,}=*)"#).ok());

static UUID: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
        .ok()
});

/// The lengths in hex of the hashes of git and of the common checksums.
const HASH_LENGTHS: &[usize] = &[32, 40, 56, 64, 96, 128];

fn random_values(line: &str, ranges: &mut Vec<Range<usize>>) {
    for captures in AFTER_SEPARATOR.iter().flat_map(|pattern| pattern.captures_iter(line)) {
        let Some(value) = captures.get(1) else { continue };
        let text = value.as_str();
        let hex = text.bytes().all(|b| b.is_ascii_hexdigit());
        let checksum =
            ["sha1", "sha2", "sha3", "sha5", "md5"].iter().any(|prefix| text.starts_with(prefix))
                || (hex && (text.len() <= 12 || HASH_LENGTHS.contains(&text.len())));
        let path = text.starts_with(['/', '~', '.']);
        if !checksum
            && !path
            && !UUID.as_ref().is_some_and(|pattern| pattern.is_match(text))
            && random(text)
        {
            ranges.push(value.range());
        }
    }
}

/// Whether `text` looks random.
///
/// The test weighs the length, the mix of letters and digits and the entropy.
fn random(text: &str) -> bool {
    let alphanumerics: Vec<u8> = text.bytes().filter(u8::is_ascii_alphanumeric).collect();
    if alphanumerics.len() < 20 {
        return false;
    }
    let class = |b: u8| match b {
        b'a'..=b'z' => 0,
        b'A'..=b'Z' => 1,
        _ => 2,
    };
    let mut classes = [false; 3];
    for &b in &alphanumerics {
        classes[class(b)] = true;
    }
    let changes = alphanumerics.windows(2).filter(|pair| class(pair[0]) != class(pair[1])).count();
    let mut counts = [0usize; 256];
    for &b in &alphanumerics {
        counts[usize::from(b)] += 1;
    }
    let length = alphanumerics.len() as f64;
    let entropy: f64 = counts
        .iter()
        .filter(|&&count| count > 0)
        .map(|&count| {
            let share = count as f64 / length;
            -share * share.log2()
        })
        .sum();
    classes.iter().filter(|&&present| present).count() >= 2
        && changes as f64 / length >= 0.3
        && entropy >= 3.0
}

/// Compiles each of `patterns`, leaving out a pattern that does not compile.
fn compile(patterns: &[&str]) -> Vec<Regex> {
    patterns.iter().filter_map(|pattern| Regex::new(pattern).ok()).collect()
}

/// Sorts `ranges` and joins each pair that overlaps or touches.
fn merge(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.retain(|range| !range.is_empty());
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

#[cfg(test)]
mod tests;
