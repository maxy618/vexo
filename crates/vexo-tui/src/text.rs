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
}
