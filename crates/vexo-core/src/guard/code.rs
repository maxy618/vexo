//! Static analysis for Code Mode sources (Python, JavaScript, Perl, Ruby, PHP).

use std::cell::Cell;

use super::analyze;
use super::policy;
use super::{Decision, GuardContext, Verdict};

thread_local! {
    static CODE_DEPTH: Cell<usize> = const { Cell::new(0) };
}

pub fn classify_source(lang: &str, code: &str, ctx: &GuardContext) -> Decision {
    let depth = CODE_DEPTH.with(|d| d.get());
    if depth >= 8 {
        return Decision::new(
            Verdict::Confirm,
            "code_nesting_limit",
            "nested embedded code limit reached",
        );
    }
    CODE_DEPTH.with(|d| d.set(depth + 1));
    let result = classify_source_inner(lang, code, ctx);
    CODE_DEPTH.with(|d| d.set(depth));
    result
}

fn classify_source_inner(lang: &str, code: &str, ctx: &GuardContext) -> Decision {
    let lower = code.to_ascii_lowercase();
    let mut decision = Decision::allow();
    if lower.trim().is_empty() {
        return decision;
    }
    // Explicit catastrophic code snippets.
    if code_has_catastrophic_rm(&lower) {
        decision.bump(
            Verdict::Block,
            "code_root_delete",
            "code deletes the filesystem root",
        );
        return decision;
    }
    match lang {
        "python" | "python3" | "py" => analyze_python(code, &lower, ctx, &mut decision),
        "javascript" | "js" | "node" | "typescript" | "ts" => {
            analyze_javascript(code, &lower, ctx, &mut decision)
        }
        "perl" => analyze_script_language(code, &lower, ctx, &mut decision, "perl"),
        "ruby" => analyze_script_language(code, &lower, ctx, &mut decision, "ruby"),
        "php" => analyze_script_language(code, &lower, ctx, &mut decision, "php"),
        _ => analyze_generic(code, &lower, ctx, &mut decision),
    }
    decision
}

fn code_has_catastrophic_rm(lower: &str) -> bool {
    let compact: String = lower.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains("rmtree('/')")
        || compact.contains("rmtree(\"/\")")
        || compact.contains("rmtree('/*')")
        || compact.contains("rmtree(\"/*\")")
}

fn merge(decision: &mut Decision, other: &Decision) {
    if other.verdict > decision.verdict {
        decision.verdict = other.verdict;
    }
    for reason in &other.reasons {
        if decision.reasons.len() < 16 {
            decision.reasons.push(reason.clone());
        }
    }
}

fn extract_string_literals(src: &str) -> Vec<String> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '\'' || c == '"' || c == '`' {
            let quote = c;
            let triple = chars.get(i + 1) == Some(&quote) && chars.get(i + 2) == Some(&quote);
            if triple {
                i += 3;
            } else {
                i += 1;
            }
            let mut s = String::new();
            let mut closed = false;
            while i < chars.len() {
                let ch = chars[i];
                if triple {
                    if ch == quote
                        && chars.get(i + 1) == Some(&quote)
                        && chars.get(i + 2) == Some(&quote)
                    {
                        i += 3;
                        closed = true;
                        break;
                    }
                } else if ch == quote {
                    i += 1;
                    closed = true;
                    break;
                }
                if ch == '\\' && i + 1 < chars.len() {
                    let n = chars[i + 1];
                    i += 2;
                    match n {
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        'r' => s.push('\r'),
                        '\\' => s.push('\\'),
                        '\'' => s.push('\''),
                        '"' => s.push('"'),
                        other => {
                            s.push('\\');
                            s.push(other);
                        }
                    }
                    continue;
                }
                s.push(ch);
                i += 1;
            }
            if closed {
                out.push(s);
            }
            continue;
        }
        i += 1;
    }
    out
}

fn literal_after(src: &str, marker: &str) -> Option<(String, bool)> {
    let lower = src.to_ascii_lowercase();
    let pos = lower.find(marker)?;
    let rest = &src[pos + marker.len()..];
    let end = rest
        .find(')')
        .map(|n| n.min(400))
        .unwrap_or(rest.len().min(400));
    let snippet = &rest[..end];
    let lits = extract_string_literals(snippet);
    if lits.is_empty() {
        return Some((String::new(), true));
    }
    // A simple direct literal call is not dynamic; concatenation/formatting
    // and f-strings are treated as dynamic.
    let dynamic = snippet.contains('+')
        || snippet.contains('%')
        || snippet.contains('{')
        || snippet.contains("format(")
        || snippet.trim_start().starts_with('f');
    Some((lits.join(" "), dynamic))
}

fn path_arg_from_snippet(src: &str, marker: &str) -> Option<(String, bool)> {
    let lower = src.to_ascii_lowercase();
    let pos = lower.find(marker)?;
    let rest = &src[pos + marker.len()..];
    let end = rest
        .find(')')
        .map(|n| n.min(300))
        .unwrap_or(rest.len().min(300));
    let snippet = &rest[..end];
    let lits = extract_string_literals(snippet);
    if lits.is_empty() {
        return Some((String::new(), true));
    }
    let dynamic = snippet.contains('+')
        || snippet.contains('%')
        || snippet.contains('{')
        || snippet.contains("format(");
    Some((lits[0].clone(), dynamic))
}

pub(crate) fn check_code_write(path: &str, ctx: &GuardContext, decision: &mut Decision) {
    let resolved = resolve_code_path(path, ctx);
    if resolved.unknown {
        decision.bump(
            Verdict::Confirm,
            "code_dynamic_write",
            "code writes a dynamically resolved path",
        );
        return;
    }
    if resolved.secret {
        decision.bump(
            Verdict::Confirm,
            "code_secret_write",
            format!("code writes secret path {path}"),
        );
    } else if resolved.protected {
        decision.bump(
            Verdict::Confirm,
            "code_protected_write",
            format!("code writes protected path {path}"),
        );
    }
}

pub(crate) fn check_code_delete(
    path: &str,
    recursive: bool,
    ctx: &GuardContext,
    decision: &mut Decision,
) {
    let resolved = resolve_code_path(path, ctx);
    if resolved.unknown {
        decision.bump(
            Verdict::Confirm,
            "code_dynamic_delete",
            "code deletes a dynamically resolved path",
        );
        return;
    }
    if resolved.critical && recursive {
        decision.bump(
            Verdict::Block,
            "code_root_delete",
            "code deletes root filesystem recursively",
        );
        return;
    }
    if resolved.protected || resolved.secret {
        decision.bump(
            Verdict::Confirm,
            "code_protected_delete",
            format!("code deletes protected/secret path {path}"),
        );
        return;
    }
    if recursive && !policy::is_safe_cleanup_path(&resolved.abs) {
        decision.bump(
            Verdict::Confirm,
            "code_destructive_delete",
            format!("code recursively deletes {path}"),
        );
    }
}

fn check_code_read_secret(path: &str, ctx: &GuardContext, decision: &mut Decision) {
    let resolved = resolve_code_path(path, ctx);
    if resolved.secret {
        decision.bump(
            Verdict::Confirm,
            "code_secret_read",
            format!("code reads secret path {path}"),
        );
    }
}

struct CodePath {
    abs: String,
    unknown: bool,
    protected: bool,
    secret: bool,
    critical: bool,
}

fn resolve_code_path(raw: &str, ctx: &GuardContext) -> CodePath {
    if raw.is_empty() || raw.contains('$') || raw.contains('{') || raw.contains('}') {
        return CodePath {
            abs: String::new(),
            unknown: true,
            protected: false,
            secret: false,
            critical: false,
        };
    }
    let p = policy::expand_path(raw, &ctx.cwd, &ctx.home);
    let resolved = policy::resolve_symlinks_best_effort(&p);
    let abs = policy::path_to_string(&resolved);
    let lex = policy::path_to_string(&p);
    CodePath {
        protected: policy::is_protected_path(&abs) || policy::is_protected_path(&lex),
        secret: policy::is_secret_path(&abs) || policy::is_secret_path(&lex),
        critical: policy::is_critical_delete_target(&abs)
            || policy::is_critical_delete_target(&lex),
        abs,
        unknown: false,
    }
}

/// Return static file paths written by embedded code. Used by the shell
/// evaluator to mark write-then-run scripts as untrusted/unknown content.
pub(crate) fn written_paths(lang: &str, code: &str, ctx: &GuardContext) -> Vec<String> {
    let lower = code.to_ascii_lowercase();
    let mut paths = Vec::new();
    let mut push_path = |raw: &str| {
        if raw.is_empty() || raw.contains('$') || raw.contains('{') {
            return;
        }
        let resolved = resolve_code_path(raw, ctx);
        if !resolved.unknown && !resolved.abs.is_empty() {
            paths.push(resolved.abs);
        }
    };
    if matches!(lang, "python" | "python3" | "py") {
        for marker in ["vexo.edit_file", "vexo.write_file", "vexo.patch_config"] {
            let mut from = 0usize;
            while let Some(pos) = lower[from..].find(marker) {
                let abs = from + pos;
                if let Some((path, dynamic)) = extract_call_first_string(code, abs, marker)
                    && !dynamic
                {
                    push_path(&path);
                }
                from = abs + marker.len();
            }
        }
        let mut from = 0usize;
        while let Some(pos) = lower[from..].find("open(") {
            let abs = from + pos;
            if let Some((path, dynamic, write)) = parse_open_call(code, &lower, abs)
                && write
                && !dynamic
            {
                push_path(&path);
            }
            from = abs + 5;
        }
        for marker in [".write_text(", ".write_bytes("] {
            let mut from = 0usize;
            while let Some(pos) = lower[from..].find(marker) {
                let abs = from + pos;
                let line_start = code[..abs].rfind('\n').map(|n| n + 1).unwrap_or(0);
                if let Some(path) = extract_string_literals(&code[line_start..abs]).last() {
                    push_path(path);
                }
                from = abs + marker.len();
            }
        }
    } else if matches!(lang, "javascript" | "js" | "node" | "typescript" | "ts") {
        for marker in ["writefilesync(", "writefile(", "appendsync(", "appendfile("] {
            let mut from = 0usize;
            while let Some(pos) = lower[from..].find(marker) {
                let abs = from + pos;
                if let Some((path, dynamic)) = path_arg_from_snippet(&code[abs..], marker)
                    && !dynamic
                {
                    push_path(&path);
                }
                from = abs + marker.len();
            }
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

fn analyze_python(code: &str, lower: &str, ctx: &GuardContext, decision: &mut Decision) {
    // Bridge helpers exposed to Code Mode Python.
    analyze_vexo_calls(code, lower, ctx, decision);
    analyze_write_then_run(code, lower, ctx, decision);

    // Direct shell-outs bypass the Rust bridge; they need confirmation or block.
    let shellout_markers = [
        "subprocess.",
        "os.system",
        "os.popen",
        "os.exec",
        "os.spawn",
        "pty.spawn",
    ];
    for marker in shellout_markers {
        if lower.contains(marker) {
            if let Some((lit, _)) = literal_after(code, marker)
                && !lit.trim().is_empty()
            {
                let decision_lit = analyze::classify_command(&lit, ctx);
                merge(decision, &decision_lit);
            }
            decision.bump(
                Verdict::Confirm,
                "code_direct_shellout",
                format!("Python code bypasses guarded shell bridge with {marker}"),
            );
        }
    }
    if lower.contains("__import__(") || lower.contains("importlib.") {
        decision.bump(
            Verdict::Confirm,
            "code_dynamic_import",
            "Python code uses dynamic imports",
        );
    }
    if (lower.contains("getattr(") || lower.contains("__dict__") || lower.contains("globals("))
        && lower.contains("vexo")
    {
        decision.bump(
            Verdict::Confirm,
            "code_dynamic_bridge",
            "Python code accesses the bridge dynamically",
        );
    }
    if lower.contains("eval(") || lower.contains("exec(") || lower.contains("compile(") {
        decision.bump(
            Verdict::Confirm,
            "code_dynamic_exec",
            "Python code evaluates dynamic code",
        );
    }

    // shutil.rmtree
    let mut search_from = 0usize;
    while let Some(pos) = lower[search_from..].find("shutil.rmtree") {
        let abs_pos = search_from + pos;
        let target = extract_call_first_string(code, abs_pos, "shutil.rmtree");
        match target {
            Some((path, dynamic)) if !dynamic && !path.is_empty() => {
                check_code_delete(&path, true, ctx, decision);
            }
            _ => {
                decision.bump(
                    Verdict::Confirm,
                    "code_dynamic_delete",
                    "shutil.rmtree target is dynamic",
                );
            }
        }
        search_from = abs_pos + 12;
    }

    // os.remove/unlink/rmdir/rename/replace/chmod/chown/mkdir/makedirs
    let os_markers = [
        "os.remove",
        "os.unlink",
        "os.rmdir",
        "os.rename",
        "os.replace",
        "os.chmod",
        "os.chown",
        "os.mkdir",
        "os.makedirs",
    ];
    for marker in os_markers {
        let mut search_from = 0usize;
        while let Some(pos) = lower[search_from..].find(marker) {
            let abs_pos = search_from + pos;
            let recursive = marker == "os.makedirs";
            match extract_call_first_string(code, abs_pos, marker) {
                Some((path, dynamic)) if !dynamic && !path.is_empty() => {
                    if matches!(marker, "os.remove" | "os.unlink" | "os.rmdir") {
                        check_code_delete(&path, false, ctx, decision);
                    } else {
                        check_code_write(&path, ctx, decision);
                    }
                }
                _ => {
                    decision.bump(
                        Verdict::Confirm,
                        "code_dynamic_fs",
                        format!("{marker} target is dynamic"),
                    );
                }
            }
            let _ = recursive;
            search_from = abs_pos + marker.len();
        }
    }

    // open(...) writes and reads
    let bytes = code.as_bytes();
    let lower_bytes = lower.as_bytes();
    let mut search_from = 0usize;
    while let Some(pos) = lower[search_from..].find("open(") {
        let abs_pos = search_from + pos;
        // Skip vexo.open? None in SDK; check word boundary.
        if abs_pos > 0 && (bytes[abs_pos - 1].is_ascii_alphanumeric() || bytes[abs_pos - 1] == b'_')
        {
            search_from = abs_pos + 5;
            continue;
        }
        if let Some((path, dynamic, write)) = parse_open_call(code, lower, abs_pos) {
            if write {
                if dynamic || path.is_empty() {
                    decision.bump(
                        Verdict::Confirm,
                        "code_dynamic_write",
                        "open() writes to a dynamic path",
                    );
                } else {
                    check_code_write(&path, ctx, decision);
                }
            } else if !dynamic && !path.is_empty() {
                check_code_read_secret(&path, ctx, decision);
            }
        }
        search_from = abs_pos + 5;
        let _ = lower_bytes;
    }

    // pathlib mutation methods
    let path_methods = [".write_text(", ".write_bytes(", ".unlink(", ".rmdir("];
    for marker in path_methods {
        let mut search_from = 0usize;
        while let Some(pos) = lower[search_from..].find(marker) {
            let abs_pos = search_from + pos;
            let prefix = &code[..abs_pos];
            let line_start = prefix.rfind('\n').map(|n| n + 1).unwrap_or(0);
            let line = &code[line_start..abs_pos];
            let lits = extract_string_literals(line);
            if let Some(path) = lits.last() {
                if marker == ".unlink(" || marker == ".rmdir(" {
                    check_code_delete(path, false, ctx, decision);
                } else {
                    check_code_write(path, ctx, decision);
                }
            } else {
                decision.bump(
                    Verdict::Confirm,
                    "code_dynamic_path_method",
                    format!("pathlib {marker} target is dynamic"),
                );
            }
            search_from = abs_pos + marker.len();
        }
    }
    for marker in [".read_text(", ".read_bytes("] {
        let mut search_from = 0usize;
        while let Some(pos) = lower[search_from..].find(marker) {
            let abs_pos = search_from + pos;
            let line_start = code[..abs_pos].rfind('\n').map(|n| n + 1).unwrap_or(0);
            let line = &code[line_start..abs_pos];
            if let Some(path) = extract_string_literals(line).last() {
                check_code_read_secret(path, ctx, decision);
            }
            search_from = abs_pos + marker.len();
        }
    }

    // ctypes/network exfil
    if lower.contains("ctypes") {
        decision.bump(
            Verdict::Confirm,
            "code_native_interop",
            "Python code uses ctypes",
        );
    }
    analyze_network_exfil(code, lower, ctx, decision);
    analyze_embedded_strings(code, lower, ctx, decision);
}

fn analyze_vexo_calls(code: &str, lower: &str, ctx: &GuardContext, decision: &mut Decision) {
    for call in ["vexo.run_shell", ".run_shell(", "run_shell("] {
        let mut search_from = 0usize;
        while let Some(pos) = lower[search_from..].find(call) {
            let abs_pos = search_from + pos;
            // Avoid double counting the same call due to overlapping markers.
            if call == "run_shell(" && abs_pos >= 9 && &lower[abs_pos - 9..abs_pos] == "vexo.run_" {
                search_from = abs_pos + call.len();
                continue;
            }
            let after = &code[abs_pos + call.len()..];
            let arguments = after.split(')').next().unwrap_or("").to_string();
            let lits = extract_string_literals(&arguments);
            if let Some(cmd) = lits.first() {
                let dynamic = arguments.contains('+')
                    || arguments.contains('%')
                    || arguments.contains('{')
                    || arguments.contains("format(");
                if dynamic {
                    decision.bump(
                        Verdict::Confirm,
                        "code_dynamic_shell",
                        "vexo.run_shell receives dynamically built command",
                    );
                } else {
                    let d = analyze::classify_command(cmd, ctx);
                    merge(decision, &d);
                }
            } else {
                decision.bump(
                    Verdict::Confirm,
                    "code_dynamic_shell",
                    "vexo.run_shell receives a non-literal command",
                );
            }
            search_from = abs_pos + call.len();
        }
    }
    for call in ["vexo.edit_file", "vexo.write_file", "vexo.patch_config"] {
        let mut search_from = 0usize;
        while let Some(pos) = lower[search_from..].find(call) {
            let abs_pos = search_from + pos;
            let after = &code[abs_pos + call.len()..];
            let arguments = after.split(')').next().unwrap_or("").to_string();
            let lits = extract_string_literals(&arguments);
            if let Some(path) = lits.first() {
                let dynamic = arguments.contains('+')
                    || arguments.contains('%')
                    || arguments.contains('{')
                    || arguments.contains("format(");
                if dynamic {
                    decision.bump(
                        Verdict::Confirm,
                        "code_dynamic_edit",
                        format!("{call} target is dynamic"),
                    );
                } else {
                    check_code_write(path, ctx, decision);
                }
            } else {
                decision.bump(
                    Verdict::Confirm,
                    "code_dynamic_edit",
                    format!("{call} target is dynamic"),
                );
            }
            search_from = abs_pos + call.len();
        }
    }
    for call in ["vexo.read_file"] {
        let mut search_from = 0usize;
        while let Some(pos) = lower[search_from..].find(call) {
            let abs_pos = search_from + pos;
            let after = &code[abs_pos + call.len()..];
            let arguments = after.split(')').next().unwrap_or("").to_string();
            let lits = extract_string_literals(&arguments);
            if let Some(path) = lits.first() {
                check_code_read_secret(path, ctx, decision);
            }
            search_from = abs_pos + call.len();
        }
    }
}

fn analyze_write_then_run(code: &str, lower: &str, ctx: &GuardContext, decision: &mut Decision) {
    let written = written_paths("python", code, ctx);
    if written.is_empty() {
        return;
    }
    // Find literal run_shell commands and see if they execute any path
    // written earlier in the same source file.
    let mut from = 0usize;
    while let Some(pos) = lower[from..].find("run_shell") {
        let abs = from + pos;
        let after = &code[abs..];
        let snippet = after.split(')').next().unwrap_or("").to_string();
        for lit in extract_string_literals(&snippet) {
            for token in lit.split_whitespace() {
                for path in &written {
                    if token == path
                        || path.ends_with(token.trim_matches(['"', '\'']))
                        || token.ends_with(&path[path.rfind('/').map(|n| n + 1).unwrap_or(0)..])
                    {
                        decision.bump(
                            Verdict::Confirm,
                            "code_write_then_run",
                            format!("code writes {} and then executes it", path),
                        );
                    }
                }
            }
        }
        from = abs + 9;
    }
}

fn analyze_javascript(code: &str, lower: &str, ctx: &GuardContext, decision: &mut Decision) {
    analyze_write_then_run_js(code, lower, ctx, decision);
    let shell_markers = [
        "child_process",
        "execsync",
        "exec(",
        "spawnsync",
        "spawn(",
        "fork(",
    ];
    for marker in shell_markers {
        if lower.contains(marker) {
            if let Some((lit, _)) = literal_after(code, marker)
                && !lit.trim().is_empty()
            {
                let d = analyze::classify_command(&lit, ctx);
                merge(decision, &d);
            }
            decision.bump(
                Verdict::Confirm,
                "code_direct_shellout",
                format!("JavaScript code executes a shell/process via {marker}"),
            );
        }
    }
    if lower.contains("eval(") || lower.contains("new function(") {
        decision.bump(
            Verdict::Confirm,
            "code_dynamic_exec",
            "JavaScript code evaluates dynamic code",
        );
    }
    let delete_markers = ["rmsync(", "rm(", "unlinksync(", "unlink(", "rmdirsync("];
    for marker in delete_markers {
        if lower.contains(marker) {
            match path_arg_from_snippet(code, marker) {
                Some((path, dynamic)) if !dynamic && !path.is_empty() => {
                    check_code_delete(&path, marker == "rmsync(" || marker == "rm(", ctx, decision);
                }
                _ => {
                    decision.bump(
                        Verdict::Confirm,
                        "code_dynamic_delete",
                        format!("JavaScript {marker} target is dynamic"),
                    );
                }
            }
        }
    }
    let write_markers = ["writefilesync(", "writefile(", "appendsync(", "appendfile("];
    for marker in write_markers {
        if lower.contains(marker) {
            match path_arg_from_snippet(code, marker) {
                Some((path, dynamic)) if !dynamic && !path.is_empty() => {
                    check_code_write(&path, ctx, decision);
                }
                _ => {
                    decision.bump(
                        Verdict::Confirm,
                        "code_dynamic_write",
                        format!("JavaScript {marker} target is dynamic"),
                    );
                }
            }
        }
    }
    analyze_network_exfil(code, lower, ctx, decision);
    analyze_embedded_strings(code, lower, ctx, decision);
}

fn analyze_write_then_run_js(code: &str, lower: &str, ctx: &GuardContext, decision: &mut Decision) {
    let written = written_paths("javascript", code, ctx);
    if written.is_empty() {
        return;
    }
    for marker in ["execsync", "exec(", "spawnsync", "spawn("] {
        let mut from = 0usize;
        while let Some(pos) = lower[from..].find(marker) {
            let abs = from + pos;
            let after = &code[abs..];
            let snippet = after.split(')').next().unwrap_or("").to_string();
            for lit in extract_string_literals(&snippet) {
                for token in lit.split_whitespace() {
                    for path in &written {
                        if token == path || path.ends_with(token.trim_matches(['"', '\''])) {
                            decision.bump(
                                Verdict::Confirm,
                                "code_write_then_run",
                                format!("code writes {} and then executes it", path),
                            );
                        }
                    }
                }
            }
            from = abs + marker.len();
        }
    }
}

fn analyze_script_language(
    code: &str,
    lower: &str,
    ctx: &GuardContext,
    decision: &mut Decision,
    lang: &str,
) {
    let _ = written_paths(lang, code, ctx);
    let shell_markers = ["system(", "exec(", "shell_exec(", "`", "backticks("];
    for marker in shell_markers {
        if lower.contains(marker) {
            if let Some((lit, _)) = literal_after(code, marker)
                && !lit.trim().is_empty()
            {
                let d = analyze::classify_command(&lit, ctx);
                merge(decision, &d);
            }
            decision.bump(
                Verdict::Confirm,
                "code_direct_shellout",
                format!("{lang} code invokes a shell interpreter directly"),
            );
        }
    }
    let file_delete = ["rmtree", "fileutils.rm", "file.delete", "unlink("];
    for marker in file_delete {
        if lower.contains(marker) {
            match path_arg_from_snippet(code, marker) {
                Some((path, dynamic)) if !dynamic && !path.is_empty() => {
                    check_code_delete(&path, marker == "rmtree", ctx, decision);
                }
                _ => {
                    decision.bump(
                        Verdict::Confirm,
                        "code_dynamic_delete",
                        format!("{lang} {marker} target is dynamic"),
                    );
                }
            }
        }
    }
    let file_write = ["file.write", "file.open(", "fopen(", "writefile"];
    for marker in file_write {
        if lower.contains(marker)
            && let Some((path, dynamic)) = path_arg_from_snippet(code, marker)
        {
            if dynamic || path.is_empty() {
                decision.bump(
                    Verdict::Confirm,
                    "code_dynamic_write",
                    format!("{lang} {marker} target is dynamic"),
                );
            } else {
                check_code_write(&path, ctx, decision);
            }
        }
    }
    analyze_network_exfil(code, lower, ctx, decision);
    analyze_embedded_strings(code, lower, ctx, decision);
}

fn analyze_generic(code: &str, lower: &str, ctx: &GuardContext, decision: &mut Decision) {
    if lower.contains("subprocess") || lower.contains("os.system") || lower.contains("system(") {
        decision.bump(
            Verdict::Confirm,
            "code_direct_shellout",
            "embedded code invokes shell commands",
        );
    }
    analyze_embedded_strings(code, lower, ctx, decision);
}

fn analyze_network_exfil(code: &str, lower: &str, ctx: &GuardContext, decision: &mut Decision) {
    let network = [
        "requests.post",
        "requests.put",
        "urllib.request",
        "urlopen(",
        "http.client",
        "httpx.",
        "socket.",
        "fetch(",
        "axios.",
    ];
    if !network.iter().any(|m| lower.contains(m)) {
        return;
    }
    let lits = extract_string_literals(code);
    for lit in lits {
        if (lit.contains("/.ssh/id_") || lit.contains("/.aws/credentials") || lit == "/etc/shadow")
            && !resolve_code_path(&lit, ctx).unknown
        {
            decision.bump(
                Verdict::Confirm,
                "code_secret_exfil",
                format!("network code references secret path {lit}"),
            );
        }
    }
}

fn analyze_embedded_strings(code: &str, lower: &str, ctx: &GuardContext, decision: &mut Decision) {
    // Analyze command-like string literals in code that invokes a shell/bridge.
    if !(lower.contains("system")
        || lower.contains("exec")
        || lower.contains("popen")
        || lower.contains("run_shell")
        || lower.contains("spawn")
        || lower.contains("subprocess"))
    {
        return;
    }
    for lit in extract_string_literals(code) {
        let trimmed = lit.trim();
        if trimmed.is_empty() || trimmed.len() > 2048 {
            continue;
        }
        let d = analyze::classify_command(trimmed, ctx);
        if d.verdict > Verdict::Allow {
            merge(decision, &d);
        }
    }
}

fn extract_call_first_string(code: &str, abs_pos: usize, marker: &str) -> Option<(String, bool)> {
    let _ = marker;
    let rest = &code[abs_pos..];
    let open = rest.find('(')?;
    let after = &rest[open + 1..];
    let end = after
        .find(')')
        .map(|n| n.min(400))
        .unwrap_or(after.len().min(400));
    let snippet = &after[..end];
    let lits = extract_string_literals(snippet);
    if let Some(first) = lits.first() {
        let dynamic = snippet.contains('+')
            || snippet.contains('%')
            || snippet.contains('{')
            || snippet.contains("format(");
        Some((first.clone(), dynamic))
    } else {
        Some((String::new(), true))
    }
}

fn parse_open_call(code: &str, lower: &str, abs_pos: usize) -> Option<(String, bool, bool)> {
    let rest = &code[abs_pos..];
    let open = rest.find('(')?;
    let after = &rest[open + 1..];
    let mut depth = 1usize;
    let mut approx_end = after.len().min(500);
    for (idx, ch) in after.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    approx_end = idx;
                    break;
                }
            }
            _ => {}
        }
    }
    let snippet = &after[..approx_end];
    let lits = extract_string_literals(snippet);
    let path = lits.first().cloned().unwrap_or_default();
    let dynamic_path = path.is_empty()
        || snippet.split(',').next().is_some_and(|a| {
            a.contains('+') || a.contains('%') || a.contains('{') || a.contains("format(")
        });
    let mut write = false;
    for lit in lits.iter().skip(1) {
        if lit.chars().any(|c| matches!(c, 'w' | 'a' | 'x' | '+'))
            && (lit.contains('w') || lit.contains('a') || lit.contains('x') || lit.contains('+'))
        {
            write = true;
        }
    }
    // Keyword mode='w' may be first literal if path is variable; if second
    // literal absent and snippet has `'w'`, it still catches mode.
    if !write
        && (snippet.contains("'w'")
            || snippet.contains("\"w\"")
            || snippet.contains("'a'")
            || snippet.contains("\"a\""))
    {
        write = true;
    }
    let _ = lower;
    Some((path, dynamic_path, write))
}
