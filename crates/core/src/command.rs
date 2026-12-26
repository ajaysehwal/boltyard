use std::str::Chars;

use crate::{Error, Result};

/// The command an implementation starts with, and what Boltyard needs from every other one.
///
/// Commands contain `{{variables}}`, so that they stay right when a node is renamed or copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Startup {
    /// The first word of every command, such as `lnd`.
    pub program: &'static str,
    pub options: Vec<String>,
    /// Options that Boltyard cannot use the node without, and what their values have to end with.
    pub required: Vec<(String, &'static str)>,
}

impl Startup {
    /// The command as text, with one option per line.
    pub fn text(&self) -> String {
        let lines = self.options.iter().map(|option| format!("\n  {option}"));
        format!("{}{}\n", self.program, lines.collect::<String>())
    }

    /// The options in a command, with the values of its variables. Fails if the node could not be
    /// used with them.
    pub fn parse(
        &self,
        node: &str,
        command: &str,
        variables: &[(&str, &str)],
    ) -> Result<Vec<String>> {
        let invalid = |why: String| Error::invalid(format!("the command of {node} {why}"));
        let mut words = words(command).map_err(|e| invalid(e.into()))?;
        // Options alone are clear enough.
        if words.first().is_some_and(|word| !word.starts_with('-')) {
            let program = words.remove(0);
            if program != self.program {
                return Err(invalid(format!(
                    "has to start with `{}`, not `{program}`",
                    self.program
                )));
            }
        }
        for word in &mut words {
            for (name, value) in variables {
                *word = word.replace(&format!("{{{{{name}}}}}"), value);
            }
            if let Some((_, rest)) = word.split_once("{{") {
                let name = rest.split("}}").next().unwrap_or_default();
                return Err(invalid(format!(
                    "has an unknown variable, `{{{{{name}}}}}`"
                )));
            }
        }
        for (option, end) in &self.required {
            let mut found = false;
            let fits = words.iter().enumerate().any(|(index, word)| {
                let (name, value) = match word.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    // The value can be the next word instead.
                    None => (word.as_str(), words.get(index + 1).map(String::as_str)),
                };
                let same = name.trim_start_matches('-') == option.trim_start_matches('-');
                found |= same;
                same && (end.is_empty() || value.is_some_and(|value| value.ends_with(end)))
            });
            if !fits {
                return Err(invalid(match (found, end.is_empty()) {
                    (true, _) => format!("needs a value for `{option}` that ends with `{end}`"),
                    (false, true) => format!("needs `{option}`, or Boltyard cannot use the node"),
                    (false, false) => format!(
                        "needs `{option}` with a value that ends with `{end}`, or Boltyard cannot \
                         use the node"
                    ),
                }));
            }
        }
        Ok(words)
    }
}

/// Splits a command like a shell does, with quotes and backslashes but nothing else. Lines that
/// start with `#` are left out.
fn words(command: &str) -> std::result::Result<Vec<String>, &'static str> {
    let lines = command
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'));
    let text = lines.collect::<Vec<_>>().join("\n");
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' => quoted(&mut chars, c, word.get_or_insert_default())?,
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(c) => word.get_or_insert_default().push(c),
            },
            c if c.is_whitespace() => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    Ok(words)
}

fn quoted(
    chars: &mut Chars<'_>,
    quote: char,
    word: &mut String,
) -> std::result::Result<(), &'static str> {
    while let Some(c) = chars.next() {
        match c {
            c if c == quote => return Ok(()),
            '\\' if quote == '"' => word.extend(chars.next()),
            c => word.push(c),
        }
    }
    Err("has a quote that never ends")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lnd() -> Startup {
        Startup {
            program: "lnd",
            options: vec!["--alias={{name}}".into(), "--rest=0.0.0.0:8080".into()],
            required: vec![("--rest".into(), ":8080"), ("--regtest".into(), "")],
        }
    }

    fn parse(command: &str) -> std::result::Result<Vec<String>, String> {
        lnd()
            .parse("alice", command, &[("name", "alice"), ("host", "btc")])
            .map_err(|e| e.to_string())
    }

    #[test]
    fn the_text_has_one_option_per_line() {
        let text = lnd().text();
        assert_eq!(text, "lnd\n  --alias={{name}}\n  --rest=0.0.0.0:8080\n");
    }

    #[test]
    fn commands_are_split_like_in_a_shell() {
        let words = parse(
            "lnd --regtest \\\n --rest :8080\n # --no\n  --a='my {{name}}' --b=\"x \\\" y\" --c=d\\ e --f=#1 ''",
        );
        let expected = [
            "--regtest",
            "--rest",
            ":8080",
            "--a=my alice",
            "--b=x \" y",
            "--c=d e",
            "--f=#1",
            "",
        ];
        assert_eq!(words.unwrap(), expected);
        assert!(parse("lnd --a='b").unwrap_err().contains("never ends"));
    }

    #[test]
    fn a_command_that_cannot_work_is_refused() {
        let error = |command| parse(command).unwrap_err();
        assert!(error("btcd --regtest").contains("start with `lnd`, not `btcd`"));
        assert!(error("--regtest").contains("needs `--rest` with"));
        assert!(error("--regtest --rest=:80").contains("ends with `:8080`"));
        assert!(error("--rest=:8080").contains("needs `--regtest`,"));
        assert!(error("--regtest --rest=:8080 --a={{b}}").contains("`{{b}}`"));
        assert!(parse("--regtest --rest=:8080 --x={{host}}").is_ok());
    }
}
