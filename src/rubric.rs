// SPDX-License-Identifier: Apache-2.0

use std::collections::BTreeSet;

use serde::Deserialize;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Rubric {
    Exact {
        value: String,
    },
    CommaList {
        values: Vec<String>,
    },
    Tokens {
        require: Vec<String>,
        #[serde(default)]
        forbid: Vec<String>,
    },
}

impl Rubric {
    #[optimize(speed)]
    pub(crate) fn passes(&self, answer: &str) -> bool {
        match self {
            Self::Exact { value } => answer.trim() == value,
            Self::CommaList { values } => {
                !answer.trim().contains(['\n', '\r'])
                    && answer
                        .trim()
                        .trim_end_matches(['.', '!', '?'])
                        .split(',')
                        .map(|part| part.trim().trim_matches(['"', '\'', '«', '»', '“', '”']))
                        .eq(values.iter().map(String::as_str))
            }
            Self::Tokens { require, forbid } => {
                let tokens: BTreeSet<_> = tokens(answer).collect();
                require.iter().all(|word| tokens.contains(word.as_str()))
                    && forbid.iter().all(|word| !tokens.contains(word.as_str()))
            }
        }
    }

    pub(crate) fn validate(&self) -> bool {
        let nonempty = |value: &String| !value.trim().is_empty();
        match self {
            Self::Exact { value } => nonempty(value),
            Self::CommaList { values } => !values.is_empty() && values.iter().all(nonempty),
            Self::Tokens { require, forbid } => {
                let word = |value: &String| tokens(value).next() == Some(value.as_str());
                !require.is_empty()
                    && require.iter().chain(forbid).all(word)
                    && require.iter().all(|value| !forbid.contains(value))
            }
        }
    }
}

#[optimize(speed)]
fn tokens(text: &str) -> impl Iterator<Item = &str> {
    let bytes = text.as_bytes();
    text.char_indices()
        .filter_map(move |(index, ch)| {
            let numeric_colon = ch == ':'
                && index > 0
                && bytes[index - 1].is_ascii_digit()
                && bytes.get(index + 1).is_some_and(u8::is_ascii_digit);
            (!ch.is_alphanumeric() && ch != '-' && !numeric_colon).then_some((index, ch.len_utf8()))
        })
        .chain(std::iter::once((text.len(), 0)))
        .scan(0, |start, (end, width)| {
            let token = &text[*start..end];
            *start = end + width;
            Some(token)
        })
        .filter(|token| !token.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_rubrics_read_numeric_colon_groups_as_whole_values() {
        let check = Rubric::Tokens {
            require: vec!["07:42".into(), "Маяк-3".into()],
            forbid: vec!["2:1".into()],
        };
        assert!(check.validate());
        assert!(check.passes("Время:07:42, метка:Маяк-3."));
        for answer in [
            "107:42, Маяк-3",
            "07:420, Маяк-3",
            "00:07:42, Маяк-3",
            "07:42, Маяк-30",
            "07:42, Маяк-3, коэффициент 2:1",
        ] {
            assert!(!check.passes(answer), "{answer}");
        }
        assert!(check.passes("07:42, Маяк-3, коэффициент 12:10."));
    }
}
