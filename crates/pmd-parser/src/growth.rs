//! For the tests that a text is read in a time in line with its length.
//! The tests of `pmd-compile` use this file too.

use std::time::{Duration, Instant};

/// Into how many short texts the work of the long one is divided.
const PARTS: usize = 16;

/// How many times as long as the short texts together the long one may take:
/// about once if the time grows with the length, and `PARTS` times if it
/// grows with the square of the length.
const LIMIT: u32 = 3;

/// How long it is measured again before it is called too slow.
const PATIENCE: Duration = Duration::from_secs(10);

/// Reads the text that `make` gives for `n`, and `PARTS` times the one for
/// that part of `n`, and fails if the long text takes much longer than the
/// short ones together. Gives what was read from the long one.
///
/// A number of seconds would depend on the machine and on what else it does.
/// Here both sides are the same work if the time grows with the length, so
/// a slow machine slows both. A busy one can hold up either side for a
/// moment, so the least time of each counts, and one good try is enough.
pub(crate) fn in_line_with_length<T>(
    n: usize,
    make: impl Fn(usize) -> String,
    read: impl Fn(&str) -> T,
) -> T {
    let started = Instant::now();
    measured(n, make, read, || started.elapsed())
}

fn measured<T>(
    n: usize,
    make: impl Fn(usize) -> String,
    read: impl Fn(&str) -> T,
    clock: impl Fn() -> Duration,
) -> T {
    let (long, short) = (make(n), make(n / PARTS));
    let (mut whole, mut parts) = (Duration::MAX, Duration::MAX);
    let started = clock();
    loop {
        let before = clock();
        for _ in 0..PARTS {
            read(&short);
        }
        let between = clock();
        let given = read(&long);
        let after = clock();
        parts = parts.min(between - before);
        whole = whole.min(after - between);
        if whole <= parts * LIMIT {
            return given;
        }
        if after - started > PATIENCE {
            let start: String = long.chars().take(40).collect();
            panic!(
                "{start:?}, {} bytes: {whole:?} at once, and {parts:?} in {PARTS} parts",
                long.len()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Measures a reader that takes `cost` milliseconds for a length, by a
    /// clock that nothing else moves.
    fn with_cost(cost: fn(u64) -> u64) -> usize {
        let now = Cell::new(0);
        let read = |text: &str| {
            now.set(now.get() + cost(text.len() as u64));
            text.len()
        };
        let clock = || Duration::from_millis(now.get());
        measured(1600, |n| "a".repeat(n), read, clock)
    }

    #[test]
    fn a_time_that_grows_with_the_length_is_in_line_with_it() {
        assert_eq!(with_cost(|length| length), 1600);
        assert_eq!(with_cost(|length| 5_000 + length), 1600);
    }

    #[test]
    #[should_panic(expected = "1600 bytes: 2560s at once, and 160s in 16 parts")]
    fn a_time_that_grows_with_the_square_of_the_length_is_not() {
        with_cost(|length| length * length);
    }
}
