//! The names and paths of a Dockerfile or a Compose file that lead somewhere.
//!
//! A span leads somewhere only where its place is certain:
//!
//!   - a Dockerfile's `COPY --from=build` or `FROM build` leads to the stage `build` where the file defines it;
//!   - a Compose file's `depends_on` leads to each service that the file defines;
//!   - a Compose file's `build`, `context`, `dockerfile` and `env_file` lead to the file that they name where it exists.

use std::ops::Range;
use std::path::Path;

use crate::drivers::yaml::{uncommented, unquoted};
use crate::features::runner::indent;
use crate::filetype::Leads;
use crate::workspace::FilePath;

/// Finds where the lines of a Dockerfile lead somewhere.
pub(crate) fn dockerfile(lines: &[&str], _: &Path, _: &str) -> Vec<(Range<usize>, Leads)> {
    by_char(lines, stage_spans(lines))
}

/// Finds where the lines of a Compose file lead somewhere.
pub(crate) fn compose(lines: &[&str], root: &Path, path: &str) -> Vec<(Range<usize>, Leads)> {
    by_char(lines, compose_spans(lines, root, path))
}

/// Converts the spans of `lines` that `found` gives by line and bytes to chars, in order.
fn by_char(lines: &[&str], found: Vec<(usize, Range<usize>, Leads)>) -> Vec<(Range<usize>, Leads)> {
    let starts: Vec<usize> = lines
        .iter()
        .scan(0, |at, line| Some(std::mem::replace(at, *at + line.chars().count() + 1)))
        .collect();
    // A span is found by its line and its bytes in the line, and given by its chars in the text.
    let chars = |line: usize, byte: usize| starts[line] + lines[line][..byte].chars().count();
    let mut spans: Vec<_> = (found.into_iter())
        .map(|(line, bytes, leads)| (chars(line, bytes.start)..chars(line, bytes.end), leads))
        .collect();
    spans.sort_by_key(|(range, _)| range.start);
    spans
}

/// Finds where a Dockerfile names one of its stages after the stage's `FROM`.
fn stage_spans(lines: &[&str]) -> Vec<(usize, Range<usize>, Leads)> {
    let mut stages: Vec<(String, usize)> = Vec::new();
    let mut found = Vec::new();
    for (line, text) in lines.iter().enumerate() {
        let words = words(text);
        let from = words.first().is_some_and(|(_, w)| w.eq_ignore_ascii_case("FROM"));
        let mut link_stage = |at: usize, name: &str| {
            let stage = stages.iter().find(|(s, _)| s.eq_ignore_ascii_case(name));
            if let Some(&(_, defined)) = stage {
                found.push((line, at..at + name.len(), Leads::Line(defined)));
            }
        };
        for &(at, word) in &words {
            // Such as `COPY --from=build` or `RUN --mount=type=cache,from=build,target=/x`.
            for (key, value) in
                word.trim_start_matches('-').split(',').filter_map(|p| p.split_once('='))
            {
                if key == "from" {
                    link_stage(at + offset(word, value), value);
                }
            }
        }
        if !from {
            continue;
        }
        let plain: Vec<_> = words.iter().skip(1).filter(|(_, w)| !w.starts_with("--")).collect();
        if let Some(&&(at, image)) = plain.first() {
            link_stage(at, image);
        }
        if let [_, (_, r#as), (_, name), ..] = plain[..]
            && r#as.eq_ignore_ascii_case("AS")
        {
            stages.push((name.to_string(), line));
        }
    }
    found
}

/// Measures how far into `text` its part `part` starts, in bytes.
fn offset(text: &str, part: &str) -> usize {
    part.as_ptr() as usize - text.as_ptr() as usize
}

/// Splits `text` into words at whitespace.
fn words(text: &str) -> Vec<(usize, &str)> {
    let mut words = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| !c.is_whitespace()) {
        let word = &rest[start..];
        let end = word.find(char::is_whitespace).unwrap_or(word.len());
        words.push((text.len() - rest.len() + start, &word[..end]));
        rest = &word[end..];
    }
    words
}

/// Finds where a Compose file leads to its services or to files.
fn compose_spans(lines: &[&str], root: &Path, path: &str) -> Vec<(usize, Range<usize>, Leads)> {
    let folder = Path::new(path).parent().unwrap_or(Path::new(""));
    let services = super::services(lines);
    let mut found = Vec::new();
    // The key whose list the lines below are items of, with its indent, such as `depends_on` or `env_file`.
    let mut list: Option<(&str, usize)> = None;
    let mut context = folder.to_path_buf();
    for (line, &text) in lines.iter().enumerate() {
        let (body, at) = (uncommented(text), indent(text));
        if body.is_empty() {
            continue;
        }
        // The items of a list may stand at the indent of its key.
        let list_item = body.strip_prefix("- ");
        list = list.filter(|&(_, key)| at > key || at == key && list_item.is_some());
        // A `dockerfile` is a path in the `context` of the lines above it.
        let dir = context.clone();
        let item = |found: &mut Vec<_>, key: &str, value: &str| {
            let value = unquoted(value.trim());
            if value.is_empty() {
                return;
            }
            let leads = match key {
                "depends_on" => {
                    services.iter().find(|s| s.key == value).map(|s| Leads::Line(s.line))
                }
                "env_file" => file(root, &folder.join(value)),
                "build" | "context" => file(root, &folder.join(value).join("Dockerfile")),
                "dockerfile" => file(root, &dir.join(value)),
                _ => None,
            };
            if let Some(leads) = leads {
                let at = offset(text, value);
                found.push((line, at..at + value.len(), leads));
            }
        };
        if let Some((key, _)) = list {
            match list_item {
                Some(value) => item(&mut found, key, value),
                // A map of `depends_on`, such as `db: {condition: service_healthy}`, leads by each key.
                None if key == "depends_on" => {
                    item(&mut found, key, body.split(':').next().unwrap_or_default());
                }
                None => {}
            }
            continue;
        }
        let Some((key, value)) = body.split_once(':') else { continue };
        let (key, value) = (key.trim(), value.trim());
        if key == "context" {
            context = folder.join(unquoted(value));
        }
        let keyed = ["depends_on", "env_file", "build", "context", "dockerfile"].contains(&key);
        if !keyed {
            continue;
        }
        if value.is_empty() && (key == "depends_on" || key == "env_file") {
            list = Some((key, at));
        } else if let Some(inner) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
            inner.split(',').for_each(|part| item(&mut found, key, part));
        } else if !value.is_empty() && !value.starts_with('{') {
            item(&mut found, key, value);
        }
        if key == "build" && value.is_empty() {
            context = folder.to_path_buf();
        }
    }
    found
}

/// Leads to `file` where it is a file in `root`.
fn file(root: &Path, file: &Path) -> Option<Leads> {
    let parts = file.components().filter(|c| !matches!(c, std::path::Component::CurDir));
    let file: std::path::PathBuf = parts.collect();
    root.join(&file).is_file().then(|| Leads::File(FilePath::from(&*file)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lists the text of each span that `leads` finds.
    fn spans(
        leads: crate::filetype::LeadFinder,
        text: &str,
        root: &Path,
        path: &str,
    ) -> Vec<(String, Leads)> {
        let lines: Vec<&str> = text.lines().collect();
        let chars: Vec<char> = text.chars().collect();
        let found = leads(&lines, root, path);
        found.into_iter().map(|(range, leads)| (chars[range].iter().collect(), leads)).collect()
    }

    #[test]
    fn a_dockerfile_leads_from_a_stages_name_to_its_from_and_not_from_an_image() {
        let text = "FROM rust:1 AS Build\nRUN true\nFROM alpine AS test\nCOPY --from=build /a /a\nRUN --mount=type=cache,from=test,target=/c true\nCOPY --from=nginx:1 /b /b\nFROM test\n";
        let found = spans(dockerfile, text, Path::new("/"), "Dockerfile");
        let expected = [("build", 0), ("test", 2), ("test", 2)];
        assert_eq!(found, expected.map(|(s, l)| (s.to_string(), Leads::Line(l))));
    }

    #[test]
    fn a_compose_file_leads_from_depends_on_to_each_service_and_from_paths_to_files_that_exist() {
        let files = ["app/api/Dockerfile", "app/api/docker/dev.Dockerfile", "app/.env"];
        let root = crate::testing::folder("compose-refer", &files.map(|file| (file, "")));
        let text = "services:\n  web:\n    build: ./api\n    depends_on: [db, \"cache\"]\n    env_file:\n      - .env\n      - missing.env\n  db:\n    build:\n      context: api\n      dockerfile: docker/dev.Dockerfile\n    depends_on:\n      cache:\n        condition: service_started\n  cache:\n    image: redis\n    depends_on:\n      - nothing\n";
        let found = spans(compose, text, &root, "app/compose.yaml");
        let file = |path: &str| Leads::File(path.into());
        assert_eq!(
            found,
            [
                ("./api".to_string(), file("app/api/Dockerfile")),
                ("db".to_string(), Leads::Line(7)),
                ("cache".to_string(), Leads::Line(14)),
                (".env".to_string(), file("app/.env")),
                ("api".to_string(), file("app/api/Dockerfile")),
                ("docker/dev.Dockerfile".to_string(), file("app/api/docker/dev.Dockerfile")),
                ("cache".to_string(), Leads::Line(14)),
            ]
        );
    }

    #[test]
    fn a_half_typed_quote_a_spaced_colon_and_a_list_at_its_keys_indent_are_read_by_chars() {
        let root = crate::testing::folder("compose-chars", &[("é", ""), ("a #b", "")]);
        let env = |text: &str| spans(compose, text, &root, "compose.yaml");
        let leads = |name: &str| (name.to_string(), Leads::File(name.into()));
        assert_eq!(env("env_file: \"é"), [leads("é")]);
        assert_eq!(env("env_file : é"), [leads("é")]);
        assert_eq!(env("env_file: \"a #b\" # c"), [leads("a #b")]);
        assert_eq!(env("env_file:\n- é\n- 'a #b'"), [leads("é"), leads("a #b")]);
    }
}
