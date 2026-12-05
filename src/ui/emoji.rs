//! Emoji in text. The bundled DejaVu has plain black-and-white glyphs for many
//! emoji (⚔ ✨ ⚡ ⚠…), and whatever it lacks falls back to some system font, so
//! emoji come out mixed. `ranges` finds them so text can give them the bundled
//! Twemoji font (`FONT`) as a highlight.

use std::ops::Range;

/// Bundled (assets/fonts/TwemojiMozilla.ttf, a COLR font), so emoji look the
/// same everywhere; vendored gpui draws it in color on every platform.
pub const FONT: &str = "Twemoji Mozilla";

const VS16: char = '\u{FE0F}';
const ZWJ: char = '\u{200D}';
const KEYCAP: char = '\u{20E3}';

/// Byte ranges of the emoji in `text`, sequences (ZWJ, skin tones, flags,
/// keycaps) kept whole and neighbours merged.
pub fn ranges(text: &str) -> Vec<Range<usize>> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (start, c) = chars[i];
        let next = chars.get(i + 1).map(|&(_, c)| c);
        let keycap = matches!(c, '0'..='9' | '#' | '*')
            && next == Some(VS16)
            && chars.get(i + 2).map(|&(_, c)| c) == Some(KEYCAP);
        if !(keycap || presented(c) || (pictographic(c) && next == Some(VS16))) {
            i += 1;
            continue;
        }
        i += 1;
        while let Some(&(_, c)) = chars.get(i) {
            let joined = chars[i - 1].1 == ZWJ;
            if c == VS16 || c == ZWJ || c == KEYCAP || modifier(c) || tag(c) || (joined && pictographic(c)) {
                i += 1;
            } else {
                break;
            }
        }
        let end = chars.get(i).map_or(text.len(), |&(at, _)| at);
        match out.last_mut() {
            Some(last) if last.end == start => last.end = end,
            _ => out.push(start..end),
        }
    }
    out
}

/// Shown as emoji even without U+FE0F.
fn presented(c: char) -> bool {
    let c = c as u32;
    (0x1F000..=0x1FAFF).contains(&c) && !modifier(char::from_u32(c).unwrap_or(' '))
        || matches!(
            c,
            0x231A..=0x231B
                | 0x23E9..=0x23EC
                | 0x23F0
                | 0x23F3
                | 0x25FD..=0x25FE
                | 0x2614..=0x2615
                | 0x2648..=0x2653
                | 0x267F
                | 0x2693
                | 0x26A1
                | 0x26AA..=0x26AB
                | 0x26BD..=0x26BE
                | 0x26C4..=0x26C5
                | 0x26CE
                | 0x26D4
                | 0x26EA
                | 0x26F2..=0x26F3
                | 0x26F5
                | 0x26FA
                | 0x26FD
                | 0x2705
                | 0x270A..=0x270B
                | 0x2728
                | 0x274C
                | 0x274E
                | 0x2753..=0x2755
                | 0x2757
                | 0x2795..=0x2797
                | 0x27B0
                | 0x27BF
                | 0x2B1B..=0x2B1C
                | 0x2B50
                | 0x2B55
        )
}

/// May be shown as emoji (with U+FE0F after it).
fn pictographic(c: char) -> bool {
    presented(c)
        || matches!(
            c as u32,
            0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x21AA | 0x2300..=0x23FF
                | 0x24C2 | 0x25AA..=0x25FE | 0x2600..=0x27BF | 0x2934..=0x2935 | 0x2B00..=0x2BFF
                | 0x3030 | 0x303D | 0x3297 | 0x3299
        )
}

/// Skin tones.
fn modifier(c: char) -> bool {
    ('\u{1F3FB}'..='\u{1F3FF}').contains(&c)
}

/// Subdivision flag tags (🏴󠁧󠁢󠁳󠁣󠁴󠁿).
fn tag(c: char) -> bool {
    ('\u{E0020}'..='\u{E007F}').contains(&c)
}

#[cfg(test)]
mod tests {
    use super::ranges;

    fn found(text: &str) -> Vec<&str> {
        ranges(text).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn finds_emoji() {
        assert_eq!(found("⚔️ Бій 🔥 і ✨"), ["⚔️", "🔥", "✨"]);
        assert_eq!(found("plain ⚔ text — © 2026 1. →"), Vec::<&str>::new());
        assert_eq!(found("👨‍👩‍👧 👍🏽 🇺🇦 1️⃣"), ["👨‍👩‍👧", "👍🏽", "🇺🇦", "1️⃣"]);
        assert_eq!(found("🔥🔥x"), ["🔥🔥"]);
    }
}
