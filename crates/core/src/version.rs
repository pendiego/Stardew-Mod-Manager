use std::{cmp::Ordering, str::FromStr};

/// `[v]N[.N[.N[.N]]][-prerelease][+build]`. Build metadata is ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    parts: [u64; 4],
    /// Lower-cased; SMAPI compares prerelease tags case-insensitively.
    pre: Option<String>,
}

impl FromStr for Version {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        let s = s.trim();
        let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
        let s = s.split('+').next().unwrap_or(s);
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) if !p.is_empty() => (c, Some(p.to_ascii_lowercase())),
            Some(_) => return Err(()),
            None => (s, None),
        };
        let mut parts = [0u64; 4];
        for (i, piece) in core.split('.').enumerate() {
            if i >= 4 || piece.is_empty() || !piece.bytes().all(|b| b.is_ascii_digit()) {
                return Err(());
            }
            parts[i] = piece.parse().map_err(drop)?;
        }
        Ok(Self { parts, pre })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.parts.cmp(&other.parts).then_with(|| match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => cmp_pre(a, b),
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn cmp_pre(a: &str, b: &str) -> Ordering {
    let number = |s: &str| s.bytes().all(|c| c.is_ascii_digit()).then(|| s.parse::<u64>().ok()).flatten();
    let (mut a, mut b) = (a.split('.'), b.split('.'));
    loop {
        let order = match (a.next(), b.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => match (number(x), number(y)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => x.cmp(y),
            },
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

/// True when both parse and `candidate` is greater than `current`.
pub fn newer(candidate: &str, current: &str) -> bool {
    matches!((candidate.parse::<Version>(), current.parse::<Version>()), (Ok(a), Ok(b)) if a > b)
}

/// True when `min` is absent or unparseable, or `have` is at least `min`.
pub fn at_least(have: &str, min: Option<&str>) -> bool {
    match min.and_then(|m| m.parse::<Version>().ok()) {
        Some(min) => have.parse::<Version>().is_ok_and(|have| have >= min),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        s.parse().unwrap()
    }

    #[test]
    fn ordering() {
        assert_eq!(v("1.0"), v("1.0.0"));
        assert_eq!(v("v2.1+abc"), v("2.1.0"));
        assert!(v("1.2.3-beta") < v("1.2.3"));
        assert!(v("1.2.3.4") > v("1.2.3"));
        assert!(v("1.10.0") > v("1.9.0"));
        assert!(v("1.0.0-beta.2") < v("1.0.0-beta.11"));
        assert!(v("1.0.0-alpha") < v("1.0.0-Beta"));
        assert!("1.x".parse::<Version>().is_err());
        assert!("".parse::<Version>().is_err());
        assert!(!newer("junk", "1.0"));
        assert!(at_least("1.0", None) && at_least("2.0", Some("1.5")) && !at_least("1.0", Some("1.5")));
    }
}
