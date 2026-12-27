use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug)]
pub struct Token<'a> {
    pub text: &'a str,
    pub start: usize,
    pub line: usize,
}

pub struct DirectiveGroup<'a> {
    pub start: usize,
    pub line: usize,
    pub end: usize,
    pub directives: Vec<&'a str>,
}

pub struct File<'a> {
    pub src: &'a str,
    pub tokens: Vec<Token<'a>>,
    pub directives: Vec<DirectiveGroup<'a>>,
    pub nolints: Vec<Token<'a>>,
    pub nosec: Vec<Token<'a>>,
    pairs: Vec<Option<usize>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Finding {
    pub code: &'static str,
    pub message: String,
    pub line: usize,
    pub column: usize,
}

// One token view for framework rules and go-zero .api files. rasp-go checks Go syntax.
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"//[^\n]*|(?s:/\*.*?\*/)|`[^`]*`|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|"#,
        r"[\p{L}_][\p{L}\p{Nd}_]*|[0-9][0-9_]*|",
        r"\.\.\.|<<=?|>>=?|&\^=?|:=|==|!=|<=|>=|&&|\|\||\+\+|--|<-|[-+*/%&|^]=|\S"
    ))
    .unwrap()
});

impl<'a> File<'a> {
    pub fn parse(src: &'a str) -> Result<Self, String> {
        let mut tokens: Vec<Token<'a>> = Vec::new();
        let mut pairs = Vec::new();
        let mut directives: Vec<DirectiveGroup<'a>> = Vec::new();
        let mut nolints = Vec::new();
        let mut nosec = Vec::new();
        let mut group = None;
        let mut opens = Vec::new();
        let (mut line, mut prev) = (1, 0);
        for m in TOKEN.find_iter(src) {
            let text = m.as_str();
            if m.start() == 0 && text == "\u{feff}" {
                continue;
            }
            line += src[prev..m.start()].bytes().filter(|&b| b == b'\n').count();
            prev = m.start();
            if text.starts_with("//") || text.starts_with("/*") {
                if text.contains("#nosec") || text.starts_with("//gosec:disable") {
                    nosec.push(Token {
                        text,
                        start: m.start(),
                        line,
                    });
                }
                if let Some(body) = text
                    .strip_prefix("//")
                    .and_then(|s| s.trim_start().strip_prefix("nolint"))
                    && !body.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                {
                    nolints.push(Token {
                        text: text.trim_end_matches('\r'),
                        start: m.start(),
                        line,
                    });
                }
                // Go groups adjacent comments of either kind. A trailing
                // comment on a statement is separate from the next line.
                let (start, first, _) = group.filter(|&(_, _, last)| line <= last + 1).unwrap_or((
                    m.start(),
                    line,
                    line,
                ));
                let end = line + text.bytes().filter(|&b| b == b'\n').count();
                group = tokens
                    .last()
                    .is_none_or(|t| t.line < first)
                    .then_some((start, first, end));
                let rule = text
                    .trim_start_matches(['/', ' '])
                    .trim_end_matches('\r')
                    .strip_prefix("nolint")
                    .filter(|s| s.is_empty() || s.starts_with([' ', ':']));
                if let Some(d) = directives.last_mut().filter(|d| d.start == start) {
                    d.end = end;
                    d.directives.extend(rule);
                } else if let Some(rule) = rule {
                    directives.push(DirectiveGroup {
                        start,
                        line: first,
                        end,
                        directives: vec![rule],
                    });
                }
                continue;
            }
            group = None;
            let i = tokens.len();
            let mut partner = None;
            match text {
                "(" => opens.push((i, ")")),
                "[" => opens.push((i, "]")),
                "{" => opens.push((i, "}")),
                ")" | "]" | "}" => match opens.pop() {
                    Some((j, close)) if text == close => {
                        pairs[j] = Some(i);
                        partner = Some(j);
                    }
                    _ => return Err(format!("syntax at line {line}: unexpected {text}")),
                },
                _ => (),
            }
            tokens.push(Token {
                text,
                line,
                start: m.start(),
            });
            pairs.push(partner);
        }
        if let Some((j, close)) = opens.pop() {
            return Err(format!(
                "syntax at line {}: missing {close}",
                tokens[j].line
            ));
        }
        Ok(Self {
            src,
            tokens,
            pairs,
            directives,
            nolints,
            nosec,
        })
    }

    pub fn is_generated(&self) -> bool {
        let header = self.tokens.first().map_or("", |t| &self.src[..t.start]);
        header
            .trim_start_matches('\u{feff}')
            .lines()
            .any(|s| s.starts_with("// Code generated ") && s.ends_with(" DO NOT EDIT."))
    }

    pub fn text(&self, i: usize) -> &'a str {
        self.tokens.get(i).map_or("", |t| t.text)
    }

    pub fn pair(&self, i: usize) -> Option<usize> {
        self.pairs.get(i).copied().flatten()
    }

    pub fn import<'b>(&'b self, path: &str, default: &'b str) -> Option<&'b str> {
        for (i, _) in self
            .tokens
            .iter()
            .enumerate()
            .filter(|(_, t)| t.text == "import")
        {
            let mut j = i + 1;
            let end = if self.text(j) == "(" {
                j += 1;
                self.pair(j - 1)?
            } else {
                j + 1
            };
            while j < end {
                if self.text(j) == ";" {
                    j += 1;
                    continue;
                }
                let name = if self.text(j).starts_with(['"', '`']) {
                    default
                } else {
                    j += 1;
                    self.text(j - 1)
                };
                if self.text(j).trim_matches(['"', '`']) == path && !matches!(name, "_" | ".") {
                    return Some(name);
                }
                j += 1;
            }
        }
        None
    }

    pub fn fields(&self) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
        let mut fields = Vec::new();
        for (i, t) in self.tokens.iter().enumerate() {
            if t.text != "struct" || self.text(i + 1) != "{" {
                continue;
            }
            let mut start = i + 2;
            let mut j = start;
            while j < self.pair(i + 1).unwrap() {
                let tok = self.tokens[j];
                if tok.text.starts_with(['"', '`']) && j > start {
                    let mut last = start;
                    while self.text(last + 1) == "," {
                        last += 2;
                    }
                    if let Some(name) = (start..=last)
                        .step_by(2)
                        .find(|&n| self.text(n).starts_with(char::is_uppercase))
                    {
                        let ty = if last + 1 == j
                            || matches!(self.text(last + 1), "." | "[")
                                && self.pair(last + 1) == Some(j - 1)
                        {
                            start
                        } else {
                            last + 1
                        };
                        fields.push((name, ty, j));
                    } else if self.text(start) == "*"
                        || self.text(start + 1) == "."
                        || start + 1 == j
                    {
                        fields.push((start, start, j));
                    }
                }
                if matches!(tok.text, "{" | "[" | "(") {
                    j = self.pair(j).unwrap();
                }
                let last = self.tokens[j];
                j += 1;
                if last.text == ";"
                    || (self.tokens[j].line > last.line
                        && !matches!(
                            last.text,
                            "," | "."
                                | "*"
                                | "<-"
                                | "map"
                                | "chan"
                                | "struct"
                                | "interface"
                                | "func"
                        ))
                {
                    start = j;
                }
            }
        }
        fields.into_iter()
    }

    pub fn column(&self, start: usize) -> usize {
        start + 1 - self.src[..start].rfind('\n').map_or(0, |i| i + 1)
    }

    pub fn finding(&self, index: usize, code: &'static str, message: impl Into<String>) -> Finding {
        let token = self.tokens[index];
        let column = self.column(token.start);
        Finding {
            line: token.line,
            column,
            code,
            message: message.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn byte_order_mark_is_not_a_token_and_offsets_stay_in_bytes() {
        let file = File::parse("\u{feff}package demo\n").unwrap();
        assert_eq!(file.text(0), "package");
        assert_eq!(file.tokens[0].start, 3);
    }
    #[test]
    fn literal_comments_imports_and_nested_fields() {
        let f=File::parse("package p\nimport (a \"gorm.io/gorm\"; \"fmt\")\n/* { */ type T struct { a, B []string `validate:\"dive\"`; C struct{ D int `json:\"d\"` } `json:\"c\"` }").unwrap();
        assert_eq!(f.import("gorm.io/gorm", "gorm"), Some("a"));
        assert_eq!(f.import("fmt", "fmt"), Some("fmt"));
        let mut seen: Vec<_> = f.fields().map(|(n, t, _)| (f.text(n), f.text(t))).collect();
        seen.sort();
        assert_eq!(seen, [("B", "["), ("C", "struct"), ("D", "int")]);
        assert!(File::parse("{[}]").is_err());
    }
}
