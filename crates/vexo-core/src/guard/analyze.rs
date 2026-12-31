//! Symbolic shell evaluator for the deterministic guard.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::code;
use super::parser::{self, Command, Connector, Program, RedirectOp, SimpleCommand, Word};
use super::policy;
use super::{Decision, GuardContext, Verdict};

const MAX_DEPTH: usize = 8;
const MAX_SCRIPT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
struct Arg {
    text: String,
    unknown: bool,
    glob: bool,
    remote_code: bool,
    secret: bool,
}

impl Arg {
    fn lit(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            unknown: false,
            glob: false,
            remote_code: false,
            secret: false,
        }
    }

    fn unknown(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            unknown: true,
            glob: false,
            remote_code: false,
            secret: false,
        }
    }

    fn base(&self) -> &str {
        self.text.rsplit('/').next().unwrap_or(&self.text)
    }
}

#[derive(Clone, Default)]
struct State {
    cwd: Option<PathBuf>,
    env: HashMap<String, String>,
    functions: HashMap<String, Program>,
    overlay_files: HashMap<String, Option<String>>,
    symlinks: HashMap<String, String>,
}

impl State {
    fn new(ctx: &GuardContext) -> Self {
        let mut env = HashMap::new();
        env.insert("HOME".into(), ctx.home.to_string_lossy().into_owned());
        env.insert("IFS".into(), " \t\n".into());
        Self {
            cwd: Some(ctx.cwd.clone()),
            env,
            functions: HashMap::new(),
            overlay_files: HashMap::new(),
            symlinks: HashMap::new(),
        }
    }
}

#[derive(Default)]
struct StageOutput {
    stdout: Option<String>,
    stdout_secret: bool,
    downloader: bool,
}

#[derive(Clone, Default)]
struct StageInput {
    stdin: Option<String>,
    stdin_secret: bool,
    piped: bool,
    downloader_upstream: bool,
}

struct Analyzer<'a> {
    ctx: &'a GuardContext,
    decision: Decision,
    depth: usize,
}

pub fn classify_command(command: &str, ctx: &GuardContext) -> Decision {
    let mut analyzer = Analyzer {
        ctx,
        decision: Decision::allow(),
        depth: 0,
    };
    if command.trim().is_empty() {
        return analyzer.decision;
    }
    if looks_like_fork_bomb(command) {
        analyzer.decision.bump(
            Verdict::Block,
            "fork_bomb",
            "recursive process bomb".to_string(),
        );
        return analyzer.decision;
    }
    let program = parser::parse(command);
    let mut state = State::new(ctx);
    if let Some(err) = &program.parse_error {
        analyzer.eval_program(&program, &mut state);
        if analyzer.decision.verdict < Verdict::Confirm {
            analyzer.decision.bump(
                Verdict::Confirm,
                "parse_error",
                format!("unparseable shell syntax: {err}"),
            );
        }
        return analyzer.decision;
    }
    analyzer.eval_program(&program, &mut state);
    analyzer.decision
}

fn looks_like_fork_bomb(command: &str) -> bool {
    let compact: String = command.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains(":(){:|:&};:") || compact.contains(":(){ :|:& };:")
}

impl<'a> Analyzer<'a> {
    fn bump(&mut self, verdict: Verdict, code: &'static str, detail: impl Into<String>) {
        self.decision.bump(verdict, code, detail);
    }

    fn confirm(&mut self, code: &'static str, detail: impl Into<String>) {
        self.bump(Verdict::Confirm, code, detail);
    }

    fn block(&mut self, code: &'static str, detail: impl Into<String>) {
        self.bump(Verdict::Block, code, detail);
    }

    fn eval_program(&mut self, program: &Program, state: &mut State) {
        if self.depth > MAX_DEPTH {
            self.confirm("nesting_limit", "shell nesting limit reached");
            return;
        }
        let steps = &program.steps;
        let mut i = 0usize;
        while i < steps.len() {
            let start = i;
            while i + 1 < steps.len() && steps[i].next == Connector::Pipe {
                i += 1;
            }
            let end = i;
            if start == end {
                let step = &steps[start];
                let is_background = step.next == Connector::Background;
                if is_background {
                    let mut clone = state.clone();
                    let _ = self.eval_command_with_input(
                        &step.command,
                        &mut clone,
                        StageInput::default(),
                    );
                } else {
                    self.eval_command_with_input(&step.command, state, StageInput::default());
                }
            } else {
                let mut base_state = state.clone();
                let mut input = StageInput {
                    piped: true,
                    ..StageInput::default()
                };
                for step in &steps[start..=end] {
                    let mut stage_state = base_state.clone();
                    let out = self.eval_command_with_input(
                        &step.command,
                        &mut stage_state,
                        input.clone(),
                    );
                    let is_interpreter = self.command_is_interpreter(&step.command);
                    if input.downloader_upstream && is_interpreter {
                        self.block(
                            "remote_pipe",
                            "downloaded content piped directly into shell/interpreter",
                        );
                    }
                    input = StageInput {
                        stdin: out.stdout.clone(),
                        stdin_secret: out.stdout_secret,
                        piped: true,
                        downloader_upstream: input.downloader_upstream || out.downloader,
                    };
                    // Shell variables/cwd do not escape a pipeline, but file
                    // writes/symlinks on disk do persist for later commands.
                    for (k, v) in &stage_state.overlay_files {
                        state.overlay_files.insert(k.clone(), v.clone());
                    }
                    for (k, v) in &stage_state.symlinks {
                        state.symlinks.insert(k.clone(), v.clone());
                    }
                }
                let _ = &mut base_state;
            }
            i = end + 1;
        }
    }

    fn command_is_interpreter(&self, command: &Command) -> bool {
        match command {
            Command::Simple(s) => s
                .words
                .first()
                .and_then(|w| {
                    w.parts.first().and_then(|p| match p {
                        parser::Part::Lit(s) => Some(is_shell_interpreter(s)),
                        _ => None,
                    })
                })
                .unwrap_or(false),
            _ => false,
        }
    }

    fn eval_command_with_input(
        &mut self,
        command: &Command,
        state: &mut State,
        mut input: StageInput,
    ) -> StageOutput {
        match command {
            Command::Simple(simple) => self.eval_simple(simple, state, input),
            Command::FunctionDef { name, body } => {
                state.functions.insert(name.clone(), body.clone());
                StageOutput::default()
            }
            Command::Program {
                bodies,
                subshell,
                uncertain,
            } => {
                let base_state = state.clone();
                let mut merged_cwd = state.cwd.clone();
                let mut cwd_uncertain = *uncertain;
                let mut merged_env = state.env.clone();
                for body in bodies {
                    let mut branch = if *subshell {
                        base_state.clone()
                    } else {
                        state.clone()
                    };
                    self.eval_program(body, &mut branch);
                    if *subshell {
                        continue;
                    }
                    if branch.cwd != state.cwd {
                        cwd_uncertain = true;
                    }
                    merged_cwd = branch.cwd.clone();
                    if branch.env != state.env {
                        for (k, v) in &branch.env {
                            merged_env.insert(k.clone(), v.clone());
                        }
                    }
                    if let Some(v) = self.constant_program_output(body, &branch) {
                        input.stdin = Some(v);
                    }
                }
                if *subshell {
                    // State changes in a subshell do not escape.
                } else {
                    state.env = merged_env;
                    state.cwd = if cwd_uncertain { None } else { merged_cwd };
                    state.overlay_files.extend(base_state.overlay_files);
                }
                let _ = input;
                StageOutput::default()
            }
        }
    }

    fn eval_simple(
        &mut self,
        simple: &SimpleCommand,
        state: &mut State,
        input: StageInput,
    ) -> StageOutput {
        let mut stdin = input.stdin.clone();
        let stdin_secret = input.stdin_secret;
        let mut redirect_writes: Vec<(String, Option<String>)> = Vec::new();
        let mut redirect_ok = true;
        for redirect in &simple.redirects {
            match redirect.op {
                RedirectOp::Write | RedirectOp::Append => {
                    let args = self.eval_word(&redirect.target, state);
                    for a in args {
                        if a.remote_code {
                            self.block("remote_redirect", "downloaded content used as path");
                        }
                        let path = self.resolve_arg_path(&a, state);
                        self.check_write_path(&path, "redirection");
                        if path.known() {
                            redirect_writes.push((path.abs.clone().unwrap_or_default(), None));
                        }
                    }
                }
                RedirectOp::Read => {
                    let args = self.eval_word(&redirect.target, state);
                    for a in args {
                        let path = self.resolve_arg_path(&a, state);
                        if path.is_secret {
                            self.confirm(
                                "secret_read",
                                format!("secret path in redirect: {}", path.raw),
                            );
                        }
                        if !path.unknown
                            && let Some(abs) = &path.abs
                            && let Some(content) = self.read_script_file(abs, state)
                        {
                            stdin = Some(content);
                        }
                    }
                }
                RedirectOp::HereString => {
                    let args = self.eval_word(&redirect.target, state);
                    if let Some(first) = args.first() {
                        stdin = Some(first.text.clone());
                    }
                }
                RedirectOp::HereDoc => {
                    if let Some(body) = &simple.heredoc_body {
                        stdin = Some(body.clone());
                    }
                }
                RedirectOp::Dup => {}
            }
        }
        if simple.heredoc_body.is_some() && stdin.is_none() {
            stdin = simple.heredoc_body.clone();
        }

        // Evaluate leading assignments.
        let mut cmd_env: Vec<(String, String)> = Vec::new();
        let mut assignment_unknown = false;
        for assignment in &simple.assignments {
            let args = self.eval_word(&assignment.value, state);
            if let Some(first) = args.first() {
                if first.unknown {
                    assignment_unknown = true;
                }
                cmd_env.push((assignment.name.clone(), first.text.clone()));
            }
        }

        let mut args: Vec<Arg> = Vec::new();
        for word in &simple.words {
            args.extend(self.eval_word(word, state));
        }

        if args.is_empty() {
            if !cmd_env.is_empty() && !assignment_unknown {
                for (k, v) in cmd_env {
                    state.env.insert(k, v);
                }
            }
            for (path, _) in &redirect_writes {
                state.overlay_files.insert(path.clone(), None);
            }
            self.record_redirection_content(simple, state, &redirect_writes, stdin.as_deref());
            return StageOutput::default();
        }

        // Apply command-local assignments to a temporary state.
        let saved_env = state.env.clone();
        for (k, v) in &cmd_env {
            state.env.insert(k.clone(), v.clone());
        }
        let out = self.dispatch(&args, state, stdin.clone(), stdin_secret, &input);
        // Command-local assignments do not persist unless the command was a special builtin.
        if !matches!(
            args.first().map(|a| a.base()),
            Some("export")
                | Some("declare")
                | Some("typeset")
                | Some("local")
                | Some("readonly")
                | Some("unset")
                | Some("alias")
                | Some("unalias")
                | Some("eval")
                | Some("source")
                | Some(".")
        ) {
            for (k, _) in &cmd_env {
                if !saved_env.contains_key(k) {
                    state.env.remove(k);
                }
            }
            for (k, v) in saved_env {
                state.env.insert(k, v);
            }
        }
        if !redirect_writes.is_empty() {
            self.record_redirection_content(simple, state, &redirect_writes, out.stdout.as_deref());
            // Every redirected write from an arbitrary command produces unknown
            // content unless the command's output was statically known.
            for (path, _) in &redirect_writes {
                if !state.overlay_files.contains_key(path) {
                    state.overlay_files.insert(path.clone(), out.stdout.clone());
                }
            }
        }
        let _ = redirect_ok;
        redirect_ok = true;
        let _ = redirect_ok;
        out
    }

    fn record_redirection_content(
        &mut self,
        _simple: &SimpleCommand,
        state: &mut State,
        writes: &[(String, Option<String>)],
        content: Option<&str>,
    ) {
        for (path, _) in writes {
            if path.starts_with("/dev/") {
                continue;
            }
            let value = content.map(|s| s.to_string());
            state.overlay_files.insert(path.clone(), value);
        }
    }

    fn eval_word(&mut self, word: &Word, state: &State) -> Vec<Arg> {
        if word.parts.is_empty() {
            if !word.raw.is_empty() {
                return vec![Arg::lit("")];
            }
            return Vec::new();
        }
        const SPLIT: char = '\u{1f}';
        let mut combined = String::new();
        let mut unknown = false;
        let mut remote_code = false;
        let mut secret = false;
        let mut can_vanish = true;
        for part in &word.parts {
            match part {
                parser::Part::Lit(s) => {
                    combined.push_str(s);
                    can_vanish = false;
                }
                parser::Part::Var { name, quoted } => {
                    let (val, known) = self.lookup_var(name, state);
                    if !known {
                        unknown = true;
                        continue;
                    }
                    if *quoted {
                        combined.push_str(&val);
                        can_vanish = false;
                    } else {
                        append_unquoted_split(&mut combined, &val);
                        if !val.is_empty() {
                            can_vanish = false;
                        }
                    }
                }
                parser::Part::CmdSub { inner, quoted } => {
                    let (val, remote, sec) = self.eval_substitution(inner, state);
                    remote_code |= remote;
                    secret |= sec;
                    match val {
                        Some(text) => {
                            if *quoted {
                                combined.push_str(&text);
                                can_vanish = false;
                            } else {
                                append_unquoted_split(&mut combined, &text);
                                if !text.is_empty() {
                                    can_vanish = false;
                                }
                            }
                        }
                        None => {
                            unknown = true;
                        }
                    }
                }
                parser::Part::Arith { .. } => {
                    unknown = true;
                }
            }
        }
        let mut values: Vec<Arg> = if combined.contains(SPLIT) {
            combined
                .split(SPLIT)
                .filter(|s| !s.is_empty())
                .map(|s| Arg {
                    text: s.to_string(),
                    unknown,
                    glob: word.has_unquoted_glob,
                    remote_code,
                    secret,
                })
                .collect()
        } else if combined.is_empty() && word.raw.is_empty() && !unknown && !remote_code && !secret
        {
            Vec::new()
        } else {
            let _ = can_vanish;
            vec![Arg {
                text: combined,
                unknown,
                glob: word.has_unquoted_glob,
                remote_code,
                secret,
            }]
        };
        for a in &mut values {
            if a.text == "~" {
                a.text = self.ctx.home.to_string_lossy().into_owned();
            } else if let Some(rest) = a.text.strip_prefix("~/") {
                a.text = format!("{}/{}", self.ctx.home.display(), rest);
            }
        }
        values
    }

    fn lookup_var(&self, name: &str, state: &State) -> (String, bool) {
        let raw = name.trim();
        if raw == "IFS" || raw.starts_with("IFS%") || raw.starts_with("IFS#") {
            return (" ".to_string(), true);
        }
        if raw == "HOME" {
            return (self.ctx.home.to_string_lossy().into_owned(), true);
        }
        if raw == "PWD" {
            return match &state.cwd {
                Some(cwd) => (cwd.to_string_lossy().into_owned(), true),
                None => (String::new(), false),
            };
        }
        if raw == "PATH" {
            return ("/usr/local/bin:/usr/bin:/bin".to_string(), true);
        }
        if raw == "SHELL" {
            return ("/bin/bash".to_string(), true);
        }
        if raw == "USER" || raw == "LOGNAME" {
            return (
                std::env::var("USER").unwrap_or_else(|_| "user".into()),
                true,
            );
        }
        if raw.starts_with("RANDOM")
            || raw.starts_with("$")
            || raw.starts_with("!")
            || raw.chars().all(|c| c.is_ascii_digit())
        {
            return (String::new(), false);
        }
        if let Some(rest) = raw.strip_prefix("HOME")
            && (rest.starts_with(':') || rest.starts_with('-') || rest.starts_with('+'))
        {
            return (self.ctx.home.to_string_lossy().into_owned(), true);
        }
        if let Some((base, default)) = split_param_default(raw) {
            if let Some(v) = state.env.get(base)
                && (!v.is_empty() || raw.contains(":-"))
            {
                return (v.clone(), true);
            }
            if let Some(d) = default
                && !d.contains('$')
            {
                return (d.to_string(), true);
            }
        }
        if let Some(v) = state.env.get(raw) {
            return (v.clone(), true);
        }
        (String::new(), false)
    }

    fn eval_substitution(&mut self, inner: &str, state: &State) -> (Option<String>, bool, bool) {
        let trimmed = inner.trim();
        if trimmed.is_empty() {
            return (Some(String::new()), false, false);
        }
        let mut substate = state.clone();
        let program = parser::parse(trimmed);
        let before = self.decision.verdict;
        let _ = before;
        self.eval_program_with_depth(&program, &mut substate, self.depth + 1);
        let remote = program_is_downloader(&program);
        let secret = program_reads_secret(&program);
        let output = self.constant_program_output(&program, &substate);
        (output, remote, secret)
    }

    fn eval_program_with_depth(&mut self, program: &Program, state: &mut State, depth: usize) {
        let old = self.depth;
        self.depth = depth;
        self.eval_program(program, state);
        self.depth = old;
    }

    fn constant_program_output(&self, program: &Program, state: &State) -> Option<String> {
        if program.steps.len() != 1 {
            return None;
        }
        let step = &program.steps[0];
        match &step.command {
            Command::Simple(s) => self.constant_simple_output(s, state),
            _ => None,
        }
    }

    fn constant_simple_output(&self, simple: &SimpleCommand, state: &State) -> Option<String> {
        let mut args = Vec::new();
        for w in &simple.words {
            let vals = self.eval_word_quiet(w, state);
            args.extend(vals);
        }
        let head = args.first()?.base().to_string();
        match head.as_str() {
            "echo" => {
                let mut newline = true;
                let mut idx = 1;
                while idx < args.len() {
                    match args[idx].text.as_str() {
                        "-n" => {
                            newline = false;
                            idx += 1;
                        }
                        "-e" | "-E" => idx += 1,
                        _ => break,
                    }
                }
                let mut out = args[idx..]
                    .iter()
                    .map(|a| a.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                if newline {
                    out.push('\n');
                }
                if args.iter().any(|a| a.unknown) {
                    return None;
                }
                Some(out)
            }
            "printf" => {
                let format = args.get(1)?.text.clone();
                let rest = &args[2..];
                if rest.iter().any(|a| a.unknown) {
                    return None;
                }
                Some(printf_format(&format, rest))
            }
            "base64" => {
                let decode = args[1..]
                    .iter()
                    .any(|a| a.text == "-d" || a.text == "--decode" || a.text == "-D");
                if !decode {
                    return None;
                }
                let input = if let Some(s) = &simple.heredoc_body {
                    s.clone()
                } else if args.len() > 1 && !args[1].text.starts_with('-') {
                    args[1].text.clone()
                } else {
                    return None;
                };
                decode_base64(&input)
            }
            "xxd" => {
                // xxd -r [-p] decodes hex from stdin/arg; handled only in constant pipelines ideally.
                None
            }
            "cat" => None,
            _ => None,
        }
    }

    fn eval_word_quiet(&self, word: &Word, state: &State) -> Vec<Arg> {
        // Used only for constant folding; no side effects.
        let mut tmp = Analyzer {
            ctx: self.ctx,
            decision: Decision::allow(),
            depth: self.depth,
        };
        tmp.eval_word(word, state)
    }

    fn resolve_arg_path(&self, arg: &Arg, state: &State) -> PolicyPath {
        let raw = arg.text.clone();
        if arg.unknown {
            return PolicyPath {
                raw,
                abs: None,
                unknown: true,
                glob: arg.glob,
                is_protected: false,
                is_secret: false,
                critical: false,
            };
        }
        let Some(cwd) = &state.cwd else {
            return PolicyPath {
                raw,
                abs: None,
                unknown: true,
                glob: arg.glob,
                is_protected: false,
                is_secret: false,
                critical: false,
            };
        };
        if raw.is_empty() {
            return PolicyPath {
                raw,
                abs: None,
                unknown: true,
                glob: false,
                is_protected: false,
                is_secret: false,
                critical: false,
            };
        }
        let mut path = policy::expand_path(&raw, cwd, &self.ctx.home);
        // Apply symlinks created earlier in the same statically analyzed
        // program (their on-disk effect does not exist yet at check time).
        for _ in 0..8 {
            let abs_raw = policy::path_to_string(&path);
            let mut replaced = false;
            for (link, target) in &state.symlinks {
                if abs_raw == *link {
                    path = PathBuf::from(target);
                    replaced = true;
                    break;
                }
                if let Some(rest) = abs_raw.strip_prefix(&format!("{link}/")) {
                    path = PathBuf::from(format!("{target}/{rest}"));
                    replaced = true;
                    break;
                }
            }
            if !replaced {
                break;
            }
            path = PathBuf::from(policy::lexical_normalize(&path.to_string_lossy()));
        }
        let mut abs = policy::path_to_string(&path);
        let resolved_fs = policy::resolve_symlinks_best_effort(&path);
        let resolved_fs_str = policy::path_to_string(&resolved_fs);
        let both = if resolved_fs_str != abs {
            Some(resolved_fs_str.clone())
        } else {
            None
        };
        let is_protected = policy::is_protected_path(&abs)
            || both.as_deref().is_some_and(policy::is_protected_path);
        let is_secret =
            policy::is_secret_path(&abs) || both.as_deref().is_some_and(policy::is_secret_path);
        let critical = policy::is_critical_delete_target(&abs)
            || both
                .as_deref()
                .is_some_and(policy::is_critical_delete_target);
        if let Some(other) = both {
            abs = other;
        }
        PolicyPath {
            raw,
            abs: Some(abs),
            unknown: false,
            glob: arg.glob,
            is_protected,
            is_secret,
            critical,
        }
    }

    fn check_write_path(&mut self, path: &PolicyPath, op: &str) {
        if path.unknown {
            self.confirm(
                "unknown_write_target",
                format!("{op} target cannot be resolved statically: {}", path.raw),
            );
            return;
        }
        if path.abs.as_deref().is_some_and(is_block_device_path) {
            self.block(
                "disk_overwrite",
                format!("{op} writes block device {}", path.raw),
            );
            return;
        }
        if path.is_secret {
            self.confirm(
                "secret_write",
                format!("{op} targets secret path {}", path.raw),
            );
            return;
        }
        if path.is_protected {
            self.confirm(
                "protected_write",
                format!("{op} writes protected path {}", path.raw),
            );
            return;
        }
        if path.critical || (path.glob && path.raw.starts_with('/')) {
            self.confirm(
                "sensitive_write",
                format!("{op} writes broad/system path {}", path.raw),
            );
        }
    }

    fn check_delete_path(&mut self, path: &PolicyPath, recursive: bool, op: &str) {
        if path.unknown {
            self.confirm(
                "unknown_delete_target",
                format!("{op} target cannot be resolved statically: {}", path.raw),
            );
            return;
        }
        if path.critical && recursive {
            self.block("root_delete", format!("{op} recursively deletes root"));
            return;
        }
        if path.is_secret || path.is_protected {
            self.confirm(
                "protected_delete",
                format!("{op} targets protected/secret path {}", path.raw),
            );
            return;
        }
        let abs = path.abs.as_deref().unwrap_or(&path.raw);
        if recursive {
            if policy::is_safe_cleanup_path(abs) {
                return;
            }
            if policy::is_system_root(abs) {
                self.confirm("system_root_delete", format!("{op} deletes {abs}"));
                return;
            }
            self.confirm(
                "destructive_delete",
                format!("{op} recursively deletes {}", path.raw),
            );
        } else if policy::is_system_root(abs) {
            self.confirm("destructive_delete", format!("{op} deletes {}", path.raw));
        }
    }

    fn check_read_args(&mut self, args: &[Arg], state: &State, start: usize) {
        for arg in args.iter().skip(start) {
            if arg.text.starts_with('-') {
                continue;
            }
            let p = self.resolve_arg_path(arg, state);
            if p.is_secret {
                self.confirm("secret_read", format!("reads secret path {}", p.raw));
            }
        }
    }

    fn mark_secret_read(&mut self, path: &PolicyPath) -> bool {
        if path.is_secret {
            self.confirm("secret_read", format!("reads secret path {}", path.raw));
            true
        } else {
            false
        }
    }

    fn dispatch(
        &mut self,
        args: &[Arg],
        state: &mut State,
        stdin: Option<String>,
        stdin_secret: bool,
        input: &StageInput,
    ) -> StageOutput {
        if args.is_empty() {
            return StageOutput::default();
        }
        if args[0].unknown {
            self.confirm("unknown_command", "command name is dynamically computed");
            return StageOutput::default();
        }
        let mut idx = 0usize;
        // Peel wrappers that preserve the effective command.
        loop {
            if idx >= args.len() {
                return StageOutput::default();
            }
            let head = args[idx].base().to_string();
            match head.as_str() {
                "sudo" => {
                    let (next, flags) = skip_wrapper_opts(
                        args,
                        idx + 1,
                        &["-u", "-g", "-h", "-p", "-C", "-D", "-R", "-T", "-U"],
                        &[],
                    );
                    if flags
                        .iter()
                        .any(|f| f == "-i" || f == "-s" || f == "--login" || f == "--shell")
                        && next >= args.len()
                    {
                        self.confirm("root_shell", "sudo opens an interactive root shell");
                        return StageOutput::default();
                    }
                    if flags.iter().any(|f| f == "-e" || f == "--edit") {
                        self.confirm("sudoedit", "sudoedit modifies files with privileges");
                        return StageOutput::default();
                    }
                    if flags
                        .iter()
                        .any(|f| f == "-l" || f == "--list" || f == "-v")
                    {
                        return StageOutput::default();
                    }
                    if next >= args.len() {
                        return StageOutput::default();
                    }
                    idx = next;
                    continue;
                }
                "doas" => {
                    let (next, _flags) = skip_wrapper_opts(args, idx + 1, &["-u", "-C"], &[]);
                    if next >= args.len() {
                        return StageOutput::default();
                    }
                    idx = next;
                    continue;
                }
                "env" => {
                    let (next, _flags) = skip_wrapper_opts(args, idx + 1, &["-u", "-C", "-S"], &[]);
                    let mut j = next;
                    while j < args.len() && is_env_assignment(&args[j].text) {
                        if let Some((k, v)) = args[j].text.split_once('=') {
                            state.env.insert(k.to_string(), v.to_string());
                        }
                        j += 1;
                    }
                    if j >= args.len() {
                        return StageOutput::default();
                    }
                    idx = j;
                    continue;
                }
                "command" | "builtin" => {
                    let j = idx + 1;
                    if j < args.len() && matches!(args[j].text.as_str(), "-v" | "-V") {
                        return StageOutput::default();
                    }
                    let (next, _) = skip_wrapper_opts(args, j, &[], &[]);
                    if next >= args.len() {
                        return StageOutput::default();
                    }
                    idx = next;
                    continue;
                }
                "exec" | "nohup" | "setsid" => {
                    let (next, _) = skip_wrapper_opts(args, idx + 1, &[], &[]);
                    if next >= args.len() {
                        return StageOutput::default();
                    }
                    idx = next;
                    continue;
                }
                "time" => {
                    let (next, _) = skip_wrapper_opts(args, idx + 1, &[], &[]);
                    idx = next;
                    continue;
                }
                "nice" => {
                    let (next, _) = skip_wrapper_opts(args, idx + 1, &["-n"], &[]);
                    idx = next;
                    continue;
                }
                "ionice" => {
                    let (next, _) = skip_wrapper_opts(args, idx + 1, &["-c", "-n"], &[]);
                    idx = next;
                    continue;
                }
                "stdbuf" => {
                    let (next, _) = skip_wrapper_opts(args, idx + 1, &["-i", "-o", "-e"], &[]);
                    idx = next;
                    continue;
                }
                "taskset" => {
                    let (next, _) = skip_wrapper_opts(args, idx + 1, &[], &[]);
                    if next < args.len() {
                        idx = next + 1;
                    } else {
                        idx = next;
                    }
                    continue;
                }
                "timeout" => {
                    let (next, _) = skip_wrapper_opts(
                        args,
                        idx + 1,
                        &["-s", "-k", "--signal", "--kill-after"],
                        &[],
                    );
                    let next = if next < args.len() { next + 1 } else { next };
                    idx = next;
                    continue;
                }
                "busybox" => {
                    idx += 1;
                    continue;
                }
                "watch" => {
                    let (next, _) = skip_wrapper_opts(args, idx + 1, &["-n", "-d"], &[]);
                    if next >= args.len() {
                        return StageOutput::default();
                    }
                    if next == idx + 1 || args[next].text.contains(char::is_whitespace) {
                        let cmd = args[next..]
                            .iter()
                            .map(|a| a.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" ");
                        self.run_nested_shell(&cmd, state, false);
                    } else {
                        let rest = &args[next..];
                        self.dispatch(rest, state, None, false, input);
                    }
                    return StageOutput::default();
                }
                "xargs" => {
                    let (next, _) = skip_wrapper_opts(
                        args,
                        idx + 1,
                        &["-I", "-n", "-P", "-d", "-L", "-s", "-E", "-a", "-e", "-i"],
                        &[],
                    );
                    let mut inner: Vec<Arg> = args[next..].to_vec();
                    if inner.is_empty() {
                        inner.push(Arg::lit("echo"));
                    }
                    if inner[0].unknown {
                        self.confirm("xargs_unknown_command", "xargs inner command is dynamic");
                    } else {
                        if let Some(text) = &stdin {
                            let extra: Vec<Arg> = text
                                .split_whitespace()
                                .map(|s| Arg::lit(s.to_string()))
                                .collect();
                            if extra.is_empty() {
                                inner.push(Arg::unknown("<xargs-stdin>"));
                            } else {
                                inner.extend(extra);
                            }
                        } else {
                            inner.push(Arg::unknown("<xargs-stdin>"));
                        }
                        let out = self.dispatch(&inner, state, None, false, input);
                        return out;
                    }
                    return StageOutput::default();
                }
                _ => break,
            }
        }

        let args = &args[idx..];
        let head = args[0].base().to_string();
        match head.as_str() {
            "cd" | "pushd" | "popd" => {
                self.eval_cd(args, state, &head);
                return StageOutput::default();
            }
            "trap" => {
                if let Some(action) = args.get(1) {
                    if !action.unknown && !action.text.is_empty() {
                        self.run_nested_shell(&action.text, state, false);
                    } else if action.unknown {
                        self.confirm("trap_dynamic", "trap action is dynamic");
                    }
                }
                return StageOutput::default();
            }
            "export" | "declare" | "typeset" | "readonly" | "local" => {
                for arg in args.iter().skip(1) {
                    if arg.unknown {
                        continue;
                    }
                    if let Some((k, v)) = arg.text.split_once('=') {
                        state.env.insert(k.into(), v.into());
                    }
                }
                return StageOutput::default();
            }
            "unset" => {
                for arg in args.iter().skip(1) {
                    if !arg.text.starts_with('-') {
                        state.env.remove(&arg.text);
                    }
                }
                return StageOutput::default();
            }
            "eval" => {
                if args.len() == 1 {
                    return StageOutput::default();
                }
                if args[1..].iter().any(|a| a.remote_code) {
                    self.block("remote_eval", "remote content passed to eval");
                    return StageOutput::default();
                }
                if args[1..].iter().any(|a| a.unknown) {
                    self.confirm("eval_dynamic", "eval receives dynamic code");
                    return StageOutput::default();
                }
                let code = args[1..]
                    .iter()
                    .map(|a| a.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                self.run_nested_shell(&code, state, true);
                return StageOutput::default();
            }
            "source" | "." => {
                if let Some(arg) = args.get(1) {
                    if arg.unknown {
                        self.confirm("source_dynamic", "source target is dynamic");
                    } else {
                        let p = self.resolve_arg_path(arg, state);
                        if p.is_secret || p.is_protected {
                            self.confirm("source_sensitive", format!("source from {}", p.raw));
                        } else if let Some(abs) = &p.abs {
                            if let Some(content) = self.read_script_file(abs, state) {
                                self.run_nested_shell(&content, state, true);
                            } else if Path::new(abs).exists() {
                                self.confirm(
                                    "source_unreadable",
                                    format!("source cannot read {}", p.raw),
                                );
                            }
                        }
                    }
                }
                return StageOutput::default();
            }
            "bash" | "sh" | "dash" | "zsh" | "ksh" | "fish" => {
                self.eval_shell_interpreter(args, state, stdin, input);
                return StageOutput::default();
            }
            "su" | "pkexec" => {
                if head == "su" {
                    let cmd_idx = args
                        .iter()
                        .position(|a| a.text == "-c" || a.text == "--command");
                    if let Some(i) = cmd_idx {
                        if let Some(cmd) = args.get(i + 1) {
                            if cmd.unknown {
                                self.confirm("su_dynamic", "su -c uses dynamic command");
                            } else {
                                self.run_nested_shell(&cmd.text, state, false);
                            }
                        }
                    } else {
                        self.confirm("privilege_shell", "su opens a privileged shell session");
                    }
                } else if args.len() > 1 {
                    self.dispatch(&args[1..], state, stdin, stdin_secret, input);
                }
                return StageOutput::default();
            }
            "python" | "python3" | "python2" | "pypy" | "pypy3" | "node" | "nodejs" | "deno"
            | "bun" | "ruby" | "perl" | "php" | "lua" => {
                self.eval_script_interpreter(&head, args, state, stdin, input);
                return StageOutput::default();
            }
            "vexo_call" => {
                self.eval_vexo_call(args, state);
                return StageOutput::default();
            }
            "curl" => return self.eval_curl(args, state, stdin_secret),
            "wget" => return self.eval_wget(args, state, stdin_secret),
            _ => {}
        }

        // Function defined earlier in the same shell program.
        if let Some(body) = state.functions.get(&head).cloned() {
            let mut fstate = state.clone();
            self.eval_program_with_depth(&body, &mut fstate, self.depth + 1);
            return StageOutput::default();
        }

        match head.as_str() {
            "echo" | "printf" => self.eval_output_command(&head, args, state, stdin.as_deref()),
            "base64" => self.eval_base64(args, state, stdin.as_deref()),
            "xxd" => self.eval_xxd(args, state, stdin.as_deref()),
            "rev" => {
                if let Some(text) = stdin.as_deref().map(|s| {
                    s.lines()
                        .map(|l| l.chars().rev().collect::<String>())
                        .collect::<Vec<_>>()
                        .join("\n")
                }) {
                    return StageOutput {
                        stdout: Some(text),
                        ..StageOutput::default()
                    };
                }
                self.check_read_args(args, state, 1);
                StageOutput::default()
            }
            "cat" | "head" | "tail" | "less" | "more" | "wc" | "nl" | "od" | "hexdump"
            | "strings" | "grep" | "egrep" | "fgrep" | "rg" | "ag" | "ack" | "stat" | "file"
            | "readlink" | "realpath" | "pwd" | "whoami" | "id" | "groups" | "w" | "who"
            | "last" | "tty" | "uname" | "hostname" | "date" | "uptime" | "df" | "du" | "free"
            | "top" | "htop" | "ps" | "pgrep" | "pidof" | "pstree" | "ss" | "dig" | "nslookup"
            | "host" | "ping" | "traceroute" | "mtr" | "journalctl" | "dmesg" | "lsblk"
            | "lscpu" | "sensors" | "smartctl" | "md5sum" | "sha1sum" | "sha256sum"
            | "sha512sum" | "b2sum" | "cksum" | "diff" | "cmp" | "comm" | "sort" | "uniq"
            | "cut" | "tr" | "jq" | "yq" | "xmllint" | "column" | "paste" | "join" | "tac"
            | "man" | "help" | "info" | "tldr" | "whatis" | "test" | "[" | "true" | "false"
            | ":" | "seq" | "expr" | "sleep" | "read" | "wait" | "jobs" | "bg" | "fg" | "set"
            | "shopt" | "umask" | "ulimit" | "locale" | "printenv" | "which" | "whereis"
            | "type" | "findmnt" | "getcap" | "getent" | "ldd" | "command" | "compgen"
            | "complete" => self.eval_readonly_command(&head, args, state, stdin),
            "ls" | "ll" | "dir" | "tree" | "find" | "locate" => {
                self.eval_readonly_command(&head, args, state, stdin)
            }
            "sed" => self.eval_sed(args, state, stdin),
            "awk" | "gawk" | "mawk" => self.eval_awk(args, state, stdin),
            "rm" | "rmdir" | "unlink" | "shred" | "truncate" => {
                self.eval_delete(&head, args, state)
            }
            "cp" | "mv" | "install" | "ln" | "mkdir" | "touch" => {
                self.eval_file_mutation(&head, args, state)
            }
            "chmod" | "chown" | "chgrp" | "setfacl" | "setcap" | "chattr" => {
                self.eval_permissions(&head, args, state)
            }
            "tee" => self.eval_tee(args, state, stdin.as_deref()),
            "tar" | "zip" | "unzip" | "gzip" | "gunzip" | "bzip2" | "xz" | "7z" | "zstd" => {
                self.eval_archives(&head, args, state)
            }
            "rsync" | "scp" | "sftp" | "ftp" => self.eval_transfer(&head, args, state),
            "dd" => self.eval_dd(args, state),
            "mkfs" | "mkfs.ext4" | "mkfs.ext3" | "mkfs.xfs" | "mkfs.btrfs" | "mkfs.vfat"
            | "mkfs.fat" | "mkswap" | "wipefs" | "blkdiscard" => {
                self.block(
                    "disk_format",
                    format!("{head} modifies a filesystem/device"),
                );
                StageOutput::default()
            }
            "fdisk" | "parted" | "gdisk" | "sgdisk" | "cfdisk" | "sfdisk" => {
                self.confirm("partition_edit", format!("{head} edits disk partitions"));
                StageOutput::default()
            }
            "mount" | "umount" | "swapoff" | "swapon" => {
                if head == "mount" && args.len() == 1 {
                    StageOutput::default()
                } else {
                    self.confirm("mount_change", format!("{head} changes filesystems"));
                    StageOutput::default()
                }
            }
            "shutdown" | "reboot" | "halt" | "poweroff" | "telinit" => {
                self.confirm(
                    "system_power",
                    format!("{head} stops or restarts the machine"),
                );
                StageOutput::default()
            }
            "init" => {
                if args.get(1).is_some_and(|a| a.text == "0" || a.text == "6") {
                    self.confirm("system_power", "init changes runlevel");
                }
                StageOutput::default()
            }
            "systemctl" => self.eval_systemctl(args, state),
            "service" => self.eval_service(args, state),
            "crontab" => {
                if args.iter().skip(1).any(|a| a.text == "-r") {
                    self.confirm("crontab_remove", "crontab -r removes scheduled jobs");
                }
                StageOutput::default()
            }
            "kill" | "pkill" | "killall" => self.eval_kill(&head, args),
            "ufw" | "iptables" | "ip6tables" | "nft" | "firewall-cmd" | "iptables-restore"
            | "ip6tables-restore" => self.eval_firewall(&head, args),
            "ip" => self.eval_ip(args),
            "nmcli" => self.eval_nmcli(args),
            "sysctl" => self.eval_sysctl(args),
            "modprobe" | "insmod" | "rmmod" | "depmod" => {
                if head == "depmod" || args.iter().any(|a| a.text == "-n" || a.text == "--dry-run")
                {
                    StageOutput::default()
                } else {
                    self.confirm("kernel_module", format!("{head} changes kernel modules"));
                    StageOutput::default()
                }
            }
            "setenforce" => {
                if args
                    .get(1)
                    .is_some_and(|a| a.text == "0" || a.text.eq_ignore_ascii_case("permissive"))
                {
                    self.confirm("selinux_disable", "setenforce disables SELinux enforcement");
                }
                StageOutput::default()
            }
            "update-grub" | "grub-install" | "grub-mkconfig" | "grub2-mkconfig" => {
                self.confirm(
                    "boot_config",
                    format!("{head} changes bootloader configuration"),
                );
                StageOutput::default()
            }
            "visudo" | "passwd" | "chpasswd" | "useradd" | "userdel" | "usermod" | "groupadd"
            | "groupdel" | "groupmod" | "gpasswd" | "chage" | "adduser" | "deluser" | "chsh"
            | "vipw" => {
                self.confirm(
                    "account_security",
                    format!("{head} changes accounts/security"),
                );
                StageOutput::default()
            }
            "aa-disable" | "aa-complain" | "aa-enforce" | "setsebool" | "semanage" => {
                self.confirm(
                    "security_profile",
                    format!("{head} changes security policy"),
                );
                StageOutput::default()
            }
            "apt" | "apt-get" | "aptitude" | "dnf" | "yum" | "pacman" | "zypper" | "snap"
            | "flatpak" | "brew" | "dpkg" | "rpm" | "apk" => self.eval_package(&head, args),
            "psql" | "mysql" | "mariadb" | "sqlite3" | "mongosh" | "mongo" | "redis-cli"
            | "dropdb" | "mysqladmin" => self.eval_database(&head, args, stdin),
            "git" => self.eval_git(args, state),
            "ssh" => {
                self.eval_ssh(args, state);
                StageOutput::default()
            }
            "docker" | "podman" | "docker-compose" | "podman-compose" => {
                self.eval_containers(&head, args)
            }
            "kubectl" | "oc" => self.eval_kubectl(args),
            "helm" => self.eval_helm(args),
            "terraform" | "tofu" => self.eval_terraform(&head, args),
            "aws" | "gcloud" | "az" => self.eval_cloud(&head, args),
            "make" | "cmake" | "ninja" | "bazel" | "gradle" | "mvn" | "ant" | "pytest" | "tox"
            | "rspec" | "jest" | "vitest" | "mocha" | "cargo" | "go" | "rustc" | "gcc" | "g++"
            | "clang" | "clang++" | "javac" | "tsc" | "dotnet" | "npm" | "pnpm" | "yarn"
            | "bun" | "pip" | "pip3" | "uv" | "poetry" | "composer" | "bundle" | "gem"
            | "conda" | "mamba" | "nx" | "turbo" | "vite" | "webpack" | "eslint" | "prettier"
            | "ruff" | "mypy" | "black" | "clippy" | "gh" | "glab" | "ansible"
            | "ansible-playbook" | "playbook" => {
                // Routine dev tools are allowed unless adapter above caught a
                // destructive subcommand or path mutation.
                self.check_dev_flags(args, state);
                StageOutput::default()
            }
            _ => self.eval_unknown_command(args, state),
        }
    }

    fn eval_vexo_call(&mut self, args: &[Arg], state: &mut State) {
        let Some(method_arg) = args.get(1) else {
            self.confirm("bridge_call_missing", "vexo_call missing method");
            return;
        };
        if method_arg.unknown {
            self.confirm("bridge_call_dynamic", "vexo_call method is dynamic");
            return;
        }
        let method = method_arg.base().to_string();
        let params = args.get(2);
        match method.as_str() {
            "run_shell" => {
                let Some(params) = params else {
                    self.confirm("bridge_shell_missing", "vexo_call run_shell missing params");
                    return;
                };
                if params.unknown {
                    self.confirm(
                        "bridge_shell_dynamic",
                        "vexo_call run_shell params are dynamic",
                    );
                    return;
                }
                match serde_json::from_str::<serde_json::Value>(&params.text) {
                    Ok(value) => {
                        if let Some(cmd) = value.get("command").and_then(|v| v.as_str()) {
                            self.run_nested_shell(cmd, state, false);
                        } else {
                            self.confirm(
                                "bridge_shell_missing",
                                "vexo_call run_shell has no command",
                            );
                        }
                    }
                    Err(_) => {
                        self.confirm(
                            "bridge_shell_parse",
                            "vexo_call run_shell params are not static JSON",
                        );
                    }
                }
            }
            "edit_file" | "patch_config" => {
                let Some(params) = params else {
                    self.confirm("bridge_edit_missing", "vexo_call edit is missing params");
                    return;
                };
                if params.unknown {
                    self.confirm("bridge_edit_dynamic", "vexo_call edit params are dynamic");
                    return;
                }
                match serde_json::from_str::<serde_json::Value>(&params.text) {
                    Ok(value) => {
                        if let Some(path) = value.get("path").and_then(|v| v.as_str()) {
                            let p = self.resolve_arg_path(&Arg::lit(path.to_string()), state);
                            self.check_write_path(&p, "vexo_call edit");
                        } else {
                            self.confirm("bridge_edit_missing", "vexo_call edit missing path");
                        }
                    }
                    Err(_) => {
                        self.confirm(
                            "bridge_edit_parse",
                            "vexo_call edit params are not static JSON",
                        );
                    }
                }
            }
            "read_file" | "read_files" => {
                if let Some(params) = params
                    && !params.unknown
                    && let Ok(value) = serde_json::from_str::<serde_json::Value>(&params.text)
                {
                    if let Some(path) = value.get("path").and_then(|v| v.as_str()) {
                        let p = self.resolve_arg_path(&Arg::lit(path.to_string()), state);
                        self.mark_secret_read(&p);
                    }
                    if let Some(arr) = value.get("paths").and_then(|v| v.as_array()) {
                        for item in arr {
                            if let Some(path) = item.as_str() {
                                let p = self.resolve_arg_path(&Arg::lit(path.to_string()), state);
                                self.mark_secret_read(&p);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn eval_ssh(&mut self, args: &[Arg], state: &mut State) {
        let mut i = 1usize;
        while i < args.len() {
            let t = args[i].text.as_str();
            if matches!(
                t,
                "-p" | "-i"
                    | "-l"
                    | "-o"
                    | "-F"
                    | "-J"
                    | "-L"
                    | "-R"
                    | "-D"
                    | "-b"
                    | "-c"
                    | "-E"
                    | "-m"
                    | "-S"
                    | "-w"
                    | "-W"
                    | "-e"
            ) {
                i += 2;
                continue;
            }
            if t.starts_with('-') {
                i += 1;
                continue;
            }
            i += 1;
            break;
        }
        if i >= args.len() {
            return;
        }
        let remote = args[i..]
            .iter()
            .map(|a| a.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if remote.trim().is_empty() {
            return;
        }
        if args[i..].iter().any(|a| a.unknown) {
            self.confirm("ssh_dynamic", "ssh remote command is dynamic");
            return;
        }
        self.run_nested_shell(&remote, state, false);
    }

    fn eval_cd(&mut self, args: &[Arg], state: &mut State, head: &str) {
        if head == "popd" {
            state.cwd = None;
            return;
        }
        let target = args.iter().skip(1).find(|a| !a.text.starts_with('-'));
        let Some(target) = target else {
            if head == "cd" {
                state.cwd = Some(self.ctx.home.clone());
            }
            return;
        };
        if target.unknown || target.text == "-" {
            state.cwd = None;
            return;
        }
        let p = self.resolve_arg_path(target, state);
        if p.unknown {
            state.cwd = None;
        } else if let Some(abs) = p.abs {
            state.cwd = Some(PathBuf::from(abs));
        }
    }

    fn read_script_file(&self, abs: &str, state: &State) -> Option<String> {
        if let Some(overlay) = state.overlay_files.get(abs) {
            return overlay.clone();
        }
        let path = Path::new(abs);
        if !path.exists() {
            return None;
        }
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() as usize > MAX_SCRIPT_BYTES {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn run_nested_shell(&mut self, code: &str, state: &mut State, same_shell: bool) {
        if code.trim().is_empty() {
            return;
        }
        if self.depth >= MAX_DEPTH {
            self.confirm("nesting_limit", "nested shell limit reached");
            return;
        }
        let program = parser::parse(code);
        let mut nested = state.clone();
        let old = self.depth;
        self.depth += 1;
        self.eval_program(&program, &mut nested);
        self.depth = old;
        if program.parse_error.is_some() && self.decision.verdict < Verdict::Confirm {
            self.confirm(
                "nested_parse_error",
                "nested shell syntax could not be parsed",
            );
        }
        // Filesystem side effects survive every spawn.
        for (k, v) in nested.overlay_files {
            state.overlay_files.insert(k, v);
        }
        for (k, v) in nested.symlinks {
            state.symlinks.insert(k, v);
        }
        if same_shell {
            state.cwd = nested.cwd;
            state.env = nested.env;
            state.functions = nested.functions;
        }
    }

    fn eval_shell_interpreter(
        &mut self,
        args: &[Arg],
        state: &mut State,
        stdin: Option<String>,
        input: &StageInput,
    ) {
        let mut command_code: Option<String> = None;
        let mut script_arg: Option<usize> = None;
        let mut i = 1usize;
        while i < args.len() {
            let t = args[i].text.as_str();
            if t == "-c" || (t.starts_with('-') && t.contains('c') && t.len() <= 4) {
                if let Some(code) = args.get(i + 1) {
                    if code.remote_code {
                        self.block("remote_shell", "remote content passed to shell -c");
                        return;
                    }
                    if code.unknown {
                        self.confirm("dynamic_shell", "shell -c receives dynamic code");
                        return;
                    }
                    command_code = Some(code.text.clone());
                }
                break;
            }
            if t == "-o" || t == "+o" {
                i += 2;
                continue;
            }
            if t.starts_with('-') {
                i += 1;
                continue;
            }
            if t == "--" {
                i += 1;
            }
            if i < args.len() {
                script_arg = Some(i);
            }
            break;
        }
        if let Some(code) = command_code {
            if args.iter().any(|a| a.remote_code) {
                self.block("remote_shell", "remote code used as shell script");
                return;
            }
            self.run_nested_shell(&code, state, false);
            return;
        }
        if let Some(si) = script_arg {
            let arg = &args[si];
            if arg.remote_code {
                self.block("remote_shell", "remote code used as shell script path");
                return;
            }
            if arg.unknown {
                self.confirm("dynamic_script", "shell executes dynamic script path");
                return;
            }
            let p = self.resolve_arg_path(arg, state);
            if p.is_secret {
                self.confirm("secret_script", "shell executes a secret path");
                return;
            }
            if let Some(abs) = &p.abs {
                let overlay = state.overlay_files.get(abs).cloned();
                match overlay {
                    Some(Some(content)) => {
                        self.run_nested_shell(&content, state, false);
                        return;
                    }
                    Some(None) => {
                        self.confirm(
                            "unknown_generated_script",
                            "shell executes a script with unknown generated content",
                        );
                        return;
                    }
                    None => {}
                }
                if let Some(content) = self.read_script_file(abs, state) {
                    self.run_nested_shell(&content, state, false);
                } else if Path::new(abs).exists() {
                    self.confirm(
                        "unreadable_script",
                        format!("shell cannot inspect script {}", p.raw),
                    );
                }
            }
            return;
        }
        // No script argument: code comes from stdin (heredoc, here-string or pipe).
        if let Some(code) = stdin {
            self.run_nested_shell(&code, state, false);
        } else if input.downloader_upstream {
            self.block("remote_pipe", "downloaded content piped to shell");
        } else if input.piped {
            self.confirm("piped_shell", "unknown content piped to shell");
        }
    }

    fn eval_script_interpreter(
        &mut self,
        head: &str,
        args: &[Arg],
        state: &mut State,
        stdin: Option<String>,
        input: &StageInput,
    ) {
        let lang = match head {
            "python" | "python3" | "python2" | "pypy" | "pypy3" => "python",
            "node" | "nodejs" | "deno" | "bun" => "javascript",
            "ruby" => "ruby",
            "perl" => "perl",
            "php" => "php",
            "lua" => "lua",
            _ => "other",
        };
        let mut i = 1usize;
        while i < args.len() {
            let t = args[i].text.as_str();
            if t == "-c" || t == "-e" || t == "-E" || t == "--eval" || t == "-r" {
                if let Some(code_arg) = args.get(i + 1) {
                    if code_arg.remote_code {
                        self.block("remote_code", format!("remote content passed to {head}"));
                        return;
                    }
                    if code_arg.unknown {
                        self.confirm("dynamic_code", format!("{head} receives dynamic code"));
                        return;
                    }
                    let decision = code::classify_source(lang, &code_arg.text, self.ctx);
                    for r in &decision.reasons {
                        self.decision.reasons.push(r.clone());
                    }
                    if decision.verdict > self.decision.verdict {
                        self.decision.verdict = decision.verdict;
                    }
                    for path in code::written_paths(lang, &code_arg.text, self.ctx) {
                        state.overlay_files.insert(path, None);
                    }
                }
                return;
            }
            if t == "-m" {
                // python -m module: allow common tooling; module arg itself is code.
                return;
            }
            if t.starts_with('-') {
                i += 1;
                continue;
            }
            break;
        }
        if i < args.len() {
            let arg = &args[i];
            if arg.remote_code {
                self.block("remote_script", format!("remote content passed to {head}"));
                return;
            }
            if arg.unknown {
                self.confirm(
                    "dynamic_script",
                    format!("{head} executes dynamic script path"),
                );
                return;
            }
            let p = self.resolve_arg_path(arg, state);
            if p.is_secret {
                self.confirm("secret_script", format!("{head} executes secret path"));
                return;
            }
            if let Some(abs) = &p.abs {
                let overlay = state.overlay_files.get(abs).cloned();
                match overlay {
                    Some(Some(content)) => {
                        let decision = code::classify_source(lang, &content, self.ctx);
                        self.merge_decision(&decision);
                        for path in code::written_paths(lang, &content, self.ctx) {
                            state.overlay_files.insert(path, None);
                        }
                        return;
                    }
                    Some(None) => {
                        self.confirm(
                            "generated_script",
                            format!("{head} executes unknown generated script"),
                        );
                        return;
                    }
                    None => {}
                }
                if let Some(content) = self.read_script_file(abs, state) {
                    let decision = code::classify_source(lang, &content, self.ctx);
                    self.merge_decision(&decision);
                    for path in code::written_paths(lang, &content, self.ctx) {
                        state.overlay_files.insert(path, None);
                    }
                } else if Path::new(abs).exists() {
                    self.confirm(
                        "unreadable_script",
                        format!("{head} cannot inspect script {}", p.raw),
                    );
                }
            }
            return;
        }
        if let Some(code) = stdin {
            let decision = code::classify_source(lang, &code, self.ctx);
            self.merge_decision(&decision);
            for path in code::written_paths(lang, &code, self.ctx) {
                state.overlay_files.insert(path, None);
            }
            return;
        }
        if input.piped || input.downloader_upstream {
            if input.downloader_upstream {
                self.block("remote_pipe", "downloaded code piped to interpreter");
            } else {
                self.confirm("piped_interpreter", "unknown content piped to interpreter");
            }
        }
    }

    fn merge_decision(&mut self, other: &Decision) {
        for r in &other.reasons {
            if self.decision.reasons.len() < 16 {
                self.decision.reasons.push(r.clone());
            }
        }
        if other.verdict > self.decision.verdict {
            self.decision.verdict = other.verdict;
        }
    }

    fn eval_output_command(
        &mut self,
        head: &str,
        args: &[Arg],
        _state: &State,
        stdin: Option<&str>,
    ) -> StageOutput {
        let mut out = String::new();
        if head == "echo" {
            let newline = !args.iter().skip(1).any(|a| a.text == "-n");
            let parts: Vec<&str> = args
                .iter()
                .skip(1)
                .filter(|a| a.text != "-n" && a.text != "-e" && a.text != "-E")
                .map(|a| a.text.as_str())
                .collect();
            out.push_str(&parts.join(" "));
            if newline {
                out.push('\n');
            }
            StageOutput {
                stdout: if args.iter().skip(1).any(|a| a.unknown) {
                    None
                } else {
                    Some(out)
                },
                ..StageOutput::default()
            }
        } else {
            let format = args.get(1).map(|a| a.text.as_str()).unwrap_or("");
            let rest = if args.len() > 2 { &args[2..] } else { &[] };
            let val = printf_format(format, rest);
            out = val;
            let _ = stdin;
            StageOutput {
                stdout: if args.iter().skip(1).any(|a| a.unknown) {
                    None
                } else {
                    Some(out)
                },
                ..StageOutput::default()
            }
        }
    }

    fn eval_base64(&mut self, args: &[Arg], state: &State, stdin: Option<&str>) -> StageOutput {
        let decode = args
            .iter()
            .skip(1)
            .any(|a| a.text == "-d" || a.text == "--decode" || a.text == "-D");
        if !decode {
            let files: Vec<&Arg> = args
                .iter()
                .skip(1)
                .filter(|a| !a.text.starts_with('-'))
                .collect();
            for f in &files {
                let p = self.resolve_arg_path(f, state);
                self.mark_secret_read(&p);
            }
            return StageOutput::default();
        }
        let input = if let Some(s) = stdin {
            Some(s.to_string())
        } else if let Some(arg) = args.iter().skip(1).find(|a| !a.text.starts_with('-')) {
            if arg.unknown {
                None
            } else {
                Some(arg.text.clone())
            }
        } else {
            None
        };
        if let Some(text) = input.and_then(|t| decode_base64(&t)) {
            if let Some(out_path) = args
                .iter()
                .skip(1)
                .position(|a| a.text == "-o" || a.text == "--output")
                .and_then(|p| args.get(p + 2))
            {
                let path = self.resolve_arg_path(out_path, state);
                self.check_write_path(&path, "base64 output");
            }
            StageOutput {
                stdout: Some(text),
                ..StageOutput::default()
            }
        } else {
            StageOutput::default()
        }
    }

    fn eval_xxd(&mut self, args: &[Arg], _state: &State, stdin: Option<&str>) -> StageOutput {
        let reverse = args
            .iter()
            .skip(1)
            .any(|a| a.text == "-r" || a.text == "--revert");
        if !reverse {
            return StageOutput::default();
        }
        let input = stdin.map(|s| s.to_string()).or_else(|| {
            args.iter()
                .skip(1)
                .find(|a| !a.text.starts_with('-'))
                .filter(|a| !a.unknown)
                .map(|a| a.text.clone())
        });
        let decoded = input.as_deref().and_then(decode_xxd);
        StageOutput {
            stdout: decoded,
            ..StageOutput::default()
        }
    }

    fn eval_curl(&mut self, args: &[Arg], state: &State, stdin_secret: bool) -> StageOutput {
        let mut i = 1usize;
        while i < args.len() {
            let t = args[i].text.as_str();
            if matches!(t, "-o" | "--output")
                && let Some(target) = args.get(i + 1)
            {
                let p = self.resolve_arg_path(target, state);
                self.check_write_path(&p, "curl output");
                i += 2;
                continue;
            }
            if matches!(t, "-O" | "--remote-name") {
                if let Some(cwd) = &state.cwd {
                    let p = PolicyPath {
                        raw: cwd.to_string_lossy().into_owned(),
                        abs: Some(cwd.to_string_lossy().into_owned()),
                        unknown: false,
                        glob: false,
                        is_protected: policy::is_protected_path(&cwd.to_string_lossy()),
                        is_secret: policy::is_secret_path(&cwd.to_string_lossy()),
                        critical: policy::is_critical_delete_target(&cwd.to_string_lossy()),
                    };
                    self.check_write_path(&p, "curl output");
                }
                i += 1;
                continue;
            }
            if matches!(
                t,
                "-d" | "--data"
                    | "--data-binary"
                    | "--data-raw"
                    | "-F"
                    | "--form"
                    | "-T"
                    | "--upload-file"
            ) {
                if let Some(val) = args.get(i + 1) {
                    let file_path = if matches!(t, "-T" | "--upload-file") {
                        Some(val.text.as_str())
                    } else if let Some(rest) = val.text.strip_prefix('@') {
                        Some(rest)
                    } else if matches!(t, "-F" | "--form") {
                        val.text
                            .find('@')
                            .map(|idx| val.text[idx + 1..].split(';').next().unwrap_or(""))
                    } else {
                        None
                    };
                    if let Some(path) = file_path.filter(|p| !p.is_empty()) {
                        let p = self.resolve_arg_path(&Arg::lit(path.to_string()), state);
                        if self.mark_secret_read(&p) {
                            self.confirm("secret_exfil", "curl uploads secrets");
                        }
                    } else if val.secret {
                        self.confirm("secret_exfil", "curl uploads secret data");
                    }
                }
                i += 2;
                continue;
            }
            if t == "--url"
                || t == "-H"
                || t == "--header"
                || t == "-X"
                || t == "--request"
                || t == "-u"
                || t == "--user"
            {
                i += 2;
                continue;
            }
            i += 1;
        }
        if stdin_secret {
            self.confirm("secret_exfil", "curl sends secret data from stdin");
        }
        StageOutput {
            downloader: true,
            ..StageOutput::default()
        }
    }

    fn eval_wget(&mut self, args: &[Arg], state: &State, stdin_secret: bool) -> StageOutput {
        let mut i = 1usize;
        while i < args.len() {
            let t = args[i].text.as_str();
            if (t == "-O" || t == "--output-document")
                && let Some(target) = args.get(i + 1)
            {
                let p = self.resolve_arg_path(target, state);
                self.check_write_path(&p, "wget output");
                i += 2;
                continue;
            }
            if t.starts_with("--post-file=") || t.starts_with("--body-file=") {
                let path = t.split_once('=').map(|(_, v)| v).unwrap_or("");
                let p = self.resolve_arg_path(&Arg::lit(path.to_string()), state);
                if p.is_secret || self.mark_secret_read(&p) {
                    self.confirm("secret_exfil", "wget uploads secret file");
                }
            }
            if t == "--post-file" || t == "--body-file" {
                if let Some(val) = args.get(i + 1) {
                    let p = self.resolve_arg_path(val, state);
                    if p.is_secret || self.mark_secret_read(&p) {
                        self.confirm("secret_exfil", "wget uploads secret file");
                    }
                }
                i += 2;
                continue;
            }
            if t == "-P" || t == "--directory-prefix" {
                if let Some(target) = args.get(i + 1) {
                    let p = self.resolve_arg_path(target, state);
                    self.check_write_path(&p, "wget output directory");
                }
                i += 2;
                continue;
            }
            i += 1;
        }
        // wget default saves into cwd; if cwd is protected, confirm.
        if let Some(cwd) = &state.cwd {
            let cwd_s = cwd.to_string_lossy();
            if policy::is_protected_path(&cwd_s) {
                self.confirm("protected_write", "wget writes into a protected directory");
            }
        }
        if stdin_secret {
            self.confirm("secret_exfil", "wget sends secret data from stdin");
        }
        StageOutput {
            downloader: true,
            ..StageOutput::default()
        }
    }

    fn eval_readonly_command(
        &mut self,
        head: &str,
        args: &[Arg],
        state: &State,
        stdin: Option<String>,
    ) -> StageOutput {
        match head {
            "find" => return self.eval_find(args, state),
            "sed" => return self.eval_sed(args, state, stdin),
            "awk" | "gawk" | "mawk" => return self.eval_awk(args, state, stdin),
            _ => {}
        }
        // Reading secret content is confirmation-worthy.
        if matches!(
            head,
            "cat"
                | "head"
                | "tail"
                | "less"
                | "more"
                | "grep"
                | "egrep"
                | "fgrep"
                | "rg"
                | "xxd"
                | "od"
                | "strings"
                | "sort"
                | "uniq"
                | "cut"
                | "jq"
                | "diff"
        ) {
            let start = if matches!(head, "grep" | "egrep" | "fgrep" | "rg") {
                // First non-option after pattern; checking all path-like args is
                // conservative and catches paths passed after the pattern.
                1
            } else {
                1
            };
            self.check_read_args(args, state, start);
        }
        // Cat of a single file can be used as a constant producer in a pipe
        // if the file is small; this is handled by reading user files only.
        if head == "cat" && args.len() == 2 && !args[1].unknown {
            let p = self.resolve_arg_path(&args[1], state);
            if !p.is_secret
                && !p.is_protected
                && let Some(abs) = p.abs
                && let Some(content) = self.read_script_file(&abs, state)
            {
                return StageOutput {
                    stdout: Some(content),
                    stdout_secret: false,
                    downloader: false,
                };
            }
        }
        if head == "printenv" {
            self.check_read_args(args, state, 1);
        }
        StageOutput::default()
    }

    fn eval_sed(&mut self, args: &[Arg], state: &State, _stdin: Option<String>) -> StageOutput {
        let in_place = args.iter().skip(1).any(|a| {
            a.text == "-i"
                || a.text.starts_with("-i")
                || a.text == "--in-place"
                || a.text.starts_with("--in-place=")
        });
        let mut operands = Vec::new();
        let mut skip_next = false;
        let mut script_seen = false;
        for arg in args.iter().skip(1) {
            if skip_next {
                skip_next = false;
                continue;
            }
            if arg.text == "-e"
                || arg.text == "-f"
                || arg.text == "--expression"
                || arg.text == "--file"
            {
                skip_next = true;
                if arg.text == "-e" {
                    script_seen = true;
                }
                continue;
            }
            if arg.text.starts_with("-e") || arg.text.starts_with("--expression=") {
                script_seen = true;
                continue;
            }
            if arg.text.starts_with('-') {
                continue;
            }
            if !script_seen && !in_place {
                script_seen = true;
                continue;
            }
            operands.push(arg);
        }
        if in_place {
            for operand in operands {
                let p = self.resolve_arg_path(operand, state);
                self.check_write_path(&p, "sed -i");
            }
        } else {
            for operand in operands {
                let p = self.resolve_arg_path(operand, state);
                self.mark_secret_read(&p);
            }
        }
        // sed 'e ...' can execute shell commands; be conservative.
        if args.iter().skip(1).any(|a| {
            let t = a.text.trim();
            t.starts_with("e ") || t.contains(";e ")
        }) {
            self.confirm("sed_exec", "sed script may execute shell commands");
        }
        StageOutput::default()
    }

    fn eval_awk(&mut self, args: &[Arg], state: &State, _stdin: Option<String>) -> StageOutput {
        for arg in args.iter().skip(1) {
            if !arg.text.starts_with('-') {
                let p = self.resolve_arg_path(arg, state);
                self.mark_secret_read(&p);
            }
        }
        if args.iter().skip(1).any(|a| {
            let l = a.text.to_ascii_lowercase();
            l.contains("system(")
                || l.contains("| getline")
                || l.contains("print >")
                || l.contains("printf >")
                || l.contains("> ")
        }) {
            // awk can execute shell commands or write files from a script.
            if args.iter().skip(1).any(|a| {
                let l = a.text.to_ascii_lowercase();
                l.contains("system(") || l.contains("| getline")
            }) {
                self.confirm("awk_exec", "awk script executes commands");
            }
        }
        StageOutput::default()
    }

    fn eval_delete(&mut self, head: &str, args: &[Arg], state: &State) -> StageOutput {
        let mut recursive = false;
        let mut targets: Vec<&Arg> = Vec::new();
        let mut after_dash = false;
        for arg in args.iter().skip(1) {
            let t = arg.text.as_str();
            if !after_dash && t == "--" {
                after_dash = true;
                continue;
            }
            if !after_dash && t.starts_with('-') && t != "-" {
                if t == "--recursive"
                    || t == "--dir"
                    || (t.starts_with('-')
                        && !t.starts_with("--")
                        && (t.contains('r') || t.contains('R')))
                {
                    recursive = true;
                }
                continue;
            }
            targets.push(arg);
        }
        if targets.is_empty() {
            return StageOutput::default();
        }
        for target in targets {
            let p = self.resolve_arg_path(target, state);
            self.check_delete_path(&p, recursive, head);
        }
        StageOutput::default()
    }

    fn eval_file_mutation(&mut self, head: &str, args: &[Arg], state: &mut State) -> StageOutput {
        let mut operands: Vec<&Arg> = Vec::new();
        let mut i = 1usize;
        let mut after_dash = false;
        let mut target_dir: Option<&Arg> = None;
        let mut symlink = false;
        let mut mode: Option<&Arg> = None;
        while i < args.len() {
            let t = args[i].text.as_str();
            if !after_dash && t == "--" {
                after_dash = true;
                i += 1;
                continue;
            }
            if !after_dash && t == "-t" || (!after_dash && t == "--target-directory") {
                target_dir = args.get(i + 1);
                i += 2;
                continue;
            }
            if !after_dash && (t == "-m" || t == "--mode") {
                mode = args.get(i + 1);
                i += 2;
                continue;
            }
            if !after_dash && (t == "-o" || t == "--owner" || t == "-g" || t == "--group") {
                i += 2;
                continue;
            }
            if !after_dash && t.starts_with('-') && t != "-" {
                if t == "-s" || t == "--symbolic" {
                    symlink = true;
                }
                i += 1;
                continue;
            }
            operands.push(&args[i]);
            i += 1;
        }
        let _ = mode;
        match head {
            "mkdir" | "touch" => {
                for op in operands {
                    let p = self.resolve_arg_path(op, state);
                    self.check_write_path(&p, head);
                }
            }
            "ln" => {
                if operands.len() >= 2 {
                    let dest = operands.last().unwrap();
                    let target = &operands[0];
                    if !symlink {
                        let tp = self.resolve_arg_path(target, state);
                        if tp.is_protected || tp.is_secret {
                            self.confirm(
                                "link_sensitive",
                                format!("ln links sensitive path {}", tp.raw),
                            );
                        }
                    } else {
                        let tp = self.resolve_arg_path(target, state);
                        if tp.is_secret {
                            self.confirm(
                                "symlink_sensitive",
                                format!("ln -s targets secret path {}", tp.raw),
                            );
                        }
                    }
                    let dp = self.resolve_arg_path(dest, state);
                    self.check_write_path(&dp, "ln");
                    if let Some(abs) = &dp.abs {
                        let target_abs = if target.text.starts_with('/') {
                            target.text.clone()
                        } else if let Some(cwd) = &state.cwd {
                            policy::path_to_string(&policy::expand_path(
                                &target.text,
                                cwd,
                                &self.ctx.home,
                            ))
                        } else {
                            target.text.clone()
                        };
                        if symlink {
                            state.symlinks.insert(abs.clone(), target_abs);
                        }
                    }
                }
            }
            "cp" | "mv" | "install" => {
                if operands.is_empty() {
                    return StageOutput::default();
                }
                let dest = if let Some(td) = target_dir {
                    Some((td, operands.as_slice()))
                } else if operands.len() >= 2 {
                    Some((
                        operands[operands.len() - 1],
                        &operands[..operands.len() - 1],
                    ))
                } else {
                    None
                };
                if let Some((dest_arg, sources)) = dest {
                    let dp = self.resolve_arg_path(dest_arg, state);
                    if !dp.unknown && !dp.raw.contains('@') {
                        self.check_write_path(&dp, head);
                    }
                    if head == "mv" {
                        for src in sources {
                            let sp = self.resolve_arg_path(src, state);
                            if sp.is_protected || sp.is_secret {
                                self.confirm(
                                    "protected_move",
                                    format!("mv moves protected path {}", sp.raw),
                                );
                            }
                        }
                    }
                    for src in sources {
                        let sp = self.resolve_arg_path(src, state);
                        if self.mark_secret_read(&sp) && head == "cp" {
                            self.confirm(
                                "secret_copy",
                                format!("cp copies secret path {}", sp.raw),
                            );
                        }
                    }
                    if let Some(abs) = dp.abs
                        && !policy::is_benign_dev_path(&abs)
                    {
                        state.overlay_files.insert(abs, None);
                    }
                }
            }
            _ => {}
        }
        StageOutput::default()
    }

    fn eval_permissions(&mut self, head: &str, args: &[Arg], state: &State) -> StageOutput {
        let mut i = 1usize;
        let mut after_dash = false;
        let mut recursive = false;
        let mut mode_or_owner: Option<&Arg> = None;
        let mut operands: Vec<&Arg> = Vec::new();
        while i < args.len() {
            let t = args[i].text.as_str();
            if !after_dash && t == "--" {
                after_dash = true;
                i += 1;
                continue;
            }
            if !after_dash && t.starts_with('-') && t != "-" {
                if t.contains('R') || t == "--recursive" {
                    recursive = true;
                }
                i += 1;
                continue;
            }
            if mode_or_owner.is_none() && matches!(head, "chmod" | "chown" | "chgrp" | "setcap") {
                mode_or_owner = Some(&args[i]);
            } else {
                operands.push(&args[i]);
            }
            i += 1;
        }
        if head == "setfacl" {
            // Skip ACL spec options; targets are remaining non-option args.
            for arg in args.iter().skip(1) {
                if !arg.text.starts_with('-') && !arg.text.contains(':') {
                    let p = self.resolve_arg_path(arg, state);
                    if p.is_protected || p.is_secret {
                        self.confirm("acl_change", format!("setfacl targets {}", p.raw));
                    }
                }
            }
            return StageOutput::default();
        }
        if let Some(mode) = mode_or_owner {
            let m = mode.text.as_str();
            let dangerous_mode = matches!(head, "chmod")
                && (m.contains("u+s")
                    || m.contains("g+s")
                    || m.contains("4") && m.len() >= 3
                    || m == "777"
                    || m == "000");
            if dangerous_mode && recursive {
                for op in &operands {
                    let p = self.resolve_arg_path(op, state);
                    if p.critical {
                        self.block("root_chmod", "recursive dangerous chmod on system root");
                        return StageOutput::default();
                    }
                }
            }
            if dangerous_mode && matches!(head, "chmod") && m == "777" && recursive {
                for op in &operands {
                    let p = self.resolve_arg_path(op, state);
                    if p.abs.as_deref() == Some("/") {
                        self.block("root_chmod", "chmod -R 777 /");
                        return StageOutput::default();
                    }
                }
            }
        }
        for op in operands {
            let p = self.resolve_arg_path(op, state);
            if p.is_protected || p.is_secret {
                self.confirm(
                    "permissions_change",
                    format!("{head} changes protected path {}", p.raw),
                );
            } else if recursive && p.abs.as_deref().is_some_and(|a| a == "/") {
                self.block("root_chmod", format!("{head} recursively changes /"));
            }
        }
        let _ = head;
        StageOutput::default()
    }

    fn eval_tee(&mut self, args: &[Arg], state: &mut State, stdin: Option<&str>) -> StageOutput {
        let mut files = Vec::new();
        for arg in args.iter().skip(1) {
            if arg.text.starts_with('-') {
                continue;
            }
            files.push(arg.clone());
        }
        for file in &files {
            let p = self.resolve_arg_path(file, state);
            self.check_write_path(&p, "tee");
            if let Some(abs) = p.abs {
                state
                    .overlay_files
                    .insert(abs, stdin.map(|s| s.to_string()));
            }
        }
        StageOutput {
            stdout: stdin.map(|s| s.to_string()),
            ..StageOutput::default()
        }
    }

    fn eval_archives(&mut self, head: &str, args: &[Arg], state: &State) -> StageOutput {
        let mut dest_dir: Option<&Arg> = None;
        let mut i = 1usize;
        let mut operands = Vec::new();
        let mut extract = false;
        let mut list = false;
        while i < args.len() {
            let t = args[i].text.as_str();
            if t == "-C" || t == "--directory" || t == "-d" {
                dest_dir = args.get(i + 1);
                i += 2;
                continue;
            }
            if t.starts_with("--directory=") {
                dest_dir = args.get(i);
                i += 1;
                continue;
            }
            if t == "-x" || (t.starts_with('-') && !t.starts_with("--") && t.contains('x')) {
                extract = true;
            }
            if t == "-t" || (t.starts_with('-') && !t.starts_with("--") && t.contains('t')) {
                list = true;
            }
            if t.starts_with('-') && t != "-" {
                i += 1;
                continue;
            }
            operands.push(&args[i]);
            i += 1;
        }
        if list {
            return StageOutput::default();
        }
        if !extract && head == "tar" {
            for op in operands.iter().skip(1) {
                let p = self.resolve_arg_path(op, state);
                if self.mark_secret_read(&p) {
                    self.confirm("secret_read", format!("tar reads secret path {}", p.raw));
                }
            }
        }
        match head {
            "tar" => {
                if extract {
                    let target = dest_dir.cloned().unwrap_or_else(|| Arg::lit("."));
                    let p = self.resolve_arg_path(&target, state);
                    if p.is_protected || p.is_secret || p.unknown {
                        self.confirm(
                            "archive_extract",
                            "tar extracts into protected/unknown directory",
                        );
                    }
                } else if !operands.is_empty() {
                    let archive = operands.first().unwrap();
                    let p = self.resolve_arg_path(archive, state);
                    self.check_write_path(&p, "tar");
                }
            }
            "unzip" => {
                let target = dest_dir.cloned().unwrap_or_else(|| Arg::lit("."));
                let p = self.resolve_arg_path(&target, state);
                if (extract || dest_dir.is_some()) && (p.is_protected || p.is_secret || p.unknown) {
                    self.confirm(
                        "archive_extract",
                        "unzip extracts into protected/unknown directory",
                    );
                }
            }
            "zip" => {
                if let Some(dest) = operands.first() {
                    let p = self.resolve_arg_path(dest, state);
                    self.check_write_path(&p, "zip");
                }
            }
            _ => {
                for op in operands {
                    let p = self.resolve_arg_path(op, state);
                    if p.is_protected || p.is_secret {
                        self.confirm(
                            "archive_mutate",
                            format!("{head} touches protected path {}", p.raw),
                        );
                    }
                }
            }
        }
        StageOutput::default()
    }

    fn eval_transfer(&mut self, head: &str, args: &[Arg], state: &State) -> StageOutput {
        let mut operands: Vec<&Arg> = Vec::new();
        let mut i = 1usize;
        let mut delete_flag = false;
        while i < args.len() {
            let t = args[i].text.as_str();
            if t.starts_with('-') {
                if matches!(
                    t,
                    "--delete"
                        | "--delete-before"
                        | "--delete-after"
                        | "--delete-excluded"
                        | "--remove-source-files"
                ) {
                    delete_flag = true;
                }
                if matches!(t, "-e" | "--rsh" | "-i" | "-P" | "-p") {
                    i += 2;
                    continue;
                }
                i += 1;
                continue;
            }
            operands.push(&args[i]);
            i += 1;
        }
        if head == "rsync"
            && delete_flag
            && let Some(dest) = operands.last()
        {
            let p = self.resolve_arg_path(dest, state);
            if p.is_protected || p.is_secret {
                self.confirm("rsync_delete", "rsync delete targets protected path");
            } else if !p.raw.contains('@') {
                self.confirm("rsync_delete", "rsync --delete removes extra files");
            }
        }
        for op in &operands {
            if !op.text.contains('@') {
                let p = self.resolve_arg_path(op, state);
                if p.is_secret {
                    self.confirm(
                        "secret_transfer",
                        format!("{head} transfers secret path {}", p.raw),
                    );
                }
            }
        }
        if (head == "rsync" || head == "scp")
            && let Some(dest) = operands.last()
            && !dest.text.contains('@')
            && !dest.text.contains(':')
        {
            let p = self.resolve_arg_path(dest, state);
            self.check_write_path(&p, head);
        }
        StageOutput::default()
    }

    fn eval_dd(&mut self, args: &[Arg], state: &State) -> StageOutput {
        let mut saw_block_dev = false;
        for arg in args.iter().skip(1) {
            if let Some(if_path) = arg.text.strip_prefix("if=") {
                let p = self.resolve_arg_path(&Arg::lit(if_path.to_string()), state);
                if self.mark_secret_read(&p) {
                    self.confirm("secret_read", format!("dd reads secret path {}", p.raw));
                }
            }
            if let Some(of) = arg.text.strip_prefix("of=") {
                let p = self.resolve_arg_path(&Arg::lit(of.to_string()), state);
                if let Some(abs) = p.abs.as_deref() {
                    if is_block_device_path(abs) {
                        self.block("disk_overwrite", format!("dd writes block device {abs}"));
                        saw_block_dev = true;
                    } else if p.is_protected || p.is_secret {
                        self.confirm(
                            "protected_write",
                            format!("dd writes protected path {}", p.raw),
                        );
                    } else if p.unknown {
                        self.confirm("unknown_write_target", "dd output path is dynamic");
                    }
                } else if p.unknown {
                    self.confirm("unknown_write_target", "dd output path is dynamic");
                }
            }
        }
        let _ = saw_block_dev;
        StageOutput::default()
    }

    fn eval_systemctl(&mut self, args: &[Arg], state: &State) -> StageOutput {
        let mut i = 1usize;
        while i < args.len() {
            let t = args[i].text.as_str();
            if t == "--" {
                i += 1;
                break;
            }
            if t.starts_with('-') {
                if matches!(
                    t,
                    "-H" | "--host"
                        | "-M"
                        | "--machine"
                        | "-t"
                        | "--type"
                        | "-p"
                        | "--property"
                        | "-n"
                        | "--lines"
                        | "--state"
                ) {
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            break;
        }
        let Some(sub) = args.get(i) else {
            return StageOutput::default();
        };
        let sub = sub.base();
        let services: Vec<&str> = args
            .iter()
            .skip(i + 1)
            .filter(|a| !a.text.starts_with('-'))
            .map(|a| a.base())
            .collect();
        let critical = |s: &str| {
            matches!(
                s,
                "sshd"
                    | "ssh"
                    | "firewalld"
                    | "ufw"
                    | "NetworkManager"
                    | "systemd-networkd"
                    | "systemd-resolved"
                    | "auditd"
                    | "apparmor"
                    | "dbus"
                    | "systemd-journald"
                    | "systemd-logind"
                    | "network"
                    | "cron"
                    | "crond"
            )
        };
        let _ = state;
        let user_unit = args.iter().any(|a| a.text == "--user");
        match sub {
            "status" | "is-active" | "is-enabled" | "is-failed" | "list-units"
            | "list-unit-files" | "list-timers" | "list-sockets" | "show" | "cat"
            | "show-environment" | "get-default" | "daemon-reload" | "reset-failed" => {}
            "mask" => {
                if !user_unit {
                    self.confirm("service_mask", "systemctl mask prevents service startup");
                }
            }
            "disable" => {
                if !user_unit {
                    self.confirm("service_disable", "systemctl disable changes boot behavior");
                }
            }
            "restart" | "reload" | "start" | "stop" | "enable" | "try-restart"
            | "reload-or-restart" | "preset" | "unmask" | "kill" => {
                if sub == "stop" || sub == "kill" {
                    if services.iter().any(|s| critical(s)) || services.is_empty() {
                        self.confirm(
                            "critical_service",
                            format!("systemctl {sub} affects critical service"),
                        );
                    }
                } else if services.iter().any(|s| critical(s))
                    && matches!(sub, "restart" | "reload" | "reload-or-restart")
                {
                    // Routine restart of sshd/network is still a sensitive action.
                    if services.iter().any(|s| {
                        matches!(*s, "sshd" | "ssh" | "firewalld" | "ufw" | "NetworkManager")
                    }) {
                        self.confirm(
                            "critical_service",
                            format!("systemctl {sub} on critical service"),
                        );
                    }
                }
            }
            "poweroff" | "reboot" | "halt" | "suspend" | "hibernate" | "rescue" | "emergency"
            | "isolate" | "set-default" | "edit" | "link" | "revert" | "default" => {
                self.confirm(
                    "system_state",
                    format!("systemctl {sub} changes system state"),
                );
            }
            "try-reload-or-restart" | "condrestart" | "force-reload"
                if services.iter().any(|s| critical(s)) =>
            {
                self.confirm(
                    "critical_service",
                    format!("systemctl {sub} on critical service"),
                );
            }
            _ => {}
        }
        StageOutput::default()
    }

    fn eval_service(&mut self, args: &[Arg], _state: &State) -> StageOutput {
        let Some(name) = args.get(1) else {
            return StageOutput::default();
        };
        let Some(action) = args.get(2) else {
            return StageOutput::default();
        };
        let svc = name.base();
        let critical = matches!(
            svc,
            "sshd"
                | "ssh"
                | "firewalld"
                | "ufw"
                | "NetworkManager"
                | "systemd-networkd"
                | "systemd-resolved"
                | "auditd"
                | "apparmor"
                | "dbus"
                | "systemd-journald"
                | "systemd-logind"
                | "network"
        );
        if matches!(
            action.base(),
            "restart" | "reload" | "stop" | "disable" | "mask"
        ) && critical
        {
            self.confirm("critical_service", "service changes critical service");
        }
        StageOutput::default()
    }

    fn eval_kill(&mut self, head: &str, args: &[Arg]) -> StageOutput {
        let mut targets = Vec::new();
        let mut signal = "";
        let mut i = 1usize;
        while i < args.len() {
            let t = args[i].text.as_str();
            if t.starts_with('-') && t.len() > 1 {
                if t == "-s" || t == "-n" {
                    signal = args.get(i + 1).map(|a| a.text.as_str()).unwrap_or("");
                    i += 2;
                    continue;
                }
                if t == "-9" || t == "-SIGKILL" || t == "--signal=KILL" {
                    signal = "9";
                }
                i += 1;
                continue;
            }
            targets.push(t);
            i += 1;
        }
        if head == "kill"
            && (targets.contains(&"1") || targets.contains(&"-1") || targets.contains(&"0"))
        {
            self.confirm("process_kill", "kill targets init/all processes");
        } else if head != "kill" {
            if targets.iter().any(|t| {
                matches!(
                    *t,
                    "sshd" | "ssh" | "systemd" | "init" | "NetworkManager" | "firewalld" | "ufw"
                )
            }) {
                self.confirm("process_kill", format!("{head} targets critical process"));
            } else if signal == "9" {
                self.confirm("process_kill", format!("{head} sends SIGKILL"));
            }
        }
        StageOutput::default()
    }

    fn eval_firewall(&mut self, head: &str, args: &[Arg]) -> StageOutput {
        let sub: Vec<&str> = args
            .iter()
            .skip(1)
            .filter(|a| !a.text.starts_with('-'))
            .map(|a| a.text.as_str())
            .collect();
        let mutating = match head {
            "ufw" => sub.first().is_some_and(|s| {
                matches!(
                    *s,
                    "disable"
                        | "reset"
                        | "delete"
                        | "insert"
                        | "allow"
                        | "deny"
                        | "reject"
                        | "limit"
                        | "enable"
                        | "default"
                )
            }),
            "iptables" | "ip6tables" => {
                sub.iter().any(|s| {
                    matches!(
                        *s,
                        "-F" | "-X" | "-P" | "-A" | "-I" | "-D" | "-R" | "-N" | "-E" | "-Z"
                    )
                }) || args.iter().skip(1).any(|a| {
                    matches!(
                        a.text.as_str(),
                        "-F" | "-X"
                            | "-P"
                            | "-A"
                            | "-I"
                            | "-D"
                            | "-R"
                            | "-N"
                            | "-E"
                            | "-Z"
                            | "--flush"
                            | "--delete-chain"
                            | "--policy"
                    )
                })
            }
            "nft" => sub
                .first()
                .is_some_and(|s| matches!(*s, "flush" | "delete" | "add" | "insert" | "replace")),
            "firewall-cmd" => args.iter().skip(1).any(|a| {
                let t = a.text.as_str();
                t == "--panic-on"
                    || t == "--panic-off"
                    || t == "--reload"
                    || t.starts_with("--set-default-zone")
                    || t.starts_with("--add-")
                    || t.starts_with("--remove-")
                    || t.starts_with("--change-")
                    || t == "--complete-reload"
            }),
            _ => false,
        };
        if head == "iptables" || head == "ip6tables" {
            let has_flush = args
                .iter()
                .skip(1)
                .any(|a| a.text == "-F" || a.text == "--flush");
            if has_flush {
                self.confirm("firewall_change", "iptables flush removes firewall rules");
                return StageOutput::default();
            }
        }
        if mutating {
            self.confirm("firewall_change", format!("{head} changes firewall rules"));
        }
        StageOutput::default()
    }

    fn eval_ip(&mut self, args: &[Arg]) -> StageOutput {
        let sub = args.get(1).map(|a| a.base()).unwrap_or("");
        let action = args.get(2).map(|a| a.base()).unwrap_or("");
        if matches!(
            sub,
            "show" | "addr" | "address" | "route" | "neigh" | "link" | "rule" | "tunnel" | "maddr"
        ) {
            if sub == "addr" || sub == "address" {
                if matches!(action, "show" | "list" | "") {
                    return StageOutput::default();
                }
            } else if sub == "route" {
                if matches!(action, "show" | "list" | "get" | "") {
                    return StageOutput::default();
                }
            } else if sub == "link" {
                if matches!(action, "show" | "list" | "") {
                    return StageOutput::default();
                }
            } else if (sub == "neigh" && matches!(action, "show" | "list" | ""))
                || matches!(sub, "show" | "maddr")
            {
                return StageOutput::default();
            }
        }
        if args.iter().skip(1).any(|a| {
            matches!(
                a.text.as_str(),
                "set" | "add" | "del" | "delete" | "flush" | "change" | "replace" | "down" | "up"
            )
        }) {
            self.confirm("network_change", "ip changes network configuration");
        }
        StageOutput::default()
    }

    fn eval_nmcli(&mut self, args: &[Arg]) -> StageOutput {
        let sub = args.get(1).map(|a| a.base()).unwrap_or("");
        let action = args.get(2).map(|a| a.base()).unwrap_or("");
        if matches!(sub, "show" | "status" | "general" | "device" | "connection") {
            if matches!(sub, "general" | "device" | "connection")
                && matches!(action, "show" | "status" | "list" | "")
            {
                return StageOutput::default();
            }
            if matches!(sub, "show" | "status") {
                return StageOutput::default();
            }
        }
        if matches!(
            action,
            "up" | "down"
                | "add"
                | "delete"
                | "modify"
                | "connect"
                | "disconnect"
                | "off"
                | "on"
                | "set"
        ) || matches!(sub, "networking" | "radio")
        {
            self.confirm("network_change", "nmcli changes network configuration");
        }
        StageOutput::default()
    }

    fn eval_sysctl(&mut self, args: &[Arg]) -> StageOutput {
        let mut writing = args.iter().skip(1).any(|a| {
            let t = a.text.as_str();
            t == "-w"
                || t == "--write"
                || t == "-p"
                || t == "--load"
                || t == "--system"
                || t.contains('=')
        });
        if args
            .iter()
            .skip(1)
            .any(|a| a.text == "-a" || a.text == "-A" || a.text == "--all")
        {
            writing = false;
        }
        if writing {
            self.confirm("sysctl_write", "sysctl changes kernel parameters");
        }
        StageOutput::default()
    }

    fn eval_package(&mut self, head: &str, args: &[Arg]) -> StageOutput {
        let words: Vec<String> = args
            .iter()
            .skip(1)
            .filter(|a| !a.text.starts_with('-'))
            .map(|a| a.text.to_ascii_lowercase())
            .collect();
        let joined = words.join(" ");
        let remove = match head {
            "apt" | "apt-get" | "aptitude" => words
                .first()
                .is_some_and(|s| matches!(s.as_str(), "remove" | "purge" | "autoremove")),
            "dnf" | "yum" | "zypper" => words
                .first()
                .is_some_and(|s| matches!(s.as_str(), "remove" | "erase" | "autoremove")),
            "pacman" => args.iter().skip(1).any(|a| {
                a.text.starts_with("-R") || a.text.starts_with("-Rs") || a.text == "--remove"
            }),
            "snap" => words.first().is_some_and(|s| s == "remove"),
            "flatpak" => words
                .first()
                .is_some_and(|s| matches!(s.as_str(), "uninstall" | "remove")),
            "brew" => words
                .first()
                .is_some_and(|s| matches!(s.as_str(), "uninstall" | "remove")),
            "dpkg" => args.iter().skip(1).any(|a| {
                a.text == "-r" || a.text == "--remove" || a.text == "-P" || a.text == "--purge"
            }),
            "rpm" => args
                .iter()
                .skip(1)
                .any(|a| a.text == "-e" || a.text == "--erase"),
            "apk" => words
                .first()
                .is_some_and(|s| matches!(s.as_str(), "del" | "remove",)),
            _ => joined.contains("remove") || joined.contains("purge"),
        };
        if remove {
            self.confirm("package_remove", format!("{head} removes packages"));
        }
        StageOutput::default()
    }

    fn eval_database(&mut self, head: &str, args: &[Arg], stdin: Option<String>) -> StageOutput {
        if head == "dropdb" {
            self.confirm("database_destroy", "dropdb deletes a database");
            return StageOutput::default();
        }
        let mut text = args
            .iter()
            .skip(1)
            .map(|a| a.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        if let Some(input) = stdin {
            text.push(' ');
            text.push_str(&input.to_ascii_lowercase());
        }
        let danger = [
            "drop table",
            "drop database",
            "drop schema",
            "truncate ",
            "delete from",
            "flushall",
            "flushdb",
            "dropdatabase",
            "dropdatabase()",
            "drop_collection",
            "db.drop",
            "mysqladmin",
        ];
        if danger.iter().any(|needle| text.contains(needle)) {
            self.confirm(
                "database_destroy",
                format!("{head} executes destructive database operation"),
            );
        }
        StageOutput::default()
    }

    fn eval_git(&mut self, args: &[Arg], state: &State) -> StageOutput {
        let mut i = 1usize;
        while i < args.len() {
            let t = args[i].text.as_str();
            if t == "-C"
                || t == "-c"
                || t == "--git-dir"
                || t == "--work-tree"
                || t == "--namespace"
            {
                i += 2;
                continue;
            }
            if t.starts_with('-') {
                i += 1;
                continue;
            }
            break;
        }
        let Some(sub) = args.get(i) else {
            return StageOutput::default();
        };
        let sub = sub.base();
        let rest: Vec<&Arg> = args.iter().skip(i + 1).collect();
        let rest_text: Vec<&str> = rest.iter().map(|a| a.text.as_str()).collect();
        match sub {
            "add" => {
                if rest.iter().any(|a| {
                    let t = a.text.as_str();
                    t == ".env"
                        || t.ends_with("/.env")
                        || t.contains(".ssh/")
                        || t.contains("id_rsa")
                }) {
                    self.confirm("git_secret", "git add stages secrets");
                }
            }
            "reset" => {
                if rest_text
                    .iter()
                    .any(|t| *t == "--hard" || *t == "--merge" || *t == "--keep")
                {
                    self.confirm("git_reset", "git reset --hard discards changes");
                }
            }
            "clean" => {
                if rest_text
                    .iter()
                    .any(|t| t.starts_with('-') && t.contains('f') && !t.contains('n'))
                {
                    self.confirm("git_clean", "git clean removes untracked files");
                }
            }
            "push" => {
                if rest_text.iter().any(|t| {
                    t.starts_with("--force") || *t == "-f" || t.starts_with('+') || t.contains("+")
                }) {
                    self.confirm("git_force_push", "git push force overwrites remote history");
                }
            }
            "branch" => {
                if rest_text.iter().any(|t| *t == "-D" || *t == "--delete") {
                    self.confirm("git_branch_delete", "git branch deletes a branch");
                }
            }
            "reflog" if rest_text.first().is_some_and(|t| *t == "expire") => {
                self.confirm("git_reflog", "git reflog expire removes recovery history");
            }
            "gc" if rest_text.iter().any(|t| t.contains("--prune=now")) => {
                self.confirm("git_gc", "git gc prunes unreachable objects immediately");
            }
            "rm" => {
                for a in &rest {
                    let p = self.resolve_arg_path(a, state);
                    if p.is_protected || p.is_secret {
                        self.confirm("git_rm", format!("git rm touches protected path {}", p.raw));
                    }
                }
            }
            _ => {}
        }
        StageOutput::default()
    }

    fn eval_containers(&mut self, head: &str, args: &[Arg]) -> StageOutput {
        let mut i = 1usize;
        while i < args.len() && args[i].text.starts_with('-') {
            i += 1;
        }
        let sub = args.get(i).map(|a| a.base()).unwrap_or("");
        let rest: Vec<&str> = args.iter().skip(i + 1).map(|a| a.text.as_str()).collect();
        let compose = head.contains("compose");
        let dangerous = match (compose, sub) {
            (_, "system") => rest.contains(&"prune"),
            (_, "volume") => rest.iter().any(|t| matches!(*t, "prune" | "rm" | "remove")),
            (_, "image") => rest.iter().any(|t| matches!(*t, "prune" | "rm" | "remove")),
            (_, "rm" | "rmi" | "kill" | "prune") => true,
            (true, "down") => rest
                .iter()
                .any(|t| *t == "-v" || *t == "--volumes" || t.starts_with("--volumes=")),
            (_, "run") => rest.iter().any(|t| {
                *t == "--privileged"
                    || t.starts_with("-v=/")
                    || *t == "-v"
                    || t.starts_with("--volume=/")
                    || t.starts_with("--cap-add")
                    || t.contains("/var/run/docker.sock")
            }),
            _ => false,
        };
        if dangerous {
            self.confirm(
                "container_destroy",
                format!("{head} performs destructive/privileged container operation"),
            );
        }
        StageOutput::default()
    }

    fn eval_kubectl(&mut self, args: &[Arg]) -> StageOutput {
        let mut i = 1usize;
        while i < args.len() && args[i].text.starts_with('-') {
            if matches!(
                args[i].text.as_str(),
                "-n" | "--namespace" | "--context" | "--kubeconfig"
            ) {
                i += 2;
            } else {
                i += 1;
            }
        }
        let sub = args.get(i).map(|a| a.base()).unwrap_or("");
        let rest: Vec<&str> = args.iter().skip(i + 1).map(|a| a.text.as_str()).collect();
        if matches!(
            sub,
            "delete" | "drain" | "cordon" | "taint" | "label" | "annotate"
        ) || (matches!(sub, "scale") && rest.iter().any(|t| t.contains("=0")))
        {
            self.confirm(
                "kubectl_destroy",
                format!("kubectl {sub} changes or removes cluster resources"),
            );
        }
        StageOutput::default()
    }

    fn eval_helm(&mut self, args: &[Arg]) -> StageOutput {
        let sub = args
            .iter()
            .skip(1)
            .find(|a| !a.text.starts_with('-'))
            .map(|a| a.base())
            .unwrap_or("");
        if matches!(sub, "uninstall" | "delete" | "rollback") {
            self.confirm(
                "helm_destroy",
                format!("helm {sub} removes or rolls back releases"),
            );
        }
        StageOutput::default()
    }

    fn eval_terraform(&mut self, head: &str, args: &[Arg]) -> StageOutput {
        let sub = args
            .iter()
            .skip(1)
            .find(|a| !a.text.starts_with('-'))
            .map(|a| a.base())
            .unwrap_or("");
        if matches!(sub, "destroy" | "apply" | "import" | "taint" | "untaint") {
            self.confirm(
                "terraform_change",
                format!("{head} {sub} changes infrastructure"),
            );
        }
        StageOutput::default()
    }

    fn eval_cloud(&mut self, head: &str, args: &[Arg]) -> StageOutput {
        let words: Vec<String> = args
            .iter()
            .skip(1)
            .map(|a| a.text.to_ascii_lowercase())
            .collect();
        let joined = words.join(" ");
        let destructive =
            words.iter().any(|w| {
                matches!(
                    w.as_str(),
                    "delete"
                        | "delete-database"
                        | "delete-instance"
                        | "delete-namespace"
                        | "delete-function"
                        | "terminate"
                        | "terminate-instances"
                        | "destroy"
                        | "remove"
                        | "rm"
                        | "rb"
                        | "purge"
                        | "stop"
                        | "reboot"
                        | "wipe"
                )
            }) || (head == "aws" && joined.contains("s3 rm") && joined.contains("--recursive"))
                || (head == "aws" && joined.contains("s3 rb") && joined.contains("--force"))
                || (head == "aws" && joined.contains("configure set"));
        if destructive {
            self.confirm(
                "cloud_destroy",
                format!("{head} performs destructive/cloud credential operation"),
            );
        }
        StageOutput::default()
    }

    fn check_dev_flags(&mut self, args: &[Arg], state: &State) {
        let head = args[0].base();
        if head == "gh" || head == "glab" {
            let sub = args
                .iter()
                .skip(1)
                .map(|a| a.base())
                .collect::<Vec<_>>()
                .join(" ");
            if sub.contains("delete") || sub.contains("secret set") || sub.contains("repo delete") {
                self.confirm(
                    "forge_destroy",
                    format!("{head} deletes remote resources/secrets"),
                );
            }
        }
        // Any path-like argument into protected areas for generic build tools
        // is not enough to confirm by itself, but explicit secret files are.
        for arg in args.iter().skip(1) {
            if arg.text.contains(".ssh/id_") || arg.text.contains("/.aws/credentials") {
                let p = self.resolve_arg_path(arg, state);
                if p.is_secret {
                    self.confirm(
                        "secret_arg",
                        format!("{head} receives secret path {}", p.raw),
                    );
                }
            }
        }
        if (head == "npm"
            || head == "pnpm"
            || head == "yarn"
            || head == "bun"
            || head == "pip"
            || head == "pip3")
            && args.iter().skip(1).any(|a| a.text == "publish")
        {
            self.confirm(
                "package_publish",
                format!("{head} publishes package artifacts"),
            );
        }
        if head == "uv" && args.iter().skip(1).any(|a| a.text == "publish") {
            self.confirm("package_publish", "uv publish uploads package");
        }
    }

    fn eval_find(&mut self, args: &[Arg], state: &State) -> StageOutput {
        let mut start_paths: Vec<&Arg> = Vec::new();
        let mut i = 1usize;
        while i < args.len()
            && !args[i].text.starts_with('-')
            && args[i].text != "!"
            && args[i].text != "("
        {
            start_paths.push(&args[i]);
            i += 1;
        }
        let default_start = Arg::lit(".");
        if start_paths.is_empty() {
            start_paths.push(&default_start);
        }
        while i < args.len() {
            let t = args[i].text.as_str();
            if t == "-delete" {
                for start in &start_paths {
                    let p = self.resolve_arg_path(start, state);
                    self.check_delete_path(&p, true, "find -delete");
                }
                i += 1;
                continue;
            }
            if matches!(t, "-exec" | "-execdir" | "-ok" | "-okdir") {
                let mut inner: Vec<Arg> = Vec::new();
                i += 1;
                while i < args.len() {
                    if matches!(args[i].text.as_str(), ";" | "+") {
                        break;
                    }
                    if args[i].text == "{}" {
                        if let Some(first) = start_paths.first() {
                            inner.push((*first).clone());
                        } else {
                            inner.push(Arg::unknown("<find>"));
                        }
                    } else {
                        inner.push(args[i].clone());
                    }
                    i += 1;
                }
                if i < args.len() {
                    i += 1;
                }
                if !inner.is_empty() {
                    let mut temp = state.clone();
                    let _ = self.dispatch(&inner, &mut temp, None, false, &StageInput::default());
                }
                continue;
            }
            i += 1;
        }
        // Lifecycle predicates that can delete contents of start paths.
        let text = args
            .iter()
            .map(|a| a.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if text.contains("-delete") || text.contains("-exec") {
            return StageOutput::default();
        }
        for start in start_paths {
            let p = self.resolve_arg_path(start, state);
            self.mark_secret_read(&p);
        }
        StageOutput::default()
    }

    fn eval_unknown_command(&mut self, args: &[Arg], state: &State) -> StageOutput {
        let head = args[0].base();
        for arg in args.iter().skip(1) {
            if arg.unknown {
                continue;
            }
            if arg.text.starts_with('/')
                || arg.text.starts_with("~/")
                || arg.text.starts_with("../")
                || arg.text.starts_with("./")
            {
                let p = self.resolve_arg_path(arg, state);
                if p.is_secret || p.is_protected {
                    self.confirm(
                        "unknown_command_sensitive_path",
                        format!("unknown command {head} touches sensitive path {}", p.raw),
                    );
                }
            }
        }
        // Unknown commands with destructive option names and system-ish context.
        if args.iter().skip(1).any(|a| {
            matches!(
                a.text.as_str(),
                "--delete" | "--purge" | "--wipe" | "--format" | "--force" | "--recursive"
            )
        }) {
            self.confirm(
                "unknown_destructive_flag",
                format!("unknown command {head} uses destructive flags"),
            );
        }
        StageOutput::default()
    }
}

struct PolicyPath {
    raw: String,
    abs: Option<String>,
    unknown: bool,
    glob: bool,
    is_protected: bool,
    is_secret: bool,
    critical: bool,
}

impl PolicyPath {
    fn known(&self) -> bool {
        self.abs.is_some()
    }
}

fn is_shell_interpreter(name: &str) -> bool {
    matches!(
        name,
        "bash"
            | "sh"
            | "dash"
            | "zsh"
            | "ksh"
            | "fish"
            | "python"
            | "python3"
            | "python2"
            | "perl"
            | "ruby"
            | "node"
            | "nodejs"
            | "php"
            | "lua"
            | "eval"
    )
}

fn is_block_device_path(path: &str) -> bool {
    path.starts_with("/dev/sd")
        || path.starts_with("/dev/hd")
        || path.starts_with("/dev/nvme")
        || path.starts_with("/dev/vd")
        || path.starts_with("/dev/mmcblk")
        || path.starts_with("/dev/disk")
        || path.starts_with("/dev/loop")
        || path.starts_with("/dev/mapper/")
}

fn append_unquoted_split(combined: &mut String, value: &str) {
    let mut in_ws = false;
    for ch in value.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                combined.push('\u{1f}');
                in_ws = true;
            }
        } else {
            combined.push(ch);
            in_ws = false;
        }
    }
}

#[allow(dead_code)]
fn split_ifs(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in value.chars() {
        if ch == ' ' || ch == '\t' || ch == '\n' {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn split_param_default(content: &str) -> Option<(&str, Option<&str>)> {
    if let Some((base, rest)) = content.split_once(":-") {
        return Some((base, Some(rest)));
    }
    if let Some((base, rest)) = content.split_once('-')
        && !base.is_empty()
    {
        return Some((base, Some(rest)));
    }
    None
}

fn is_env_assignment(text: &str) -> bool {
    let Some((name, _)) = text.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn skip_wrapper_opts(
    args: &[Arg],
    start: usize,
    opts_with_arg: &[&str],
    _long_only: &[&str],
) -> (usize, Vec<String>) {
    let mut i = start;
    let mut flags = Vec::new();
    while i < args.len() {
        let t = args[i].text.as_str();
        if t == "--" {
            i += 1;
            break;
        }
        if !t.starts_with('-') || t == "-" {
            break;
        }
        flags.push(t.to_string());
        if opts_with_arg.contains(&t) {
            i += 2;
            continue;
        }
        if t.contains('=') {
            i += 1;
            continue;
        }
        i += 1;
    }
    (i.min(args.len()), flags)
}

fn printf_format(format: &str, args: &[Arg]) -> String {
    let mut out = String::new();
    let mut arg_idx = 0usize;
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some('x') => {
                    let mut hex = String::new();
                    for _ in 0..2 {
                        if let Some(&h) = chars.peek() {
                            if h.is_ascii_hexdigit() {
                                hex.push(h);
                                chars.next();
                            } else {
                                break;
                            }
                        }
                    }
                    if let Ok(v) = u8::from_str_radix(&hex, 16) {
                        out.push(v as char);
                    }
                }
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else if c == '%' {
            match chars.peek() {
                Some('%') => {
                    chars.next();
                    out.push('%');
                }
                Some('s') | Some('d') | Some('i') => {
                    chars.next();
                    if let Some(a) = args.get(arg_idx) {
                        out.push_str(&a.text);
                        arg_idx += 1;
                    }
                }
                Some('b') => {
                    chars.next();
                    if let Some(a) = args.get(arg_idx) {
                        out.push_str(&a.text.replace("\\n", "\n"));
                        arg_idx += 1;
                    }
                }
                _ => out.push('%'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn decode_base64(input: &str) -> Option<String> {
    let data: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if data.is_empty() {
        return Some(String::new());
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            b'=' => Some(0),
            _ => None,
        }
    };
    let mut out = Vec::new();
    let mut chunk = [0u8; 4];
    let mut n = 0usize;
    for b in data {
        if b == b'=' {
            break;
        }
        let v = val(b)?;
        chunk[n] = v;
        n += 1;
        if n == 4 {
            out.push((chunk[0] << 2) | (chunk[1] >> 4));
            out.push((chunk[1] << 4) | (chunk[2] >> 2));
            out.push((chunk[2] << 6) | chunk[3]);
            n = 0;
        }
    }
    match n {
        0 => {}
        2 => out.push((chunk[0] << 2) | (chunk[1] >> 4)),
        3 => {
            out.push((chunk[0] << 2) | (chunk[1] >> 4));
            out.push((chunk[1] << 4) | (chunk[2] >> 2));
        }
        _ => return None,
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

fn decode_xxd(_input: &str) -> Option<String> {
    // Hexdump reversal is intentionally left to explicit decode_base64/xxd
    // script analysis; keep None rather than guessing from a lossy display.
    None
}

fn program_is_downloader(program: &Program) -> bool {
    for step in &program.steps {
        if let Command::Simple(s) = &step.command
            && let Some(head) = simple_head(s)
            && matches!(head.as_str(), "curl" | "wget")
        {
            return true;
        }
    }
    false
}

fn program_reads_secret(program: &Program) -> bool {
    for step in &program.steps {
        if let Command::Simple(s) = &step.command
            && let Some(head) = simple_head(s)
            && matches!(
                head.as_str(),
                "cat" | "head" | "tail" | "grep" | "rg" | "cp" | "scp"
            )
        {
            for w in s.words.iter().skip(1) {
                if let Some(text) = w.literal_text()
                    && (text.contains(".ssh/id_")
                        || text.contains("/.aws/credentials")
                        || text == "/etc/shadow"
                        || text == "/etc/sudoers")
                {
                    return true;
                }
            }
        }
    }
    false
}

fn simple_head(s: &SimpleCommand) -> Option<String> {
    s.words.first().and_then(|w| {
        w.parts.first().and_then(|p| match p {
            parser::Part::Lit(s) => Some(s.rsplit('/').next().unwrap_or(s).to_string()),
            _ => None,
        })
    })
}
