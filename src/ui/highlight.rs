//! A small hand-rolled syntax highlighter for code blocks in chat messages.
//!
//! One scanner covers the common languages (keyword sets differ); it recognises comments,
//! strings, numbers, keywords, types, function calls and punctuation. State is carried
//! across the lines of a block so multi-line `/* */` comments stay coloured.

/// Token kind, mapped to a theme colour by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    Plain,
    Keyword,
    Type,
    String,
    Number,
    Comment,
    Func,
    Punct,
    Const,
}

/// Scanner state carried across the lines of one code block.
#[derive(Default)]
pub struct HlState {
    in_block_comment: bool,
}

struct Lang {
    line_comment: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    keywords: &'static [&'static str],
    constants: &'static [&'static str],
    strings: &'static [char],
}

const RUST: Lang = Lang {
    line_comment: &["//"],
    block_comment: Some(("/*", "*/")),
    keywords: &["as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32", "f64", "bool", "char", "str"],
    constants: &["None", "Some", "Ok", "Err"],
    strings: &['"', '\''],
};

const PYTHON: Lang = Lang {
    line_comment: &["#"],
    block_comment: None,
    keywords: &["and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return", "True", "try", "while", "with", "yield", "self"],
    constants: &["int", "float", "str", "bool", "list", "dict", "set", "tuple"],
    strings: &['"', '\''],
};

const JS: Lang = Lang {
    line_comment: &["//"],
    block_comment: Some(("/*", "*/")),
    keywords: &["async", "await", "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "export", "extends", "false", "finally", "for", "function", "if", "import", "in", "instanceof", "interface", "let", "new", "null", "of", "return", "super", "switch", "this", "throw", "true", "try", "type", "typeof", "undefined", "var", "void", "while", "yield"],
    constants: &["NaN", "Infinity", "console", "Math", "JSON", "Object", "Array", "String", "Number", "Boolean", "Promise"],
    strings: &['"', '\'', '`'],
};

const C_LIKE: Lang = Lang {
    line_comment: &["//"],
    block_comment: Some(("/*", "*/")),
    keywords: &["auto", "bool", "break", "case", "catch", "char", "class", "const", "continue", "default", "delete", "do", "double", "else", "enum", "explicit", "extern", "false", "float", "for", "friend", "goto", "if", "inline", "int", "long", "namespace", "new", "operator", "private", "protected", "public", "return", "short", "signed", "sizeof", "static", "struct", "switch", "template", "this", "throw", "true", "try", "typedef", "union", "unsigned", "using", "virtual", "void", "while", "go", "defer", "func", "package", "var", "nil", "string", "error", "range", "map", "chan", "select", "interface", "extends", "final", "implements", "import", "synchronized", "throws", "abstract", "native", "transient", "volatile"],
    constants: &["std", "cout", "endl", "printf", "println", "fmt", "err"],
    strings: &['"', '\''],
};

const SHELL: Lang = Lang {
    line_comment: &["#"],
    block_comment: None,
    keywords: &["if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "case", "esac", "function", "return", "export", "local", "source", "alias", "echo", "cd", "ls", "cat", "grep", "sed", "awk", "sudo", "apt", "pacman", "cargo", "rustup", "git", "npm", "pip"],
    constants: &[],
    strings: &['"', '\''],
};

const CONFIG: Lang = Lang {
    line_comment: &["#"],
    block_comment: None,
    keywords: &["true", "false", "yes", "no", "on", "off", "null", "nil"],
    constants: &[],
    strings: &['"', '\''],
};

const JSON: Lang = Lang {
    line_comment: &[],
    block_comment: None,
    keywords: &["true", "false", "null"],
    constants: &[],
    strings: &['"'],
};

fn lang_for(name: &str) -> Option<&'static Lang> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "rust" | "rs" => &RUST,
        "python" | "py" => &PYTHON,
        "javascript" | "js" | "jsx" | "typescript" | "ts" | "tsx" => &JS,
        "c" | "cpp" | "c++" | "cc" | "h" | "hpp" | "java" | "go" | "golang" | "kt" | "kotlin" | "swift" | "scala" | "cs" | "csharp" => &C_LIKE,
        "sh" | "bash" | "shell" | "zsh" | "console" | "sql" => &SHELL,
        "toml" | "yaml" | "yml" | "ini" | "properties" | "dockerfile" | "makefile" => &CONFIG,
        "json" => &JSON,
        _ => return None,
    })
}

/// Whether the language is recognised (used to skip highlighting entirely otherwise).
pub fn is_supported(name: &str) -> bool {
    lang_for(name).is_some()
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Highlight one line into (text, kind) tokens; tabs become four spaces.
pub fn highlight(line: &str, lang_name: &str, state: &mut HlState) -> Vec<(String, Tok)> {
    let line = line.replace('\t', "    ");
    let Some(lang) = lang_for(lang_name) else {
        return vec![(line, Tok::Plain)];
    };
    let chars: Vec<char> = line.chars().collect();
    let mut out: Vec<(String, Tok)> = Vec::new();
    let mut i = 0;
    let starts_with = |i: usize, tag: &str| chars.get(i..i + tag.chars().count()).is_some_and(|w| w.iter().collect::<String>() == tag);

    if state.in_block_comment {
        if let Some(lang_block) = lang.block_comment {
            let end = lang_block.1;
            let mut j = i;
            while j < chars.len() && !starts_with(j, end) {
                j += 1;
            }
            if j < chars.len() {
                let text: String = chars[i..j + end.len()].iter().collect();
                out.push((text, Tok::Comment));
                i = j + end.len();
                state.in_block_comment = false;
            } else {
                out.push((line.clone(), Tok::Comment));
                return out;
            }
        } else {
            state.in_block_comment = false;
        }
    }

    while i < chars.len() {
        let c = chars[i];
        // Comments.
        if lang.line_comment.iter().any(|t| starts_with(i, t)) {
            out.push((chars[i..].iter().collect(), Tok::Comment));
            break;
        }
        if let Some((open, close)) = lang.block_comment {
            if starts_with(i, open) {
                let mut j = i + open.chars().count();
                while j < chars.len() && !starts_with(j, close) {
                    j += 1;
                }
                if j < chars.len() {
                    out.push((chars[i..j + close.len()].iter().collect(), Tok::Comment));
                    i = j + close.len();
                } else {
                    out.push((chars[i..].iter().collect(), Tok::Comment));
                    state.in_block_comment = true;
                    break;
                }
                continue;
            }
        }
        // Strings.
        if lang.strings.contains(&c) {
            let quote = c;
            let mut j = i + 1;
            while j < chars.len() {
                if chars[j] == '\\' {
                    j += 2;
                    continue;
                }
                if chars[j] == quote {
                    break;
                }
                j += 1;
            }
            let end = (j + 1).min(chars.len());
            out.push((chars[i..end].iter().collect(), Tok::String));
            i = end;
            continue;
        }
        // Numbers.
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit())) {
            let mut j = i;
            while j < chars.len() && (chars[j].is_ascii_hexdigit() || chars[j] == '.' || chars[j] == '_' || ((chars[j] == '+' || chars[j] == '-') && j > i && matches!(chars[j - 1], 'e' | 'E' | 'p' | 'P'))) {
                j += 1;
            }
            out.push((chars[i..j].iter().collect(), Tok::Number));
            i = j;
            continue;
        }
        // Identifiers.
        if is_ident_start(c) {
            let mut j = i;
            while j < chars.len() && is_ident(chars[j]) {
                j += 1;
            }
            let word: String = chars[i..j].iter().collect();
            let mut k = j;
            while k < chars.len() && chars[k] == ' ' {
                k += 1;
            }
            let kind = if lang.keywords.contains(&word.as_str()) {
                Tok::Keyword
            } else if lang.constants.contains(&word.as_str()) {
                Tok::Const
            } else if chars.get(k) == Some(&'(') {
                Tok::Func
            } else if word.chars().next().is_some_and(|c| c.is_uppercase()) {
                Tok::Type
            } else {
                Tok::Plain
            };
            out.push((word, kind));
            i = j;
            continue;
        }
        // Punctuation and whitespace.
        out.push((c.to_string(), Tok::Punct));
        i += 1;
    }

    // Merge runs of the same kind so fewer elements are laid out.
    let mut merged: Vec<(String, Tok)> = Vec::new();
    for (text, kind) in out {
        if let Some(last) = merged.last_mut() {
            if last.1 == kind && kind != Tok::Func {
                last.0.push_str(&text);
                continue;
            }
        }
        merged.push((text, kind));
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_line_is_tokenised() {
        let mut st = HlState::default();
        let toks = highlight("let x: f32 = 1.5; // вес", "rust", &mut st);
        assert_eq!(toks[0].1, Tok::Keyword); // let
        assert_eq!(toks[1].0, " ");
        let f32 = toks.iter().find(|(t, _)| t == "f32").unwrap();
        assert_eq!(f32.1, Tok::Keyword);
        let num = toks.iter().find(|(t, _)| t == "1.5").unwrap();
        assert_eq!(num.1, Tok::Number);
        let comment = toks.last().unwrap();
        assert_eq!(comment.1, Tok::Comment);
        assert!(comment.0.contains("вес"));
    }

    #[test]
    fn block_comment_spans_lines() {
        let mut st = HlState::default();
        let first = highlight("/* начало", "rust", &mut st);
        assert_eq!(first[0].1, Tok::Comment);
        assert!(st.in_block_comment);
        let second = highlight("конец */ let", "rust", &mut st);
        assert_eq!(second[0].1, Tok::Comment);
        assert!(second[0].0.contains("*/"));
        assert_eq!(second.last().unwrap().1, Tok::Keyword);
        assert!(!st.in_block_comment);
    }

    #[test]
    fn strings_and_calls() {
        let mut st = HlState::default();
        let toks = highlight("print(\"hi\")", "python", &mut st);
        assert_eq!(toks[0].1, Tok::Func);
        assert!(toks.iter().any(|(t, k)| t.contains("\"hi\"") && *k == Tok::String));
    }

    #[test]
    fn unknown_language_stays_plain() {
        let mut st = HlState::default();
        assert_eq!(highlight("let x", "brainfuck", &mut st), vec![("let x".to_string(), Tok::Plain)]);
    }
}
