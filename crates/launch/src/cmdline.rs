//! `Commandline::splitArgs`, `expandVariables`, `process` (Prism 12.0.0).

use std::collections::BTreeMap;

fn ch(u: u16) -> Option<char> {
    char::from_u32(u as u32)
}

fn is_space(u: u16) -> bool {
    ch(u).is_some_and(char::is_whitespace)
}

fn is_letter_or_number(u: u16) -> bool {
    ch(u).is_some_and(char::is_alphanumeric)
}

/// Shell-like split: whitespace separates, `"` and `'` quote; inside quotes a
/// backslash escapes only the matching quote or another backslash.
pub fn split_args(args: &str) -> Vec<String> {
    let s: Vec<u16> = args.encode_utf16().collect();
    let mut argv = Vec::new();
    let mut current: Vec<u16> = Vec::new();
    let mut escape = false;
    let mut inquotes: Option<u16> = None;
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if escape {
            current.push(c);
            escape = false;
        } else if let Some(q) = inquotes {
            if c == '\\' as u16 && i + 1 < s.len() && (s[i + 1] == q || s[i + 1] == '\\' as u16) {
                escape = true;
            } else if c == q {
                inquotes = None;
            } else {
                current.push(c);
            }
        } else if is_space(c) {
            if !current.is_empty() {
                argv.push(String::from_utf16_lossy(&current));
                current.clear();
            }
        } else if c == '"' as u16 || c == '\'' as u16 {
            inquotes = Some(c);
        } else {
            current.push(c);
        }
        i += 1;
    }
    if !current.is_empty() {
        argv.push(String::from_utf16_lossy(&current));
    }
    argv
}

/// `$NAME` / `${NAME}` expansion; unknown or empty variables are left as-is.
pub fn expand_variables(input: &str, dict: &BTreeMap<String, String>) -> String {
    #[derive(PartialEq)]
    enum St {
        Base,
        MaybeBrace,
        Variable,
        Brace,
    }
    let lookup = |name: &[u16]| -> Vec<u16> {
        dict.get(&String::from_utf16_lossy(name)).map(|v| v.encode_utf16().collect()).unwrap_or_default()
    };
    let mut r: Vec<u16> = input.encode_utf16().collect();
    let mut st = St::Base;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < r.len() {
        let c = r[i];
        i += 1;
        match st {
            St::Base => {
                if c == '$' as u16 {
                    st = St::MaybeBrace;
                }
            }
            St::MaybeBrace => {
                if c == '{' as u16 {
                    st = St::Brace;
                    start = i;
                } else if is_letter_or_number(c) || c == '_' as u16 {
                    st = St::Variable;
                    start = i - 1;
                } else {
                    st = St::Base;
                }
            }
            St::Brace => {
                if c == '}' as u16 {
                    let res = lookup(&r[start..i - 1]);
                    if !res.is_empty() {
                        r.splice(start - 2..i, res.iter().copied());
                        i = start - 2 + res.len();
                    }
                    st = St::Base;
                }
            }
            St::Variable => {
                if !is_letter_or_number(c) && c != '_' as u16 {
                    let res = lookup(&r[start..i - 1]);
                    if !res.is_empty() {
                        r.splice(start - 1..i - 1, res.iter().copied());
                        i = start - 1 + res.len();
                    }
                    st = St::Base;
                }
            }
        }
    }
    if st == St::Variable {
        let res = lookup(&r[start..]);
        if !res.is_empty() {
            r.splice(start - 1.., res);
        }
    }
    String::from_utf16_lossy(&r)
}

/// `Commandline::process`: split, then expand variables in every argument.
pub fn process(cmd: &str, dict: &BTreeMap<String, String>) -> Vec<String> {
    split_args(cmd).into_iter().map(|a| expand_variables(&a, dict)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split() {
        assert_eq!(split_args(r#"-Dfoo=bar "-Dquoted=a b" -XX:+UseG1GC"#), vec!["-Dfoo=bar", "-Dquoted=a b", "-XX:+UseG1GC"]);
        assert_eq!(split_args(r#"'a "b"' "c \" d" "C:\path\x" "e\\f""#), vec![r#"a "b""#, r#"c " d"#, r"C:\path\x", r"e\f"]);
        assert_eq!(split_args("  "), Vec::<String>::new());
        assert_eq!(split_args(r#"a\ b"#), vec![r"a\", "b"], "backslash outside quotes is literal");
    }

    #[test]
    fn expand() {
        let d = BTreeMap::from([("INST_NAME".to_string(), "My Inst".to_string()), ("X".to_string(), "1".to_string()), ("E".to_string(), String::new())]);
        assert_eq!(expand_variables("$INST_NAME-${X}$X!", &d), "My Inst-11!");
        assert_eq!(expand_variables("$UNKNOWN ${E} $", &d), "$UNKNOWN ${E} $");
        assert_eq!(expand_variables("pre$X", &d), "pre1");
        assert_eq!(process(r#"sh -c "echo $INST_NAME""#, &d), vec!["sh", "-c", "echo My Inst"]);
    }
}
