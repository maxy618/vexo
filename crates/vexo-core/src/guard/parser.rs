//! Fault-tolerant POSIX/bash shell lexer and parser.
//!
//! This is intentionally independent from any shell runtime. It scales to the
//! subset of shell syntax relevant for pre-execution policy decisions and
//! preserves command substitution, heredocs, redirections, pipelines,
//! assignments, functions and common compound commands.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connector {
    Seq,
    And,
    Or,
    Pipe,
    Background,
}

#[derive(Debug, Clone, Default)]
pub struct Program {
    pub steps: Vec<Step>,
    pub parse_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Step {
    pub command: Command,
    pub next: Connector,
}

#[derive(Debug, Clone)]
pub enum Command {
    Simple(SimpleCommand),
    Program {
        bodies: Vec<Program>,
        subshell: bool,
        uncertain: bool,
    },
    FunctionDef {
        name: String,
        body: Program,
    },
}

#[derive(Debug, Clone, Default)]
pub struct SimpleCommand {
    pub assignments: Vec<Assignment>,
    pub words: Vec<Word>,
    pub redirects: Vec<Redirect>,
    pub heredoc_body: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Assignment {
    pub name: String,
    pub value: Word,
}

#[derive(Debug, Clone)]
pub struct Redirect {
    pub op: RedirectOp,
    pub target: Word,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectOp {
    Write,
    Append,
    Read,
    HereString,
    HereDoc,
    Dup,
}

#[derive(Debug, Clone, Default)]
pub struct Word {
    pub parts: Vec<Part>,
    pub raw: String,
    pub has_unquoted_glob: bool,
}

#[derive(Debug, Clone)]
pub enum Part {
    Lit(String),
    Var { name: String, quoted: bool },
    CmdSub { inner: String, quoted: bool },
    Arith { raw: String, quoted: bool },
}

impl Word {
    pub fn literal_text(&self) -> Option<String> {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                Part::Lit(s) => out.push_str(s),
                _ => return None,
            }
        }
        Some(out)
    }

    pub fn plain(&self) -> String {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                Part::Lit(s) => out.push_str(s),
                Part::Var { name, .. } => {
                    out.push('$');
                    out.push_str(name);
                }
                Part::CmdSub { inner, .. } => {
                    out.push_str("$(");
                    out.push_str(inner);
                    out.push(')');
                }
                Part::Arith { raw, .. } => {
                    out.push_str("$((");
                    out.push_str(raw);
                    out.push_str("))");
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone)]
enum Token {
    Word(Word),
    Op(String),
    HereDocBody(String),
}

struct Lexer {
    chars: Vec<char>,
    i: usize,
    pending_heredocs: Vec<(String, bool)>,
    expect_heredoc: Option<bool>,
}

fn is_word_break(c: char) -> bool {
    c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>')
}

impl Lexer {
    fn new(input: &str) -> Self {
        Self {
            chars: input.chars().collect(),
            i: 0,
            pending_heredocs: Vec::new(),
            expect_heredoc: None,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.i).copied()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.chars.get(self.i + n).copied()
    }

    fn starts_with(&self, s: &str) -> bool {
        let expected: Vec<char> = s.chars().collect();
        self.chars
            .get(self.i..)
            .is_some_and(|rest| rest.starts_with(&expected))
    }

    fn tokenize(mut self) -> (Vec<Token>, Option<String>) {
        let mut out = Vec::new();
        let mut error = None;
        loop {
            let tok = match self.next_token() {
                Ok(Some(t)) => t,
                Ok(None) => break,
                Err(e) => {
                    error = Some(e);
                    break;
                }
            };
            let is_newline = matches!(&tok, Token::Op(op) if op == "\n");
            out.push(tok);
            if is_newline {
                self.read_heredoc_bodies(&mut out);
            }
        }
        if !self.pending_heredocs.is_empty() {
            self.read_heredoc_bodies(&mut out);
        }
        (out, error)
    }

    fn read_heredoc_bodies(&mut self, out: &mut Vec<Token>) {
        if self.pending_heredocs.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending_heredocs);
        for (delim, strip_tabs) in pending {
            let mut lines: Vec<String> = Vec::new();
            loop {
                if self.i >= self.chars.len() {
                    break;
                }
                let start = self.i;
                while self.i < self.chars.len() && self.chars[self.i] != '\n' {
                    self.i += 1;
                }
                let line: String = self.chars[start..self.i].iter().collect();
                if self.i < self.chars.len() && self.chars[self.i] == '\n' {
                    self.i += 1;
                }
                let candidate = if strip_tabs {
                    line.trim_start_matches('\t')
                } else {
                    line.as_str()
                };
                if candidate == delim {
                    break;
                }
                lines.push(line);
            }
            out.push(Token::HereDocBody(lines.join("\n")));
        }
    }

    fn consume_op(&mut self) -> Option<String> {
        let c = self.peek()?;
        let rest = &self.chars[self.i..];
        // Redirection with optional leading file descriptor, e.g. 2>, 10>>.
        if c.is_ascii_digit() {
            let mut j = self.i;
            while j < self.chars.len() && self.chars[j].is_ascii_digit() {
                j += 1;
            }
            if j < self.chars.len() && matches!(self.chars[j], '<' | '>') {
                let prefix: String = self.chars[self.i..j].iter().collect();
                self.i = j;
                let op = self.consume_redirect_op();
                return Some(format!("{prefix}{op}"));
            }
        }
        if matches!(c, '<' | '>') {
            return Some(self.consume_redirect_op());
        }
        if c == '\n' {
            self.i += 1;
            return Some("\n".into());
        }
        for candidate in ["&&", "||", "|&", ";;", ";", "|", "&", "(", ")"] {
            if rest.starts_with(&candidate.chars().collect::<Vec<_>>()[..]) {
                self.i += candidate.len();
                return Some(candidate.to_string());
            }
        }
        None
    }

    fn consume_redirect_op(&mut self) -> String {
        let rest = &self.chars[self.i..];
        let candidates = [
            "<<<", "<<-", "<<", "&>>", "&>", ">>", ">|", ">&", "<&", "<>", ">", "<",
        ];
        for candidate in candidates {
            if rest.starts_with(&candidate.chars().collect::<Vec<_>>()[..]) {
                self.i += candidate.len();
                return candidate.to_string();
            }
        }
        // Fallback for &> handled only when current char is '<' or '>', so this is unreachable.
        let c = self.peek().unwrap_or('>');
        self.i += 1;
        c.to_string()
    }

    fn next_token(&mut self) -> Result<Option<Token>, String> {
        loop {
            let Some(c) = self.peek() else {
                return Ok(None);
            };
            if c == '\\' && self.peek_at(1) == Some('\n') {
                self.i += 2;
                continue;
            }
            if c == '#' {
                // '#' starts a comment only at the start of a token.
                while let Some(ch) = self.peek() {
                    if ch == '\n' {
                        break;
                    }
                    self.i += 1;
                }
                continue;
            }
            if c.is_whitespace() && c != '\n' {
                self.i += 1;
                continue;
            }
            let proc_sub = matches!(c, '<' | '>') && self.peek_at(1) == Some('(');
            if !proc_sub
                && (matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>' | '\n')
                    || (c.is_ascii_digit() && self.looks_like_fd_redirect()))
            {
                if c == '&' && (self.starts_with("&>") || self.starts_with("&>>")) {
                    let op = self.consume_redirect_op();
                    return Ok(Some(Token::Op(op)));
                }
                if self.starts_with("&&") || self.starts_with("||") {
                    let op = self.consume_op().unwrap_or_default();
                    if op == "&&" || op == "||" {
                        return Ok(Some(Token::Op(op)));
                    }
                }
                if matches!(c, '<' | '>') || (c.is_ascii_digit() && self.looks_like_fd_redirect()) {
                    if self.starts_with("<<")
                        && !self.starts_with("<<<")
                        && !self.starts_with("<<-")
                    {
                        let op = self.consume_op().unwrap_or_else(|| "<<".into());
                        self.expect_heredoc = Some(false);
                        return Ok(Some(Token::Op(op)));
                    }
                    if self.starts_with("<<-") {
                        let op = self.consume_op().unwrap_or_else(|| "<<-".into());
                        self.expect_heredoc = Some(true);
                        return Ok(Some(Token::Op(op)));
                    }
                    if let Some(op) = self.consume_op() {
                        return Ok(Some(Token::Op(op)));
                    }
                }
                if let Some(op) = self.consume_op() {
                    return Ok(Some(Token::Op(op)));
                }
            }
            if self.i >= self.chars.len() {
                return Ok(None);
            }
            let word = self.lex_word()?;
            if let Some(strip_tabs) = self.expect_heredoc.take() {
                let delim = word
                    .literal_text()
                    .unwrap_or_else(|| word.plain().trim_matches(['\'', '"']).to_string());
                self.pending_heredocs.push((delim, strip_tabs));
            }
            return Ok(Some(Token::Word(word)));
        }
    }

    fn looks_like_fd_redirect(&self) -> bool {
        let mut j = self.i;
        while j < self.chars.len() && self.chars[j].is_ascii_digit() {
            j += 1;
        }
        j < self.chars.len() && matches!(self.chars[j], '<' | '>')
    }

    fn lex_word(&mut self) -> Result<Word, String> {
        let mut word = Word::default();
        let mut buf = String::new();
        let start = self.i;
        while let Some(c) = self.peek() {
            let proc_sub = matches!(c, '<' | '>') && matches!(self.peek_at(1), Some('('));
            if is_word_break(c) && !proc_sub && c != '(' && c != ')' {
                break;
            }
            if c == '(' || c == ')' {
                break;
            }
            match c {
                '\\' => {
                    self.i += 1;
                    match self.peek() {
                        Some('\n') => {
                            self.i += 1;
                        }
                        Some(ch) => {
                            buf.push(ch);
                            self.i += 1;
                        }
                        None => {}
                    }
                }
                '\'' => {
                    self.flush_lit(&mut word, &mut buf);
                    self.i += 1;
                    let mut lit = String::new();
                    let mut closed = false;
                    while let Some(ch) = self.peek() {
                        self.i += 1;
                        if ch == '\'' {
                            closed = true;
                            break;
                        }
                        lit.push(ch);
                    }
                    if !lit.is_empty() {
                        word.parts.push(Part::Lit(lit));
                    } else if !closed {
                        return Err("unterminated single quote".into());
                    }
                }
                '"' => {
                    self.flush_lit(&mut word, &mut buf);
                    self.i += 1;
                    self.lex_double_quoted(&mut word)?;
                }
                '`' => {
                    self.flush_lit(&mut word, &mut buf);
                    let inner = self.read_backtick()?;
                    word.parts.push(Part::CmdSub {
                        inner,
                        quoted: false,
                    });
                }
                '$' => {
                    self.flush_lit(&mut word, &mut buf);
                    if !self.lex_dollar(&mut word, false)? {
                        buf.push('$');
                    }
                }
                '<' | '>' if matches!(self.peek_at(1), Some('(')) => {
                    self.flush_lit(&mut word, &mut buf);
                    let opener = c;
                    self.i += 1; // now at '('
                    let inner = self.read_balanced('(', ')')?;
                    let _ = opener;
                    word.parts.push(Part::CmdSub {
                        inner,
                        quoted: false,
                    });
                }
                '*' | '?' | '[' => {
                    word.has_unquoted_glob = true;
                    buf.push(c);
                    self.i += 1;
                }
                ch => {
                    buf.push(ch);
                    self.i += 1;
                }
            }
        }
        self.flush_lit(&mut word, &mut buf);
        word.raw = self.chars[start..self.i].iter().collect();
        Ok(word)
    }

    fn flush_lit(&self, word: &mut Word, buf: &mut String) {
        if !buf.is_empty() {
            word.parts.push(Part::Lit(std::mem::take(buf)));
        }
    }

    fn lex_double_quoted(&mut self, word: &mut Word) -> Result<(), String> {
        let mut lit = String::new();
        let mut closed = false;
        while let Some(c) = self.peek() {
            self.i += 1;
            match c {
                '"' => {
                    closed = true;
                    break;
                }
                '\\' => match self.peek() {
                    Some('\n') => {
                        self.i += 1;
                    }
                    Some(ch @ ('$' | '`' | '"' | '\\')) => {
                        lit.push(ch);
                        self.i += 1;
                    }
                    Some(ch) => {
                        lit.push('\\');
                        lit.push(ch);
                        self.i += 1;
                    }
                    None => {}
                },
                '$' => {
                    if !lit.is_empty() {
                        word.parts.push(Part::Lit(std::mem::take(&mut lit)));
                    }
                    self.i -= 1;
                    if !self.lex_dollar(word, true)? {
                        lit.push('$');
                        self.i += 1;
                    }
                }
                '`' => {
                    if !lit.is_empty() {
                        word.parts.push(Part::Lit(std::mem::take(&mut lit)));
                    }
                    self.i -= 1;
                    let inner = self.read_backtick()?;
                    word.parts.push(Part::CmdSub {
                        inner,
                        quoted: true,
                    });
                }
                ch => lit.push(ch),
            }
        }
        if !lit.is_empty() {
            word.parts.push(Part::Lit(lit));
        }
        if !closed {
            return Err("unterminated double quote".into());
        }
        Ok(())
    }

    fn lex_dollar(&mut self, word: &mut Word, quoted: bool) -> Result<bool, String> {
        // self.i points at '$'
        self.i += 1;
        match self.peek() {
            Some('(') => {
                if self.peek_at(1) == Some('(') {
                    self.i += 2;
                    let start = self.i;
                    let mut depth = 2usize;
                    while self.i < self.chars.len() {
                        if self.chars[self.i] == '(' {
                            depth += 1;
                        } else if self.chars[self.i] == ')' {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        self.i += 1;
                    }
                    let raw: String = self.chars[start..self.i.min(self.chars.len())]
                        .iter()
                        .collect();
                    if self.i + 1 < self.chars.len() && self.chars[self.i] == ')' {
                        self.i += 2;
                    } else {
                        return Err("unterminated arithmetic substitution".into());
                    }
                    word.parts.push(Part::Arith { raw, quoted });
                    return Ok(true);
                }
                let inner = self.read_balanced('(', ')')?;
                word.parts.push(Part::CmdSub { inner, quoted });
                Ok(true)
            }
            Some('{') => {
                self.i += 1;
                let start = self.i;
                let mut depth = 1usize;
                let mut quote: Option<char> = None;
                while self.i < self.chars.len() {
                    let c = self.chars[self.i];
                    if let Some(q) = quote {
                        if c == '\\' && q == '"' {
                            self.i += 2;
                            continue;
                        }
                        if c == q {
                            quote = None;
                        }
                        self.i += 1;
                        continue;
                    }
                    match c {
                        '\'' | '"' => quote = Some(c),
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        '\\' => {
                            self.i += 1;
                        }
                        _ => {}
                    }
                    self.i += 1;
                }
                if self.i >= self.chars.len() {
                    return Err("unterminated parameter expansion".into());
                }
                let content: String = self.chars[start..self.i].iter().collect();
                self.i += 1; // closing '}'
                word.parts.push(Part::Var {
                    name: content,
                    quoted,
                });
                Ok(true)
            }
            Some('\'') if !quoted => {
                self.i += 1;
                let start = self.i;
                let mut out = String::new();
                let mut closed = false;
                while self.i < self.chars.len() {
                    let c = self.chars[self.i];
                    self.i += 1;
                    if c == '\'' {
                        closed = true;
                        break;
                    }
                    if c == '\\' && self.i < self.chars.len() {
                        // Decode common ANSI-C escapes.
                        let e = self.chars[self.i];
                        self.i += 1;
                        match e {
                            'n' => out.push('\n'),
                            'r' => out.push('\r'),
                            't' => out.push('\t'),
                            '\\' => out.push('\\'),
                            '\'' => out.push('\''),
                            '"' => out.push('"'),
                            'x' => {
                                let mut val = 0u32;
                                let mut digits = 0;
                                while digits < 2 {
                                    if let Some(h) = self.peek().and_then(|c| c.to_digit(16)) {
                                        val = val * 16 + h;
                                        self.i += 1;
                                        digits += 1;
                                    } else {
                                        break;
                                    }
                                }
                                if let Some(ch) = char::from_u32(val) {
                                    out.push(ch);
                                }
                            }
                            '0'..='7' => {
                                let mut val = e.to_digit(8).unwrap_or(0);
                                let mut digits = 1;
                                while digits < 3 {
                                    if let Some(d) = self.peek().and_then(|c| c.to_digit(8)) {
                                        val = val * 8 + d;
                                        self.i += 1;
                                        digits += 1;
                                    } else {
                                        break;
                                    }
                                }
                                if let Some(ch) = char::from_u32(val) {
                                    out.push(ch);
                                }
                            }
                            other => {
                                out.push('\\');
                                out.push(other);
                            }
                        }
                    } else {
                        out.push(c);
                    }
                }
                let _ = start;
                if !closed {
                    return Err("unterminated ANSI-C quote".into());
                }
                word.parts.push(Part::Lit(out));
                Ok(true)
            }
            Some('"') => {
                self.i += 1;
                self.lex_double_quoted(word)?;
                Ok(true)
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                let start = self.i;
                while let Some(ch) = self.peek() {
                    if ch.is_ascii_alphanumeric() || ch == '_' {
                        self.i += 1;
                    } else {
                        break;
                    }
                }
                let name: String = self.chars[start..self.i].iter().collect();
                word.parts.push(Part::Var { name, quoted });
                Ok(true)
            }
            Some(c @ ('?' | '#' | '@' | '*' | '$' | '!' | '-' | '0'..='9')) => {
                self.i += 1;
                word.parts.push(Part::Var {
                    name: c.to_string(),
                    quoted,
                });
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn read_backtick(&mut self) -> Result<String, String> {
        // self.i points at opening backtick
        self.i += 1;
        let mut out = String::new();
        let mut closed = false;
        while let Some(c) = self.peek() {
            self.i += 1;
            if c == '`' {
                closed = true;
                break;
            }
            if c == '\\' {
                if let Some(&next) = self.chars.get(self.i)
                    && matches!(next, '`' | '\\' | '$')
                {
                    out.push(next);
                    self.i += 1;
                    continue;
                }
                out.push('\\');
                continue;
            }
            out.push(c);
        }
        if !closed {
            return Err("unterminated backtick substitution".into());
        }
        Ok(out)
    }

    fn read_balanced(&mut self, _open: char, close: char) -> Result<String, String> {
        // self.i points at opening '('
        self.i += 1;
        let start = self.i;
        let mut depth = 1usize;
        let mut quote: Option<char> = None;
        while self.i < self.chars.len() {
            let c = self.chars[self.i];
            if let Some(q) = quote {
                if c == '\\' && q == '"' {
                    self.i += 2;
                    continue;
                }
                if c == q {
                    quote = None;
                }
                self.i += 1;
                continue;
            }
            match c {
                '\'' | '"' => quote = Some(c),
                '\\' => {
                    self.i += 1;
                }
                '(' => depth += 1,
                ')' if close == ')' => {
                    depth -= 1;
                    if depth == 0 {
                        let inner: String = self.chars[start..self.i].iter().collect();
                        self.i += 1;
                        return Ok(inner);
                    }
                }
                '`' => {
                    // Skip a backtick substitution so parentheses inside it do not count.
                    self.i += 1;
                    while let Some(ch) = self.peek() {
                        self.i += 1;
                        if ch == '\\' {
                            self.i += 1;
                        } else if ch == '`' {
                            break;
                        }
                    }
                    continue;
                }
                _ => {}
            }
            self.i += 1;
        }
        Err("unterminated parenthesis substitution".into())
    }
}

pub fn parse(input: &str) -> Program {
    let raw = input.trim();
    if raw.is_empty() {
        return Program::default();
    }
    let lexer = Lexer::new(input);
    let (tokens, lex_error) = lexer.tokenize();
    let mut parser = Parser { tokens, pos: 0 };
    let mut program = parser.parse_program(&[], &[]);
    if let Some(err) = lex_error {
        program.parse_error = Some(err);
    }
    if let Some(tok) = parser.peek() {
        let _ = tok;
        if program.parse_error.is_none() {
            program.parse_error = Some("unexpected trailing shell syntax".into());
        }
    }
    program
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn peek_word_text(&self) -> Option<String> {
        match self.tokens.get(self.pos) {
            Some(Token::Word(w)) => Some(w.literal_text().unwrap_or_else(|| w.plain())),
            _ => None,
        }
    }

    fn consume(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn is_stop_word(&self, stop_words: &[&str]) -> bool {
        if let Some(text) = self.peek_word_text() {
            stop_words.iter().any(|w| *w == text)
        } else {
            false
        }
    }

    fn is_stop_op(&self, stop_ops: &[&str]) -> bool {
        match self.tokens.get(self.pos) {
            Some(Token::Op(op)) => stop_ops.iter().any(|o| op == o),
            _ => false,
        }
    }

    fn parse_program(&mut self, stop_words: &[&str], stop_ops: &[&str]) -> Program {
        let mut program = Program::default();
        loop {
            self.consume_heredoc_tokens(&mut program);
            // Skip separators between commands.
            while let Some(tok) = self.peek() {
                match tok {
                    Token::Op(op) if op == "\n" || op == ";" => {
                        self.pos += 1;
                    }
                    Token::Op(op) if op == ")" || op == "}" => break,
                    _ => break,
                }
            }
            if self.pos >= self.tokens.len()
                || self.is_stop_word(stop_words)
                || self.is_stop_op(stop_ops)
            {
                break;
            }
            if matches!(self.peek(), Some(Token::Op(op)) if op == ")" || op == "}") {
                break;
            }
            // Leading reserved words that simply negate or time a command.
            if let Some(text) = self.peek_word_text()
                && (text == "!" || text == "time")
            {
                self.pos += 1;
                if text == "time"
                    && matches!(self.peek(), Some(Token::Word(w)) if w.literal_text().as_deref() == Some("-p"))
                {
                    self.pos += 1;
                }
                continue;
            }
            let command = match self.peek_word_text().as_deref() {
                Some("if") => self.parse_if(),
                Some("for") => self.parse_loop("for"),
                Some("while") => self.parse_loop("while"),
                Some("until") => self.parse_loop("until"),
                Some("case") => self.parse_case(),
                Some("{") => {
                    self.pos += 1;
                    let body = self.parse_program(&["}"], &[]);
                    if matches!(self.peek(), Some(Token::Word(w)) if w.literal_text().as_deref() == Some("}"))
                    {
                        self.pos += 1;
                    }
                    Command::Program {
                        bodies: vec![body],
                        subshell: false,
                        uncertain: true,
                    }
                }
                Some("function") => self.parse_function(true),
                Some(_) => {
                    if self.looks_like_function_def() {
                        self.parse_function(false)
                    } else if matches!(self.peek(), Some(Token::Op(op)) if op == "(") {
                        self.pos += 1;
                        let body = self.parse_program(&[], &[")"]);
                        if matches!(self.peek(), Some(Token::Op(op)) if op == ")") {
                            self.pos += 1;
                        }
                        Command::Program {
                            bodies: vec![body],
                            subshell: true,
                            uncertain: false,
                        }
                    } else {
                        match self.parse_simple() {
                            Some(c) => Command::Simple(c),
                            None => {
                                if program.parse_error.is_none() {
                                    program.parse_error = Some("expected shell command".into());
                                }
                                self.pos += 1;
                                continue;
                            }
                        }
                    }
                }
                None => {
                    if matches!(self.peek(), Some(Token::Op(op)) if op == "(") {
                        self.pos += 1;
                        let body = self.parse_program(&[], &[")"]);
                        if matches!(self.peek(), Some(Token::Op(op)) if op == ")") {
                            self.pos += 1;
                        }
                        Command::Program {
                            bodies: vec![body],
                            subshell: true,
                            uncertain: false,
                        }
                    } else if matches!(self.peek(), Some(Token::Op(op)) if op == ")" || op == "}") {
                        break;
                    } else {
                        self.pos += 1;
                        continue;
                    }
                }
            };
            let next = match self.peek() {
                Some(Token::Op(op)) => match op.as_str() {
                    "|" | "|&" => {
                        self.pos += 1;
                        if matches!(self.peek(), Some(Token::Op(n)) if n == "\n") {
                            self.pos += 1;
                        }
                        Connector::Pipe
                    }
                    "&&" => {
                        self.pos += 1;
                        Connector::And
                    }
                    "||" => {
                        self.pos += 1;
                        Connector::Or
                    }
                    ";" | ";;" | "\n" => {
                        self.pos += 1;
                        Connector::Seq
                    }
                    "&" => {
                        self.pos += 1;
                        Connector::Background
                    }
                    _ => Connector::Seq,
                },
                _ => Connector::Seq,
            };
            program.steps.push(Step { command, next });
            self.consume_heredoc_tokens(&mut program);
        }
        program
    }

    fn consume_heredoc_tokens(&mut self, program: &mut Program) {
        loop {
            match self.tokens.get(self.pos) {
                Some(Token::HereDocBody(body)) => {
                    let body = body.clone();
                    self.pos += 1;
                    attach_heredoc(&mut program.steps, body);
                }
                Some(Token::Op(op)) if op == "\n" => {
                    // A heredoc body may immediately follow the newline token.
                    if matches!(self.tokens.get(self.pos + 1), Some(Token::HereDocBody(_))) {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
    }

    fn looks_like_function_def(&self) -> bool {
        let Some(Token::Word(w)) = self.tokens.get(self.pos) else {
            return false;
        };
        let Some(name) = w.literal_text() else {
            return false;
        };
        if !is_identifier(&name) {
            return false;
        }
        matches!(self.tokens.get(self.pos + 1), Some(Token::Op(op)) if op == "(")
            && matches!(self.tokens.get(self.pos + 2), Some(Token::Op(op)) if op == ")")
    }

    fn parse_function(&mut self, keyword: bool) -> Command {
        if keyword {
            self.pos += 1;
        }
        let name = match self.consume() {
            Some(Token::Word(w)) => w.literal_text().unwrap_or_else(|| w.plain()),
            _ => "anonymous".into(),
        };
        if matches!(self.tokens.get(self.pos), Some(Token::Op(op)) if op == "(") {
            self.pos += 1;
        }
        if matches!(self.tokens.get(self.pos), Some(Token::Op(op)) if op == ")") {
            self.pos += 1;
        }
        let body = if self.peek_word_text().as_deref() == Some("{") {
            self.pos += 1;
            let body = self.parse_program(&["}"], &[]);
            if matches!(self.peek_word_text().as_deref(), Some("}")) {
                self.pos += 1;
            }
            body
        } else {
            Program::default()
        };
        Command::FunctionDef { name, body }
    }

    fn parse_if(&mut self) -> Command {
        self.pos += 1;
        let mut bodies = Vec::new();
        let cond = self.parse_program(&["then"], &[]);
        bodies.push(cond);
        if self.peek_word_text().as_deref() == Some("then") {
            self.pos += 1;
        }
        loop {
            let body = self.parse_program(&["elif", "else", "fi"], &[]);
            bodies.push(body);
            match self.peek_word_text().as_deref() {
                Some("elif") => {
                    self.pos += 1;
                    let cond = self.parse_program(&["then"], &[]);
                    bodies.push(cond);
                    if self.peek_word_text().as_deref() == Some("then") {
                        self.pos += 1;
                    }
                }
                Some("else") => {
                    self.pos += 1;
                    let body = self.parse_program(&["fi"], &[]);
                    bodies.push(body);
                    if self.peek_word_text().as_deref() == Some("fi") {
                        self.pos += 1;
                    }
                    break;
                }
                Some("fi") => {
                    self.pos += 1;
                    break;
                }
                _ => break,
            }
        }
        Command::Program {
            bodies,
            subshell: false,
            uncertain: true,
        }
    }

    fn parse_loop(&mut self, _kind: &str) -> Command {
        self.pos += 1;
        let mut bodies = Vec::new();
        if _kind == "for" {
            let _var = self.consume();
            let mut header_words = Vec::new();
            while let Some(tok) = self.peek() {
                match tok {
                    Token::Op(op) if op == ";" || op == "\n" => {
                        self.pos += 1;
                        break;
                    }
                    Token::Word(w) => {
                        if w.literal_text().as_deref() == Some("do") {
                            break;
                        }
                        header_words.push(w.clone());
                        self.pos += 1;
                    }
                    _ => {
                        self.pos += 1;
                        break;
                    }
                }
            }
            // A loop variable is not assigned statically; evaluating the body
            // with an unknown variable keeps destructive loops conservative.
            let _ = header_words;
        } else {
            let cond = self.parse_program(&["do"], &[]);
            bodies.push(cond);
        }
        if self.peek_word_text().as_deref() == Some("do")
            || matches!(self.peek(), Some(Token::Op(op)) if op == ";")
        {
            self.pos += 1;
        }
        let body = self.parse_program(&["done"], &[]);
        bodies.push(body);
        if self.peek_word_text().as_deref() == Some("done") {
            self.pos += 1;
        }
        Command::Program {
            bodies,
            subshell: false,
            uncertain: true,
        }
    }

    fn parse_case(&mut self) -> Command {
        self.pos += 1;
        let _expr = self.consume();
        // Skip until 'in' if present.
        while let Some(text) = self.peek_word_text() {
            if text == "in" {
                self.pos += 1;
                break;
            }
            self.pos += 1;
        }
        let mut bodies = Vec::new();
        while self.pos < self.tokens.len() {
            if self.peek_word_text().as_deref() == Some("esac") {
                self.pos += 1;
                break;
            }
            // Skip optional opening '(' and pattern tokens until ')'.
            if matches!(self.peek(), Some(Token::Op(op)) if op == "(") {
                self.pos += 1;
            }
            while self.pos < self.tokens.len() {
                match self.peek() {
                    Some(Token::Op(op)) if op == ")" => {
                        self.pos += 1;
                        break;
                    }
                    Some(Token::Op(op)) if op == ";;" => {
                        self.pos += 1;
                        break;
                    }
                    Some(Token::Word(w)) if w.literal_text().as_deref() == Some("esac") => break,
                    _ => {
                        self.pos += 1;
                    }
                }
            }
            if self.peek_word_text().as_deref() == Some("esac") {
                self.pos += 1;
                break;
            }
            let body = self.parse_program(&["esac"], &[";;"]);
            bodies.push(body);
            if matches!(self.peek(), Some(Token::Op(op)) if op == ";;") {
                self.pos += 1;
            }
        }
        Command::Program {
            bodies,
            subshell: false,
            uncertain: true,
        }
    }

    fn parse_simple(&mut self) -> Option<SimpleCommand> {
        let mut cmd = SimpleCommand::default();
        let mut saw_anything = false;
        while let Some(tok) = self.peek().cloned() {
            match tok {
                Token::HereDocBody(body) => {
                    self.pos += 1;
                    cmd.heredoc_body = Some(body);
                }
                Token::Op(op) => {
                    if matches!(
                        op.as_str(),
                        ";" | ";;" | "\n" | "|" | "|&" | "&&" | "||" | "&" | ")" | "}"
                    ) {
                        break;
                    }

                    if is_redirect_op(&op) {
                        self.pos += 1;
                        let target = match self.consume() {
                            Some(Token::Word(w)) => w,
                            Some(Token::HereDocBody(body)) => {
                                cmd.heredoc_body = Some(body);
                                continue;
                            }
                            _ => {
                                if is_heredoc_op(&op) {
                                    // Body is attached from the following HereDocBody token.
                                    Word::default()
                                } else {
                                    break;
                                }
                            }
                        };
                        let (r_op, _) = parse_redirect_op(&op, &target);
                        cmd.redirects.push(Redirect { op: r_op, target });
                        saw_anything = true;
                        continue;
                    }
                    // Unrecognized operator: stop this simple command.
                    break;
                }
                Token::Word(word) => {
                    if matches!(word.literal_text().as_deref(), Some("}") | Some(")"))
                        && self.pos > 0
                    {
                        break;
                    }
                    self.pos += 1;
                    saw_anything = true;
                    if cmd.words.is_empty()
                        && let Some((name, value)) = split_assignment(&word)
                    {
                        cmd.assignments.push(Assignment { name, value });
                        continue;
                    }
                    cmd.words.push(word);
                }
            }
        }
        if !saw_anything {
            return None;
        }
        Some(cmd)
    }
}

fn attach_heredoc(steps: &mut [Step], heredoc_body: String) {
    for step in steps.iter_mut().rev() {
        match &mut step.command {
            Command::Simple(simple) => {
                simple.heredoc_body = Some(heredoc_body);
                return;
            }
            Command::Program { bodies, .. } => {
                if let Some(body_prog) = bodies.last_mut() {
                    attach_heredoc(&mut body_prog.steps, heredoc_body);
                    return;
                }
            }
            Command::FunctionDef { body, .. } => {
                attach_heredoc(&mut body.steps, heredoc_body);
                return;
            }
        }
    }
}

fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn split_assignment(word: &Word) -> Option<(String, Word)> {
    // Reconstruct raw word and split at the first '=' if LHS is an identifier.
    let raw = &word.raw;
    let (name, value) = raw.split_once('=')?;
    if !is_identifier(name) {
        return None;
    }
    let value_word = parse_word_fragment(value);
    Some((name.to_string(), value_word))
}

pub fn parse_word_fragment(input: &str) -> Word {
    let lexer = Lexer::new(input);
    let mut lexer = lexer;
    lexer.lex_word().unwrap_or_else(|_| Word {
        parts: vec![Part::Lit(input.to_string())],
        raw: input.to_string(),
        has_unquoted_glob: false,
    })
}

fn is_heredoc_op(op: &str) -> bool {
    let stripped = op.trim_start_matches(|c: char| c.is_ascii_digit());
    stripped == "<<" || stripped == "<<-"
}

fn is_redirect_op(op: &str) -> bool {
    let stripped = op.trim_start_matches(|c: char| c.is_ascii_digit());
    matches!(
        stripped,
        ">" | ">>" | ">|" | "&>" | "&>>" | "<" | "<<" | "<<-" | "<<<" | "<>" | ">&" | "<&"
    )
}

fn parse_redirect_op(op: &str, target: &Word) -> (RedirectOp, bool) {
    let stripped = op.trim_start_matches(|c: char| c.is_ascii_digit());
    match stripped {
        ">" | ">|" | "&>" => (RedirectOp::Write, false),
        ">>" | "&>>" => (RedirectOp::Append, false),
        "<" => (RedirectOp::Read, false),
        "<<" | "<<-" => (RedirectOp::HereDoc, false),
        "<<<" => (RedirectOp::HereString, false),
        "<>" => (RedirectOp::Write, false),
        ">&" | "<&" => {
            let is_dup = target
                .literal_text()
                .is_some_and(|t| t.chars().all(|c| c.is_ascii_digit() || c == '-'));
            if is_dup {
                (RedirectOp::Dup, false)
            } else {
                (RedirectOp::Write, false)
            }
        }
        _ => (RedirectOp::Read, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quotes_and_substitutions() {
        let p = parse("r''m -rf \"$HOME/x\" $(echo /etc)");
        assert_eq!(p.steps.len(), 1);
        let Command::Simple(s) = &p.steps[0].command else {
            panic!("simple expected");
        };
        assert_eq!(s.words.len(), 4);
        assert_eq!(s.words[0].literal_text().as_deref(), Some("rm"));
        assert!(matches!(s.words[3].parts[0], Part::CmdSub { .. }));
    }

    #[test]
    fn parses_redirection_fd_and_heredoc() {
        let p = parse("cat <<EOF > /tmp/out\nhello\nEOF\n");
        assert_eq!(p.steps.len(), 1);
        let Command::Simple(s) = &p.steps[0].command else {
            panic!("simple expected");
        };
        assert_eq!(s.heredoc_body.as_deref(), Some("hello"));
        assert!(s.redirects.iter().any(|r| r.op == RedirectOp::Write));
    }

    #[test]
    fn parses_pipeline_and_chain() {
        let p = parse("cd /etc && rm hosts | cat; echo done");
        assert_eq!(p.steps.len(), 4);
        assert_eq!(p.steps[0].next, Connector::And);
        assert_eq!(p.steps[1].next, Connector::Pipe);
        assert_eq!(p.steps[2].next, Connector::Seq);
    }
}
