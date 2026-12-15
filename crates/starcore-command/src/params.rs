//! NexusForever's `ParameterQueue` and parameter converters.

use std::collections::VecDeque;
use std::time::Duration;

/// The words of a command line, split on single spaces like NexusForever (`commandText.Split(' ')`): two spaces in a
/// row make an empty word. The words taken so far form the breadcrumb trail shown by the help.
#[derive(Debug)]
pub(crate) struct Params<'a> {
    words: VecDeque<&'a str>,
    taken: Vec<&'a str>,
}

impl<'a> Params<'a> {
    pub(crate) fn new(line: &'a str) -> Self {
        Self { words: line.split(' ').collect(), taken: Vec::new() }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub(crate) fn front(&self) -> Option<&'a str> {
        self.words.front().copied()
    }

    pub(crate) fn take(&mut self) -> Option<&'a str> {
        let word = self.words.pop_front()?;
        self.taken.push(word);
        Some(word)
    }

    /// The words taken so far, space-separated (`ParameterQueue.BreadcrumbTrail`).
    pub(crate) fn trail(&self) -> String {
        self.taken.join(" ")
    }

    /// `StringParameterConverter`: one word, or the words between double quotes (`"like this"`). An opening quote
    /// without a closing one takes every word left.
    pub(crate) fn text(&mut self) -> Option<String> {
        let first = self.take()?;
        let Some(mut word) = first.strip_prefix('"') else { return Some(first.to_owned()) };
        let mut text = String::new();
        loop {
            if let Some(last) = word.strip_suffix('"') {
                text.push_str(last);
                break;
            }
            text.push_str(word);
            match self.take() {
                Some(next) => {
                    text.push(' ');
                    word = next;
                }
                None => break,
            }
        }
        Some(text)
    }
}

/// An item to send: its id, and how many after a colon (1 without).
pub(crate) fn item(word: &str) -> Option<(u32, u32)> {
    let (id, count) = word.split_once(':').unwrap_or((word, "1"));
    let count = count.parse().ok().filter(|&count| count > 0)?;
    Some((id.parse().ok()?, count))
}

/// NexusForever's `Role` names and numbers (`Enum.Parse`), names here in any case.
pub(crate) fn role(word: &str) -> Option<u32> {
    const ROLES: [&str; 5] = ["Player", "GameMaster", "Administrator", "Console", "WebSocket"];
    if let Ok(id) = word.parse::<u32>() {
        return (1..=5).contains(&id).then_some(id);
    }
    ROLES.iter().position(|name| name.eq_ignore_ascii_case(word)).map(|index| index as u32 + 1)
}

/// .NET's `TimeSpan.Parse` for the forms a person types: `d`, `hh:mm`, `hh:mm:ss`, `d.hh:mm:ss`, `d:hh:mm:ss`, with
/// optional fractions of a second. Hours stay under 24, minutes and seconds under 60.
pub(crate) fn duration(word: &str) -> Option<Duration> {
    fn number(text: &str) -> Option<u64> {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok()).flatten()
    }
    /// `hh` or `d.hh`.
    fn days_hours(text: &str) -> Option<(u64, u64)> {
        match text.split_once('.') {
            Some((days, hours)) => Some((number(days)?, number(hours)?)),
            None => Some((0, number(text)?)),
        }
    }
    let parts: Vec<&str> = word.split(':').collect();
    let (days, hours, minutes, seconds) = match parts.as_slice() {
        [days] => (number(days)?, 0, 0, "0"),
        [hours, minutes] => {
            let (days, hours) = days_hours(hours)?;
            (days, hours, number(minutes)?, "0")
        }
        [hours, minutes, seconds] => {
            let (days, hours) = days_hours(hours)?;
            (days, hours, number(minutes)?, *seconds)
        }
        [days, hours, minutes, seconds] => (number(days)?, number(hours)?, number(minutes)?, *seconds),
        _ => return None,
    };
    let (whole, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    let seconds = number(whole)?;
    let fraction: f64 = if fraction.is_empty() { 0.0 } else { format!("0.{}", fraction).parse().ok()? };
    if hours >= 24 || minutes >= 60 || seconds >= 60 {
        return None;
    }
    let whole = days.checked_mul(86_400)?.checked_add(hours * 3_600 + minutes * 60 + seconds)?;
    Some(Duration::from_secs(whole) + Duration::from_secs_f64(fraction))
}

/// A duration as .NET's `TimeSpan.ToString()` writes it: `[d.]hh:mm:ss`.
pub(crate) fn format_duration(duration: Duration) -> String {
    let total = duration.as_secs();
    let (days, rest) = (total / 86_400, total % 86_400);
    let clock = format!("{:02}:{:02}:{:02}", rest / 3_600, rest % 3_600 / 60, rest % 60);
    if days > 0 { format!("{days}.{clock}") } else { clock }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_quotes_like_nexusforever() {
        let mut params = Params::new("motd \"Hello there\" world");
        assert_eq!(params.take(), Some("motd"));
        assert_eq!(params.text().as_deref(), Some("Hello there"));
        assert_eq!(params.text().as_deref(), Some("world"));
        assert!(params.is_empty());
        assert_eq!(params.trail(), "motd \"Hello there\" world");
        let mut unterminated = Params::new("\"a b");
        assert_eq!(unterminated.text().as_deref(), Some("a b"));
        let mut doubled = Params::new("a  b");
        assert_eq!((doubled.take(), doubled.take(), doubled.take()), (Some("a"), Some(""), Some("b")));
    }

    #[test]
    fn roles_by_name_or_number() {
        assert_eq!(role("Administrator"), Some(3));
        assert_eq!(role("gamemaster"), Some(2));
        assert_eq!(role("1"), Some(1));
        assert_eq!((role("6"), role("Root"), role("")), (None, None, None));
    }

    #[test]
    fn durations_like_dotnet_timespan() {
        let s = Duration::from_secs;
        assert_eq!(duration("2"), Some(s(2 * 86_400)), "a single number is days");
        assert_eq!(duration("00:05"), Some(s(300)));
        assert_eq!(duration("00:05:30"), Some(s(330)));
        assert_eq!(duration("1.02:03:04"), Some(s(86_400 + 7_384)));
        assert_eq!(duration("1:02:03:04"), Some(s(86_400 + 7_384)));
        assert_eq!(duration("00:00:01.5"), Some(Duration::from_millis(1_500)));
        for bad in ["", "24:00:00", "00:60:00", "00:00:60", "a:b", "1:2:3:4:5", "-1", "+1"] {
            assert_eq!(duration(bad), None, "{bad}");
        }
        assert_eq!(format_duration(s(330)), "00:05:30");
        assert_eq!(format_duration(s(86_400 + 7_384)), "1.02:03:04");
    }
}
