//! The Debug tab's variables: what a guide or a developer has a player `set` in a command
//! window before the start, kept by the launcher and given to every start instead.
use std::ffi::OsString;

use serde::Serialize;

/// What the text of the tab comes to.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Read {
    /// Name and value, in the order of their lines; a later line has the last word.
    pub active: Vec<(String, String)>,
    /// The lines that count for nothing.
    pub problems: Vec<Problem>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Problem {
    pub line: usize,
    pub text: String,
    pub why: &'static str,
}

const NO_VALUE: &str = "needs a value, as in NAME=1";
const NOT_OURS: &str = "is not a LARP_ or TEQUILA_ variable";
const OWNED: &str = "is set by the launcher itself: use its setting";

/// A line as players paste it: `NAME=1`, `set NAME=1`, `set "NAME=1"`, `export NAME=1`, `$env:NAME = "1"`.
fn split(line: &str) -> (String, String) {
    let quoted = |text: &str| {
        let text = text.trim();
        ['"', '\''].iter().find_map(|q| text.strip_prefix(*q)?.strip_suffix(*q)).unwrap_or(text).trim().to_owned()
    };
    let after = |word: &str| line.get(..word.len()).filter(|start| start.eq_ignore_ascii_case(word)).map(|_| line[word.len()..].trim());
    let rest = match (after("$env:"), after("set ").or_else(|| after("export "))) {
        (Some(rest), _) => rest.trim_end_matches(';').to_owned(),
        (_, Some(rest)) => quoted(rest),
        _ => line.to_owned(),
    };
    let (name, value) = rest.split_once('=').unwrap_or((&rest, ""));
    (name.trim().to_ascii_uppercase(), quoted(value))
}

/// Reads the tab's text. Lines that begin with `#`, `;`, `//` or `rem` are notes.
/// `owned`: whether the launcher sets a variable (its name in upper case) itself.
pub fn read(text: &str, owned: impl Fn(&str) -> bool) -> Read {
    let mut read = Read::default();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        let note = line.starts_with(['#', ';']) || line.starts_with("//") || line.to_ascii_lowercase().starts_with("rem ");
        if line.is_empty() || note {
            continue;
        }
        let (name, value) = split(line);
        let ours = ["LARP_", "TEQUILA_"].iter().any(|start| name.strip_prefix(start).is_some_and(|rest| !rest.is_empty()))
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let why = if !ours {
            NOT_OURS
        } else if owned(&name) {
            OWNED
        } else if value.is_empty() || value.contains(char::is_control) {
            NO_VALUE
        } else {
            read.active.retain(|(known, _)| *known != name);
            read.active.push((name, value));
            continue;
        };
        let text = if ours { name } else { line.chars().filter(|c| !c.is_control()).take(60).collect() };
        read.problems.push(Problem { line: i + 1, text, why });
    }
    read
}

/// A variable as the game will have it: the tab's, else the one the launcher was started with.
pub fn given(active: &[(String, String)], name: &str) -> Option<OsString> {
    active.iter().find(|(known, _)| known == name).map(|(_, value)| value.into()).or_else(|| std::env::var_os(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reads(text: &str) -> Read {
        read(text, |name| name == "LARP_VSYNC")
    }

    #[test]
    fn lines_are_taken_as_players_paste_them() {
        for line in [
            "LARP_X=0",
            "  larp_x = 0  ",
            "set LARP_X=0",
            "SET \"LARP_X=0\"",
            "export LARP_X='0'",
            "$env:LARP_X=\"0\"",
            "$Env:LARP_X = '0';",
        ] {
            assert_eq!(reads(line), Read { active: vec![("LARP_X".into(), "0".into())], problems: vec![] }, "{line}");
        }
        let path = reads("set LARP_FRAME_TIMES=C:\\my folder\\a=b.txt");
        assert_eq!(path.active, [("LARP_FRAME_TIMES".into(), "C:\\my folder\\a=b.txt".into())]);
    }

    #[test]
    fn notes_are_skipped_and_the_last_line_counts() {
        let read = reads("# a note\r\n\r\n; one\r\n// one\r\nrem one\r\nLARP_A=1\r\nLARP_B=2\r\nLARP_A=3\r\n");
        assert_eq!(read.active, [("LARP_B".into(), "2".into()), ("LARP_A".into(), "3".into())]);
        assert!(read.problems.is_empty());
    }

    #[test]
    fn what_cannot_be_set_is_named_with_its_line() {
        let read = reads("PATH=C:\\\nLARP_=1\nLARP_X\nLARP_Y=\nset LARP_VSYNC=1\nLARP A=1\né\nLARP_OK=1");
        assert_eq!(read.active, [("LARP_OK".into(), "1".into())]);
        let lines: Vec<_> = read.problems.iter().map(|p| (p.line, p.why)).collect();
        assert_eq!(lines, [(1, NOT_OURS), (2, NOT_OURS), (3, NO_VALUE), (4, NO_VALUE), (5, OWNED), (6, NOT_OURS), (7, NOT_OURS)]);
        assert_eq!(read.problems[4].text, "LARP_VSYNC");
    }

    #[test]
    fn the_tab_goes_before_the_launchers_own_environment() {
        let active = [("PATH".to_owned(), "tab".to_owned())];
        assert_eq!(given(&active, "PATH"), Some("tab".into()));
        assert_eq!(given(&[], "PATH"), std::env::var_os("PATH"));
        assert_eq!(given(&active, "LARP_NOT_THERE_AT_ALL"), None);
    }
}
