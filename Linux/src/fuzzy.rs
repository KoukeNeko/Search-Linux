//! Typos in the address field, as the Mac app's Fuzzy.swift: a word with a letter wrong,
//! missing or swapped still finds what it meant. Only a fallback, ranked below exact matches.

/// Some(true) if every word is in `text` as typed, Some(false) if one needed a typo forgiven,
/// None if one isn't there. Both lowercased.
pub fn matches(typed: &[&str], text: &str) -> Option<bool> {
    let mut exact = true;
    for word in typed {
        if !text.contains(word) {
            if !nearly(word.as_bytes(), text.as_bytes()) {
                return None;
            }
            exact = false;
        }
    }
    Some(exact)
}

/// "dwn" for downloads: the letters in order, starting with the first.
pub fn abbreviates(typed: &str, word: &str) -> bool {
    let (mut t, mut w) = (typed.chars(), word.chars());
    if t.next().is_none() || typed.chars().next() != w.next() {
        return false;
    }
    let mut want = t.next();
    for letter in w {
        if Some(letter) == want {
            want = t.next();
        }
    }
    want.is_none()
}

/// Letters and digits, and anything outside ASCII.
fn in_word(byte: u8) -> bool {
    byte >= 0x80 || byte.is_ascii_digit() || byte.is_ascii_lowercase()
}

/// Whether a word in `text` starts with `typed`, allowing one typo, or two in long words.
/// None under four letters, where a guess is noise.
pub fn nearly(typed: &[u8], text: &[u8]) -> bool {
    let allowed = match typed.len() {
        0..=3 => return false,
        4..=7 => 1,
        _ => 2,
    };
    let width = typed.len() + allowed + 1;
    let (mut before, mut above, mut row) = (vec![0usize; width], vec![0usize; width], vec![0usize; width]);
    let mut start = 0;
    while start < text.len() {
        if !in_word(text[start]) {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < text.len() && in_word(text[end]) {
            end += 1;
        }
        let word = &text[start..end];
        start = end;
        // People rarely get the first letter wrong, so require it (or a swap with the second).
        if word.len() < 2 || word.len() + allowed < typed.len() || !(word[0] == typed[0] || (word[0] == typed[1] && word[1] == typed[0])) {
            continue;
        }
        let columns = word.len().min(width - 1);
        for (j, cell) in above.iter_mut().enumerate().take(columns + 1) {
            *cell = j;
        }
        let mut far = false;
        for i in 1..=typed.len() {
            row[0] = i;
            let mut least = i;
            for j in 1..=columns {
                let mut best = (above[j] + 1).min(row[j - 1] + 1).min(above[j - 1] + usize::from(typed[i - 1] != word[j - 1]));
                if i > 1 && j > 1 && typed[i - 1] == word[j - 2] && typed[i - 2] == word[j - 1] {
                    best = best.min(before[j - 2] + 1);
                }
                row[j] = best;
                least = least.min(best);
            }
            if least > allowed {
                far = true;
                break;
            }
            // before ← above ← row, reusing the oldest for the next row.
            std::mem::swap(&mut before, &mut above);
            std::mem::swap(&mut above, &mut row);
        }
        if !far && above[1..=columns].iter().any(|&d| d <= allowed) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typos() {
        assert!(nearly(b"githbu", b"github.com/rust-lang"));
        assert!(nearly(b"downlaods", b"downloads"));
        assert!(nearly(b"wikpedia", b"en.wikipedia.org"));
        assert!(!nearly(b"gti", b"github"));
        assert!(!nearly(b"zebra", b"github.com"));
        assert_eq!(matches(&["rust", "githbu"], "github.com/rust-lang"), Some(false));
        assert_eq!(matches(&["rust"], "github.com/rust-lang"), Some(true));
        assert_eq!(matches(&["python"], "github.com/rust-lang"), None);
        assert!(abbreviates("dwn", "downloads"));
        assert!(!abbreviates("wdn", "downloads"));
    }
}
