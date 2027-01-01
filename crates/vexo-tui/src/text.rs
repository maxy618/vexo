use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn str_width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

pub fn truncate_width(s: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if str_width(s) <= max_width {
        return s.to_string();
    }
    let ellipsis = "…";
    let budget = max_width.saturating_sub(UnicodeWidthStr::width(ellipsis));
    let mut out = String::new();
    let mut used = 0;
    for ch in s.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str(ellipsis);
    out
}

pub fn wrap_text(s: &str, max_width: usize) -> Vec<String> {
    if max_width == 0 {
        return vec![String::new()];
    }
    let mut out = Vec::new();
    for paragraph in s.lines() {
        if paragraph.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut cur_w = 0usize;
        for word in paragraph.split_whitespace() {
            let ww = str_width(word);
            if cur_w == 0 {
                if ww <= max_width {
                    current.push_str(word);
                    cur_w = ww;
                } else {
                    for ch in word.chars() {
                        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
                        if cur_w + cw > max_width {
                            out.push(std::mem::take(&mut current));
                            cur_w = 0;
                        }
                        current.push(ch);
                        cur_w += cw;
                    }
                }
            } else if cur_w + 1 + ww <= max_width {
                current.push(' ');
                current.push_str(word);
                cur_w += 1 + ww;
            } else {
                out.push(std::mem::take(&mut current));
                cur_w = 0;
                if ww <= max_width {
                    current.push_str(word);
                    cur_w = ww;
                } else {
                    for ch in word.chars() {
                        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
                        if cur_w + cw > max_width {
                            out.push(std::mem::take(&mut current));
                            cur_w = 0;
                        }
                        current.push(ch);
                        cur_w += cw;
                    }
                }
            }
        }
        out.push(current);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

pub fn ellipsis_frame(tick: u64) -> &'static str {
    match tick % 4 {
        0 => "",
        1 => ".",
        2 => "..",
        _ => "...",
    }
}

pub fn spinner_frame(tick: u64) -> &'static str {
    const FRAMES: [&str; 4] = ["·", "•", "●", "•"];
    FRAMES[(tick % 4) as usize]
}

pub fn progress_bar(done: usize, total: usize, width: usize) -> String {
    let w = width.max(4);
    if total == 0 {
        return "─".repeat(w);
    }
    let done = done.min(total);
    let exact = (done * w) / total;
    let rem = (done * w) % total;
    let mut out = String::with_capacity(w * 3);
    if done == total {
        out.push_str(&"━".repeat(w));
        return out;
    }
    let filled = exact;
    let partial = rem > 0 && filled < w;
    for _ in 0..filled {
        out.push('━');
    }
    if partial {
        out.push('╸');
    }
    let used = filled + usize::from(partial);
    for _ in used..w {
        out.push('─');
    }
    out
}

pub fn short_model_name(model: &str) -> String {
    let base = model.rsplit('/').next().unwrap_or(model);
    let stripped = base
        .strip_suffix(":free")
        .or_else(|| base.strip_suffix(":paid"))
        .unwrap_or(base);
    stripped.to_string()
}

pub fn clean_inline_markdown(s: &str) -> String {
    s.replace("**", "").replace("__", "").replace('`', "")
}

/// Strips ANSI escape sequences, control characters, and folds line breaks
/// into spaces so untrusted model/shell text cannot corrupt terminal cells.
pub fn sanitize_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            } else if chars.peek() == Some(&']') {
                chars.next();
                for c in chars.by_ref() {
                    if c == '\u{7}' || c == '\u{1b}' {
                        break;
                    }
                }
            }
            continue;
        }
        if ch == '\n' || ch == '\r' || ch == '\t' {
            out.push(' ');
        } else if !ch.is_control() {
            out.push(ch);
        }
    }
    out
}

/// Rough live token estimate for streaming reasoning blocks.
pub fn approx_tokens(s: &str) -> usize {
    let chars = s.chars().filter(|c| !c.is_whitespace()).count();
    chars.div_ceil(4)
}

/// Returns the visible slice of `text` for a single-line field. Text that fits
/// stays still; overflowing text circulates smoothly with a short pause at the
/// start of every cycle and a deterministic per-row phase.
pub fn marquee_view(text: &str, width: usize, time: f32, seed: u32) -> String {
    if width == 0 {
        return String::new();
    }
    let clean = sanitize_inline(text);
    if str_width(&clean) <= width {
        return clean;
    }
    const SEP: &str = "   ·   ";
    const SPEED: f32 = 7.0;
    const HOLD_SECS: f32 = 1.15;
    let speed = SPEED * (1.0 + (seed % 5) as f32 * 0.035);
    let cycle = format!("{clean}{SEP}");
    let cycle_w = str_width(&cycle).max(1);
    let hold_cols = HOLD_SECS * speed;
    let period = cycle_w as f32 + hold_cols;
    let t = (time.max(0.0) * speed) % period;
    let offset = if t < hold_cols {
        0
    } else {
        ((t - hold_cols).floor() as usize) % cycle_w
    };
    let repeated = format!("{cycle}{cycle}{cycle}");
    take_width_from_col(&repeated, offset, width)
}

fn take_width_from_col(s: &str, start_col: usize, max_width: usize) -> String {
    let mut out = String::new();
    let mut col = 0usize;
    let mut used = 0usize;
    for ch in s.chars() {
        let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if col < start_col {
            col += w;
            continue;
        }
        if w == 0 {
            if !out.is_empty() {
                out.push(ch);
            }
            continue;
        }
        if used + w > max_width {
            break;
        }
        out.push(ch);
        used += w;
        col += w;
        if used >= max_width {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_cyrillic_by_display_width() {
        let s = "Проверяет конфигурацию nginx";
        let cut = truncate_width(s, 16);
        assert!(str_width(&cut) <= 16);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn exposes_exact_ellipsis_cycle() {
        assert_eq!(ellipsis_frame(0), "");
        assert_eq!(ellipsis_frame(1), ".");
        assert_eq!(ellipsis_frame(2), "..");
        assert_eq!(ellipsis_frame(3), "...");
        assert_eq!(ellipsis_frame(4), "");
    }

    #[test]
    fn formats_todo_progress_bar_cleanly() {
        assert_eq!(progress_bar(0, 4, 6), "──────");
        assert_eq!(progress_bar(1, 4, 6), "━╸────");
        assert_eq!(progress_bar(2, 4, 6), "━━━───");
        assert_eq!(progress_bar(4, 4, 6), "━━━━━━");
    }

    #[test]
    fn sanitize_inline_removes_ansi_and_controls() {
        assert_eq!(
            sanitize_inline("ok\u{1b}[31mred\u{1b}[0m\nnext"),
            "okred next"
        );
        assert_eq!(sanitize_inline("a\u{1b}]0;title\u{7}b\tc"), "ab c");
    }

    #[test]
    fn approx_tokens_tracks_non_whitespace_length() {
        assert_eq!(approx_tokens(""), 0);
        assert_eq!(approx_tokens("abcd"), 1);
        assert_eq!(approx_tokens("abcdefgh ijkl"), 3);
    }

    #[test]
    fn marquee_keeps_fitting_text_static() {
        assert_eq!(marquee_view("short", 10, 0.0, 0), "short");
        assert_eq!(marquee_view("short", 10, 99.0, 7), "short");
    }

    #[test]
    fn marquee_circulates_overflow_by_display_width() {
        let text = "a very long todo item that never fits";
        let first = marquee_view(text, 12, 0.0, 0);
        assert_eq!(str_width(&first), 12);
        assert!(first.starts_with("a very long"));
        let later = marquee_view(text, 12, 4.0, 0);
        assert_ne!(first, later);
        assert_eq!(str_width(&later), 12);
        // Cycle repeats deterministically.
        let cycle_w = str_width(text) + str_width("   ·   ");
        let period = (cycle_w as f32 + 1.15 * 7.0) / 7.0;
        let repeat = marquee_view(text, 12, period, 0);
        assert_eq!(first, repeat);
    }

    #[test]
    fn marquee_handles_wide_unicode_without_overflow() {
        let text = "проверка超长文本проверка超长文本";
        for step in 0..40 {
            let view = marquee_view(text, 9, step as f32 * 0.37, 3);
            assert!(str_width(&view) <= 9, "width overflow: {view:?}");
        }
        let no_ctrl = marquee_view("bad\nline\u{1b}[31m", 6, 0.0, 0);
        assert!(!no_ctrl.contains('\n'));
        assert!(!no_ctrl.contains('\u{1b}'));
    }

    #[test]
    fn strips_model_provider_and_free_suffix() {
        assert_eq!(
            short_model_name("nvidia/nemotron-3.5-super-vl:free"),
            "nemotron-3.5-super-vl"
        );
        assert_eq!(short_model_name("qwen2.5:7b"), "qwen2.5:7b");
    }

    #[test]
    fn strips_inline_markdown_markers() {
        assert_eq!(
            clean_inline_markdown("**Guard**: `validate()` __ok__"),
            "Guard: validate() ok"
        );
    }
}
