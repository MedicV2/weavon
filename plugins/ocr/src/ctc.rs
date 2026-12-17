//! Character dictionaries and greedy CTC decoding.
//!
//! A recognition model gives, for each time step of a text line, one
//! probability for each class. Class 0 is the CTC blank. Classes 1 to N are
//! the lines of the dictionary file, in order. Class N + 1 is the space.

use std::collections::HashMap;

use crate::error::{Failure, Result};

/// The largest number of dictionary entries.
pub const MAX_ENTRIES: usize = 65_535;

/// The characters of the classes of a recognition model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dictionary {
    classes: Vec<String>,
    positions: HashMap<char, usize>,
}

impl Dictionary {
    /// Parses a dictionary file: UTF-8 with no byte order mark, one
    /// character on each line, a line feed after each line, no blank line,
    /// no space, no control character and no duplicate.
    ///
    /// # Errors
    ///
    /// A message that names the first rule that the file breaks.
    pub fn parse(bytes: &[u8]) -> std::result::Result<Dictionary, String> {
        let text = std::str::from_utf8(bytes)
            .map_err(|error| format!("The dictionary is not UTF-8. {error}"))?;
        if text.starts_with('\u{feff}') {
            return Err("The dictionary starts with a byte order mark.".to_owned());
        }
        let Some(body) = text.strip_suffix('\n') else {
            return Err("The dictionary does not end with a line feed.".to_owned());
        };
        let mut classes = vec![String::new()];
        let mut positions = HashMap::new();
        for (index, line) in body.split('\n').enumerate() {
            let mut chars = line.chars();
            let (Some(ch), None) = (chars.next(), chars.next()) else {
                return Err(format!(
                    "Line {} of the dictionary does not hold exactly one character.",
                    index + 1
                ));
            };
            if ch.is_whitespace() || ch.is_control() {
                return Err(format!(
                    "Line {} of the dictionary holds white space or a control character.",
                    index + 1
                ));
            }
            if positions.insert(ch, index).is_some() {
                return Err(format!(
                    "Line {} of the dictionary repeats the character {ch}.",
                    index + 1
                ));
            }
            classes.push(line.to_owned());
        }
        if classes.len() - 1 > MAX_ENTRIES {
            return Err(format!(
                "The dictionary has more than {MAX_ENTRIES} entries."
            ));
        }
        classes.push(" ".to_owned());
        Ok(Dictionary { classes, positions })
    }

    /// Returns the number of classes: the blank, each entry, and the space.
    pub fn class_count(&self) -> usize {
        self.classes.len()
    }

    /// Returns the class of the space.
    pub fn space_class(&self) -> usize {
        self.classes.len() - 1
    }

    /// Returns the 0-based line of `ch` in the dictionary file.
    pub fn position(&self, ch: char) -> Option<usize> {
        self.positions.get(&ch).copied()
    }
}

/// The class probabilities of one text line: `steps` rows of
/// `classes` values.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassProbs {
    steps: usize,
    classes: usize,
    data: Vec<f32>,
}

impl ClassProbs {
    /// Returns the probabilities, or `None` when `data` does not have
    /// `steps * classes` values.
    pub fn new(steps: usize, classes: usize, data: Vec<f32>) -> Option<ClassProbs> {
        (steps.checked_mul(classes) == Some(data.len())).then_some(ClassProbs {
            steps,
            classes,
            data,
        })
    }

    /// Returns the probabilities of only the blank, for `steps` steps.
    pub fn blank(steps: usize, classes: usize) -> ClassProbs {
        let mut data = vec![0.0; steps * classes];
        for step in 0..steps {
            data[step * classes] = 1.0;
        }
        ClassProbs {
            steps,
            classes,
            data,
        }
    }

    /// Sets the probability of `class` at `step`, and gives the rest to the
    /// blank.
    pub fn set(&mut self, step: usize, class: usize, probability: f32) {
        let row = &mut self.data[step * self.classes..(step + 1) * self.classes];
        row.iter_mut().for_each(|value| *value = 0.0);
        row[0] = 1.0 - probability;
        row[class] = probability;
    }

    /// Returns the number of time steps.
    pub fn steps(&self) -> usize {
        self.steps
    }
}

/// The text of one line and its confidence: the mean of the probabilities
/// of the characters that the decoder kept.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoded {
    /// The text.
    pub text: String,
    /// The confidence, from 0 to 1.
    pub confidence: f32,
}

/// Takes the most likely class at each step, merges repeats, and drops the
/// blank.
///
/// # Errors
///
/// [`Failure::Backend`] when the class count differs from the dictionary.
pub fn greedy_decode(probs: &ClassProbs, dictionary: &Dictionary) -> Result<Decoded> {
    if probs.classes != dictionary.class_count() {
        return Err(Failure::Backend(format!(
            "The model gives {} classes, and the dictionary has {}.",
            probs.classes,
            dictionary.class_count()
        )));
    }
    let mut text = String::new();
    let mut total = 0f32;
    let mut kept = 0usize;
    let mut previous = 0;
    for row in probs.data.chunks_exact(probs.classes.max(1)) {
        let (class, probability) =
            row.iter()
                .copied()
                .enumerate()
                .fold(
                    (0, f32::MIN),
                    |best, (class, p)| if p > best.1 { (class, p) } else { best },
                );
        if class != 0 && class != previous {
            text.push_str(&dictionary.classes[class]);
            total += probability;
            kept += 1;
        }
        previous = class;
    }
    Ok(Decoded {
        text,
        confidence: if kept == 0 { 0.0 } else { total / kept as f32 },
    })
}

#[cfg(test)]
mod tests {
    use super::{ClassProbs, Dictionary, greedy_decode};
    use crate::error::Failure;

    fn dictionary() -> Dictionary {
        Dictionary::parse("a\nl\n한\n漢\n".as_bytes()).unwrap()
    }

    fn probs(path: &[usize], classes: usize) -> ClassProbs {
        let mut probs = ClassProbs::blank(path.len(), classes);
        for (step, &class) in path.iter().enumerate() {
            if class != 0 {
                probs.set(step, class, 0.9);
            }
        }
        probs
    }

    #[test]
    fn repeats_merge_and_a_blank_between_repeats_keeps_both() {
        let dictionary = dictionary();
        let path = [2, 2, 0, 2, 1, 1, 5, 3, 0, 4, 4];
        let decoded = greedy_decode(&probs(&path, 6), &dictionary).unwrap();
        assert_eq!(decoded.text, "lla 한漢");
        assert!((decoded.confidence - 0.9).abs() < 1e-6);
    }

    #[test]
    fn a_class_count_that_differs_from_the_dictionary_is_a_backend_failure() {
        let result = greedy_decode(&probs(&[1], 7), &dictionary());
        assert!(matches!(result, Err(Failure::Backend(_))));
    }

    #[test]
    fn a_dictionary_breaks_no_rule() {
        for bad in [
            &b"a\nb"[..],
            b"a\n\nb\n",
            b"ab\n",
            b"a\na\n",
            b"\xef\xbb\xbfa\n",
            b"\xff\n",
            b" \n",
            b"a\r\n",
        ] {
            assert!(Dictionary::parse(bad).is_err(), "{bad:?}");
        }
        let dictionary = dictionary();
        assert_eq!(dictionary.class_count(), 6);
        assert_eq!(dictionary.space_class(), 5);
        assert_eq!(dictionary.position('한'), Some(2));
        assert_eq!(dictionary.position('x'), None);
    }
}
