//! Datas de cookies (`Expires=`), pelo algoritmo tolerante da RFC 6265 §5.1.1:
//! aceita `Wed, 21 Oct 2026 07:28:00 GMT`, `Wednesday, 21-Oct-26 07:28:00 GMT`,
//! `Wed Oct 21 07:28:00 2026` e variacoes.

/// Segundos Unix, ou `None` se a data e invalida.
pub fn parse_cookie_date(s: &str) -> Option<i64> {
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    let is_delim =
        |c: char| c == '\t' || (' '..='/').contains(&c) || (';'..='@').contains(&c) || ('['..='`').contains(&c) || ('{'..='~').contains(&c);
    for tok in s.split(is_delim).filter(|t| !t.is_empty()) {
        if time.is_none() {
            if let Some(t) = parse_time(tok) {
                time = Some(t);
                continue;
            }
        }
        if day.is_none() {
            if let Some(d) = leading_digits(tok, 1, 2) {
                day = Some(d);
                continue;
            }
        }
        if month.is_none() {
            if let Some(m) = parse_month(tok) {
                month = Some(m);
                continue;
            }
        }
        if year.is_none() {
            if let Some(y) = leading_digits(tok, 2, 4) {
                year = Some(y);
                continue;
            }
        }
    }
    let (h, mi, sec) = time?;
    let (d, m, mut y) = (day?, month?, year?);
    if (70..=99).contains(&y) {
        y += 1900;
    } else if y <= 69 {
        y += 2000;
    }
    if !(1..=31).contains(&d) || y < 1601 || h > 23 || mi > 59 || sec > 59 {
        return None;
    }
    if d > days_in_month(y, m) {
        return None;
    }
    Some(days_from_civil(y as i64, m, d) * 86400 + (h * 3600 + mi * 60 + sec) as i64)
}

fn leading_digits(tok: &str, min: usize, max: usize) -> Option<u32> {
    let n = tok.bytes().take_while(u8::is_ascii_digit).count();
    if n < min || n > max {
        return None;
    }
    tok[..n].parse().ok()
}

fn parse_time(tok: &str) -> Option<(u32, u32, u32)> {
    let mut it = tok.splitn(3, ':');
    let h = leading_digits(it.next()?, 1, 2)?;
    let m = leading_digits(it.next()?, 1, 2)?;
    let s = leading_digits(it.next()?, 1, 2)?;
    Some((h, m, s))
}

fn parse_month(tok: &str) -> Option<u32> {
    if tok.len() < 3 {
        return None;
    }
    const M: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let p = &tok.as_bytes()[..3];
    M.iter().position(|m| m.as_bytes().eq_ignore_ascii_case(p)).map(|i| i as u32 + 1)
}

fn days_in_month(y: u32, m: u32) -> u32 {
    match m {
        2 if (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Dias desde 1970-01-01 (algoritmo de Howard Hinnant).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(parse_cookie_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(parse_cookie_date("Wed, 21 Oct 2015 07:28:00 GMT"), Some(1445412480));
        assert_eq!(parse_cookie_date("Wednesday, 21-Oct-15 07:28:00 GMT"), Some(1445412480));
        assert_eq!(parse_cookie_date("Wed Oct 21 07:28:00 2015"), Some(1445412480));
        assert_eq!(parse_cookie_date("29 Feb 2024 12:00:00"), Some(1709208000));
        assert_eq!(parse_cookie_date("30 Feb 2024 12:00:00"), None);
        assert_eq!(parse_cookie_date("lixo"), None);
    }
}
