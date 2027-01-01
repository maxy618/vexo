use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn str_width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

pub fn truncate_width(s: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    let clean = if s.bytes().any(|b| b < 0x20 || b == 0x7f) {
        sanitize_inline(s)
    } else {
        s.to_string()
    };
    let s = clean.as_str();
    if str_width(s) <= max_width {
        return s.to_string();
    }
    let ellipsis = "…";
    let budget = max_width.saturating_sub(UnicodeWidthStr::width(ellipsis));
    let mut out = String::new();
    let mut used = 0;
    for g in UnicodeSegmentation::graphemes(s, true) {
        let w = str_width(g);
        if used + w > budget {
            break;
        }
        out.push_str(g);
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
    sanitize_inline(s)
        .replace("**", "")
        .replace("__", "")
        .replace('`', "")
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

/// Window for an editable single-line field: keeps the caret visible and
/// returns the visible substring plus the caret's display column inside it.
pub fn line_window_with_cursor(text: &str, cursor: usize, width: usize) -> (String, usize) {
    if width == 0 {
        return (String::new(), 0);
    }
    let chars: Vec<char> = text.chars().collect();
    let cur = cursor.min(chars.len());
    let mut start = cur;
    let mut back_w = 0usize;
    while start > 0 {
        let cw = unicode_width::UnicodeWidthChar::width(chars[start - 1]).unwrap_or(0);
        if back_w + cw > width.saturating_sub(1) {
            break;
        }
        back_w += cw;
        start -= 1;
    }
    let mut out = String::new();
    let mut used = 0usize;
    let mut cursor_col = back_w;
    for (idx, &ch) in chars.iter().enumerate().skip(start) {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw > width {
            break;
        }
        if idx == cur {
            cursor_col = used;
        }
        out.push(ch);
        used += cw;
    }
    if cur == chars.len() {
        cursor_col = used;
    }
    (out, cursor_col.min(width))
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
    // A marquee only needs enough context to loop; capping avoids allocating
    // enormous repeated strings for pasted blobs or very long error lines.
    const MAX_SCROLL_COLS: usize = 480;
    let clean = if str_width(&clean) > MAX_SCROLL_COLS {
        truncate_width(&clean, MAX_SCROLL_COLS)
    } else {
        clean
    };
    const SEP: &str = "   ·   ";
    const SPEED: f32 = 7.0;
    const HOLD_SECS: f32 = 1.15;
    let speed = SPEED * (1.0 + (seed % 5) as f32 * 0.035);
    let cycle = format!("{clean}{SEP}");
    let cycle_w = str_width(&cycle).max(1);
    let hold_cols = HOLD_SECS as f64 * speed as f64;
    let period = cycle_w as f64 + hold_cols;
    let t = if time.is_finite() {
        (time.max(0.0) as f64) * speed as f64 % period
    } else {
        0.0
    };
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
    for g in UnicodeSegmentation::graphemes(s, true) {
        let w = str_width(g);
        if col < start_col {
            if w == 0 || col + w <= start_col {
                col += w;
                continue;
            }
            // A wide cluster straddles the requested start column; drop it
            // rather than emitting a broken grapheme half.
            col += w;
            continue;
        }
        if w == 0 {
            if !out.is_empty() {
                out.push_str(g);
            }
            continue;
        }
        if used + w > max_width {
            break;
        }
        out.push_str(g);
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
        let period = (cycle_w as f64 + 1.15 * 7.0) / 7.0;
        let repeat = marquee_view(text, 12, (period + 0.000001) as f32, 0);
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

    #[test]
    fn line_window_tracks_masked_and_unicode_cursor() {
        let (w, col) = line_window_with_cursor("abcdefghij", 10, 5);
        assert_eq!(w, "ghij");
        assert_eq!(col, 4);
        let (w2, col2) = line_window_with_cursor("abcdefghij", 1, 5);
        assert!(w2.starts_with("abcd"));
        assert_eq!(col2, 1);
        let (w3, col3) = line_window_with_cursor("模型名称worker", 8, 6);
        assert!(str_width(&w3) <= 6);
        assert!(col3 <= 6);
    }
}
