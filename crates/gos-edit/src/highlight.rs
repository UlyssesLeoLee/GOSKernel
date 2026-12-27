//! One small lexer, driven by per-language data as IDE1.0's `TypeConfig` is.

use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Plain,
    Keyword,
    Type,
    Number,
    Text,
    Comment,
    Heading,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Language {
    pub name: &'static str,
    extensions: &'static [&'static str],
    pub line_comment: &'static str,
    block_comment: Option<(&'static str, &'static str)>,
    quotes: &'static str,
    keywords: &'static [&'static str],
}

const C_BLOCK: Option<(&str, &str)> = Some(("/*", "*/"));

static LANGUAGES: &[Language] = &[
    Language {
        name: "Rust",
        extensions: &["rs"],
        line_comment: "//",
        block_comment: C_BLOCK,
        quotes: "\"",
        keywords: &[
            "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false",
            "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return",
            "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while",
        ],
    },
    Language {
        name: "C",
        extensions: &["c", "h", "cpp", "hpp", "cc"],
        line_comment: "//",
        block_comment: C_BLOCK,
        quotes: "\"'",
        keywords: &[
            "break", "case", "char", "class", "const", "continue", "default", "do", "double", "else", "enum",
            "extern", "float", "for", "goto", "if", "inline", "int", "long", "namespace", "private", "public",
            "return", "short", "signed", "sizeof", "static", "struct", "switch", "template", "typedef", "union",
            "unsigned", "using", "virtual", "void", "volatile", "while",
        ],
    },
    Language {
        name: "Python",
        extensions: &["py", "pyw"],
        line_comment: "#",
        block_comment: None,
        quotes: "\"'",
        keywords: &[
            "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else",
            "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "None",
            "nonlocal", "not", "or", "pass", "raise", "return", "True", "try", "while", "with", "yield",
        ],
    },
    Language {
        name: "TypeScript",
        extensions: &["ts", "tsx", "mts", "cts", "js", "jsx", "json"],
        line_comment: "//",
        block_comment: C_BLOCK,
        quotes: "\"'`",
        keywords: &[
            "async", "await", "break", "case", "catch", "class", "const", "continue", "default", "delete", "do",
            "else", "enum", "export", "extends", "false", "finally", "for", "function", "if", "import", "in",
            "instanceof", "interface", "let", "new", "null", "of", "return", "static", "super", "switch", "this",
            "throw", "true", "try", "type", "typeof", "undefined", "var", "void", "while", "yield",
        ],
    },
    Language {
        name: "Cypher",
        extensions: &["cypher", "cql"],
        line_comment: "//",
        block_comment: C_BLOCK,
        quotes: "\"'",
        keywords: &[
            "AND", "AS", "BY", "CREATE", "DELETE", "DETACH", "LIMIT", "MATCH", "MERGE", "NOT", "OR", "ORDER",
            "REMOVE", "RETURN", "SET", "UNWIND", "WHERE", "WITH",
        ],
    },
    Language {
        name: "TOML",
        extensions: &["toml", "ini", "cfg", "yaml", "yml", "sh", "ps1"],
        line_comment: "#",
        block_comment: None,
        quotes: "\"'",
        keywords: &["true", "false"],
    },
    Language { name: "Markdown", extensions: &["md"], line_comment: "", block_comment: None, quotes: "", keywords: &[] },
];

impl Language {
    pub fn of(extension: &str) -> Option<&'static Language> {
        LANGUAGES.iter().find(|l| l.extensions.iter().any(|e| e.eq_ignore_ascii_case(extension)))
    }

    /// Kind of every character on a line.  `in_comment` carries an open block
    /// comment from line to line.
    pub fn highlight(&self, line: &str, in_comment: &mut bool) -> Vec<Token> {
        let chars: Vec<char> = line.chars().collect();
        if self.name == "Markdown" {
            let kind = match chars.first() {
                Some('#') => Token::Heading,
                Some('>') => Token::Comment,
                _ => Token::Plain,
            };
            return alloc::vec![kind; chars.len()];
        }
        let mut out = Vec::with_capacity(chars.len());
        let starts = |at: usize, mark: &str| {
            !mark.is_empty() && mark.chars().enumerate().all(|(i, c)| chars.get(at + i) == Some(&c))
        };
        while out.len() < chars.len() {
            let at = out.len();
            if let Some((open, close)) = self.block_comment {
                if *in_comment || starts(at, open) {
                    let from = if *in_comment { at } else { at + open.len() };
                    let end = (from..chars.len()).find(|&i| starts(i, close)).map(|i| i + close.len());
                    *in_comment = end.is_none();
                    out.resize(end.unwrap_or(chars.len()), Token::Comment);
                    continue;
                }
            }
            if starts(at, self.line_comment) {
                out.resize(chars.len(), Token::Comment);
            } else if self.quotes.contains(chars[at]) {
                let mut end = at + 1;
                while end < chars.len() && chars[end] != chars[at] {
                    end += if chars[end] == '\\' { 2 } else { 1 };
                }
                out.resize((end + 1).min(chars.len()), Token::Text);
            } else if chars[at].is_ascii_digit() {
                let n = chars[at..].iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.')).count();
                out.resize(at + n, Token::Number);
            } else if chars[at].is_alphabetic() || chars[at] == '_' {
                let word: String = chars[at..].iter().take_while(|c| c.is_alphanumeric() || **c == '_').collect();
                let kind = if self.keywords.contains(&word.as_str()) {
                    Token::Keyword
                } else if chars[at].is_ascii_uppercase() {
                    Token::Type
                } else {
                    Token::Plain
                };
                out.resize(at + word.chars().count(), kind);
            } else {
                out.push(Token::Plain);
            }
        }
        out
    }
}
