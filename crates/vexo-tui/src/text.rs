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
