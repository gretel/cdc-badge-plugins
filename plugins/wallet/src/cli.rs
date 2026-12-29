//! \file
//! \brief The commands of `PLUGIN CMD wallet <command>`.

/// Reply to `help` and to an unknown command.
pub const HELP: &str = "list                  file, code type and name of each pass
show <file>           code and fields of a pass
add <name>|<text>     store a QR code
rename <file> <name>  give a pass another name
delete <file>         delete a pass
reload                read the folder again after an upload";

#[derive(Debug, PartialEq, Eq)]
pub enum Command<'a> {
    List,
    Show(&'a str),
    Add { name: &'a str, text: &'a str },
    Rename { file: &'a str, name: &'a str },
    Delete(&'a str),
    Reload,
    Help,
}

/// `None` for an unknown command or one that lacks an argument.
pub fn parse(line: &str) -> Option<Command<'_>> {
    let line = line.trim();
    let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    let file = (!rest.is_empty()).then_some(rest);
    Some(match word.to_ascii_lowercase().as_str() {
        "list" => Command::List,
        "show" => Command::Show(file?),
        "add" => {
            let (name, text) = pair(rest.split_once('|'))?;
            Command::Add { name, text }
        }
        "rename" => {
            let (file, name) = pair(rest.split_once(char::is_whitespace))?;
            Command::Rename { file, name }
        }
        "delete" => Command::Delete(file?),
        "reload" => Command::Reload,
        "" | "help" => Command::Help,
        _ => return None,
    })
}

/// Two arguments, both required.
fn pair<'a>(parts: Option<(&'a str, &'a str)>) -> Option<(&'a str, &'a str)> {
    let (a, b) = parts?;
    let (a, b) = (a.trim(), b.trim());
    (!a.is_empty() && !b.is_empty()).then_some((a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        assert_eq!(parse("list"), Some(Command::List));
        assert_eq!(parse(" RELOAD "), Some(Command::Reload));
        assert_eq!(parse(""), Some(Command::Help));
        assert_eq!(parse("help"), Some(Command::Help));
        assert_eq!(parse("show a.pkpass"), Some(Command::Show("a.pkpass")));
        assert_eq!(
            parse("delete my pass.pkpass"),
            Some(Command::Delete("my pass.pkpass"))
        );
        assert_eq!(
            parse("rename a.pkpass My new name"),
            Some(Command::Rename {
                file: "a.pkpass",
                name: "My new name"
            })
        );
        assert_eq!(
            parse("add My code | https://example.org/?a|b"),
            Some(Command::Add {
                name: "My code",
                text: "https://example.org/?a|b"
            })
        );
    }

    #[test]
    fn missing_arguments() {
        for line in [
            "show",
            "delete ",
            "rename a.pkpass",
            "add",
            "add name",
            "add |text",
            "add n|",
            "open x",
        ] {
            assert_eq!(parse(line), None, "{line}");
        }
    }
}
