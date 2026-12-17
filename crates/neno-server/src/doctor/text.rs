//! The doctor's report as text: one `severity: summary` line per finding,
//! and under each problem its explanation, indented and wrapped.

use std::fmt::Write;

use super::{Finding, Severity};

/// The width explanations are wrapped to, indent included.
const WIDTH: usize = 80;

/// How far explanations are indented.
const INDENT: &str = "    ";

/// The whole report.
pub fn report(release_id: &str, findings: &[Finding]) -> String {
    let mut out = format!("neno-server {release_id} doctor\n\n");
    for finding in findings {
        let line = format!("{}: {}", finding.severity.as_str(), finding.summary);
        for (i, line) in wrap(&line, WIDTH).into_iter().enumerate() {
            let indent = if i == 0 { "" } else { INDENT };
            let _ = writeln!(out, "{indent}{line}");
        }
        if finding.severity != Severity::Ok && !finding.explanation.is_empty() {
            for paragraph in finding.explanation.split("\n\n") {
                for line in wrap(paragraph, WIDTH - INDENT.len()) {
                    let _ = writeln!(out, "{INDENT}{line}");
                }
            }
        }
    }
    let count = |severity| {
        findings
            .iter()
            .filter(|finding| finding.severity == severity)
            .count()
    };
    let (errors, warnings) = (count(Severity::Error), count(Severity::Warning));
    out.push('\n');
    if errors + warnings == 0 {
        out.push_str("No problems found.\n");
    } else {
        let _ = writeln!(
            out,
            "{} and {}.",
            plural(errors, "error"),
            plural(warnings, "warning")
        );
    }
    out
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// Splits `text` into lines of at most `width` characters, at spaces. A
/// word longer than that (a long path) gets a line of its own.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let fits = line.chars().count() + 1 + word.chars().count() <= width;
        if !line.is_empty() && !fits {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::wrap;

    #[test]
    fn words_wrap_at_the_width_and_long_words_stand_alone() {
        assert_eq!(wrap("one two three four", 9), ["one two", "three", "four"]);
        assert_eq!(
            wrap("a /a/very/long/path b", 5),
            ["a", "/a/very/long/path", "b"]
        );
    }
}
