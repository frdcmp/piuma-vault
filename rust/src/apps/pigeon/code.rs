//! A one-time code in a message (a sign-in code, an OTP, a PIN), so its push can offer to copy
//! it. Found by rule, no model: a word that says "code" and, near it, a number that looks like
//! one (4 to 8 digits standing alone, or two threes: "123 456", "123-456"). A year, an amount, a
//! date, a time, a phone number and a number in a link are not codes.

/// Words that say a message carries a code, whole and lowercase.
const WORDS: &[&str] = &["code", "codes", "otp", "passcode", "password", "pin", "codice", "código", "codigo", "clave", "kode"];
/// The same in scripts written without spaces (Thai, Chinese, Japanese, Korean): anywhere.
const MARKS: &[&str] = &["รหัส", "验证码", "驗證碼", "校验码", "認証", "コード", "인증"];
/// How far from such a word the number may stand, in characters.
const NEAR: usize = 120;

/// The code a message carries, digits only ("123-456" is `123456`): the number nearest to a
/// word that says so. None when nothing says it's a code.
pub fn find(text: &str) -> Option<String> {
    let c: Vec<char> = text.to_lowercase().chars().collect();
    let said = said(&c);
    numbers(&c)
        .into_iter()
        .filter_map(|(at, end, code)| {
            let far = said.iter().map(|&(s, e)| if at >= e { at - e } else { s.saturating_sub(end) }).min()?;
            (far <= NEAR).then_some((far, at, code))
        })
        .min_by_key(|&(far, at, _)| (far, at))
        .map(|(_, _, code)| code)
}

/// Where the text says "code": each word's start and end.
fn said(c: &[char]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_alphabetic() {
            i += 1;
            continue;
        }
        let start = i;
        while i < c.len() && c[i].is_alphabetic() {
            i += 1;
        }
        let word: String = c[start..i].iter().collect();
        if WORDS.contains(&word.as_str()) {
            out.push((start, i));
        }
    }
    for mark in MARKS {
        let m: Vec<char> = mark.chars().collect();
        out.extend(c.windows(m.len()).enumerate().filter(|(_, w)| *w == m.as_slice()).map(|(at, _)| (at, at + m.len())));
    }
    out
}

/// The numbers that look like a code: start, end, digits.
fn numbers(c: &[char]) -> Vec<(usize, usize, String)> {
    let mut runs = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < c.len() && c[i].is_ascii_digit() {
            i += 1;
        }
        runs.push((start, i));
    }
    let digits = |s: usize, e: usize| c[s..e].iter().collect::<String>();
    let mut out = Vec::new();
    let mut r = 0;
    while r < runs.len() {
        let (s, e) = runs[r];
        // two threes: "123 456", "123-456"
        if let Some(&(s2, e2)) = runs.get(r + 1) {
            if e - s == 3 && e2 - s2 == 3 && s2 == e + 1 && matches!(c[e], ' ' | '-') && alone(c, s, e2) {
                out.push((s, e2, digits(s, e) + &digits(s2, e2)));
                r += 2;
                continue;
            }
        }
        let code = digits(s, e);
        let year = code.len() == 4 && matches!(code.parse::<u32>(), Ok(1900..=2099));
        if (4..=8).contains(&code.len()) && !year && alone(c, s, e) {
            out.push((s, e, code));
        }
        r += 1;
    }
    out
}

/// Whether the number at `s..e` stands alone: not part of a word, an amount, a link or a longer
/// number written in groups.
fn alone(c: &[char], s: usize, e: usize) -> bool {
    let at = |i: Option<usize>| i.and_then(|i| c.get(i)).copied();
    let (before, before2) = (at(s.checked_sub(1)), at(s.checked_sub(2)));
    let (after, after2) = (at(Some(e)), at(Some(e + 1)));
    let is = |x: Option<char>, set: &str| x.is_some_and(|x| set.contains(x));
    let digit = |x: Option<char>| x.is_some_and(|x| x.is_ascii_digit());
    let letter = |x: Option<char>| x.is_some_and(|x| x.is_ascii_alphabetic());
    // in a word or a reference ("ab4094"), an amount, a phone number, a ticket, a link
    if letter(before) || letter(after) || is(before, "+#$€£฿¥/=_&?@") || is(after, "%$€£฿¥/=_&@-") {
        return false;
    }
    // one group of a longer number: a date, a time, a decimal, a phone or card number
    !(is(before, " .,:-") && digit(before2)) && !(is(after, " .,:") && digit(after2))
}

#[cfg(test)]
mod tests {
    use super::find;

    #[test]
    fn finds_the_code() {
        for (text, code) in [
            ("Your sign-in code 🔑 Type this code into the sign-in page. To finish signing in, enter the 6-digit code below. 733981 It expires in 10 minutes.", "733981"),
            ("G-123456 is your verification code.", "123456"),
            ("Your code: 123-456. Don't share it.", "123456"),
            ("Use 482 913 as your login code", "482913"),
            ("รหัส OTP ของคุณคือ 482913 ใช้ได้ภายใน 5 นาที", "482913"),
            ("您的验证码是123456，5分钟内有效", "123456"),
            ("Il tuo codice di verifica è 90431", "90431"),
            ("The gate code is 4821, see you at 8", "4821"),
            ("Ref 558210. Your code is 904312.", "904312"),
        ] {
            assert_eq!(find(text).as_deref(), Some(code), "{text}");
        }
    }

    #[test]
    fn leaves_the_rest() {
        let far = format!("Your code is on the way. {} 123456", "word ".repeat(40));
        for text in [
            "I paid 4500 yesterday",
            "The promo code is on the page. Total 1,250.00 on 2026-11-30 at 19:30",
            "Order ab4094: the code comes later",
            "Code of conduct, updated 2026",
            "Enter the code at https://example.com/t/482913/open?id=771204",
            "Code sent. Call +39 333 1234567 or 081 234 5678 if it doesn't come",
            "Pin this: the card ends 1234 5678 9012 3456",
            far.as_str(),
        ] {
            assert_eq!(find(text), None, "{text}");
        }
    }
}
