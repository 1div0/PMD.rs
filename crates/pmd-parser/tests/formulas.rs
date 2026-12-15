//! Tables that are made up, hundreds at a time: working their formulas out
//! again makes them valid, and changes nothing that no formula is about.

use pmd_parser::{BlockKind, check, parse, recalculated};

/// Numbers to pick from, one after another, the same on every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides as u64) as usize
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.roll(from.len())]
    }

    /// A number as a cell of a column with `decimals` writes it.
    fn number(&mut self, decimals: usize) -> String {
        let sign = if self.roll(5) == 0 { "-" } else { "" };
        let whole = self.roll(2000);
        let after: String = (0..decimals)
            .map(|_| char::from(b'0' + self.roll(10) as u8))
            .collect();
        let zero = whole == 0 && after.bytes().all(|digit| digit == b'0');
        let sign = if zero { "" } else { sign };
        let point = if decimals > 0 { "." } else { "" };
        format!("{sign}{whole}{point}{after}")
    }

    /// What a cell holds before its formula is worked out: nothing, or a
    /// number that is most likely not the right one.
    fn stale(&mut self, decimals: usize) -> String {
        match self.roll(3) {
            0 => String::new(),
            _ => self.number(decimals),
        }
    }
}

/// The columns `a` and `b` hold numbers, and `c` and `d` are worked out.
const NAMES: [&str; 4] = ["a", "b", "c", "d"];

/// A file with one table, and the lines of its rows that no formula is about
/// in any cell but those of `c` and `d`.
fn table(dice: &mut Dice) -> String {
    let decimals: Vec<usize> = (0..4).map(|_| dice.roll(4)).collect();
    let of_c = dice.pick(&[
        "a * b",
        "a + b",
        "a - b",
        "a / b",
        "round(a * b, 1)",
        "abs(a - b) / 2",
        "a * 0.22",
        "-a + b * 3",
        "(a + b) / 3",
    ]);
    let of_d = dice.pick(&[
        "c * 2",
        "c - a",
        "round(c / 3, 2)",
        "abs(c)",
        "c / (a - b)",
        "c@first + b",
    ]);
    let mut out = String::from("%PMD-0.1\n%PMD:meta\ntitle: Made up\n%PMD:body\n::: table\n");
    out.push_str(":: column {name=item}\n");
    for (index, name) in NAMES.iter().enumerate() {
        let formula = match index {
            2 => format!(" is=\"{of_c}\""),
            3 => format!(" is=\"{of_d}\""),
            _ => String::new(),
        };
        out.push_str(&format!(
            ":: column {{name={name} type=number decimals={}{formula}}}\n",
            decimals[index]
        ));
    }
    out.push_str("\n| Item | A | B | C | D |\n|:--|--:|--:|--:|--:|\n");

    let mut named: Vec<String> = Vec::new();
    let mut first = true;
    for group in 0..1 + dice.roll(3) {
        for _ in 0..1 + dice.roll(4) {
            let mut cells = Vec::new();
            for (index, decimals) in decimals.iter().enumerate() {
                cells.push(match index {
                    0 | 1 if dice.roll(8) == 0 => String::new(),
                    0 | 1 => dice.number(*decimals),
                    _ => dice.stale(*decimals),
                });
            }
            let attrs = if first { " {name=first}" } else { "" };
            first = false;
            out.push_str(&format!("| line | {} |{attrs}\n", cells.join(" | ")));
        }
        // A row that sums up the lines above it, in some of the columns.
        let mut targets: Vec<&str> = NAMES
            .iter()
            .copied()
            .filter(|_| dice.roll(2) == 0)
            .collect();
        if targets.is_empty() {
            targets.push(NAMES[dice.roll(4)]);
        }
        let formula = dice.pick(&[
            "sum(above)",
            "max(above)",
            "min(above)",
            "count(above)",
            "sum(above) / count(above)",
        ]);
        let name = format!("group{group}");
        let cells: Vec<String> = (0..4)
            .map(|index| match targets.contains(&NAMES[index]) {
                true => dice.stale(decimals[index]),
                false => String::new(),
            })
            .collect();
        out.push_str(&format!(
            "| sum | {} | {{name={name} for=\"{}\" is=\"{formula}\"}}\n",
            cells.join(" | "),
            targets.join(" ")
        ));
        named.push(name);
    }
    // A last row that reads the rows with a name.
    let formula = match named.as_slice() {
        [one] => format!("{one} * 2"),
        [one, two, ..] => format!("{one} - {two}"),
        [] => unreachable!(),
    };
    let cells: Vec<String> = decimals.iter().map(|d| dice.stale(*d)).collect();
    out.push_str(&format!(
        "| all | {} | {{for=\"a b c d\" is=\"{formula}\"}}\n:::\n%PMD:end\n",
        cells.join(" | ")
    ));
    out
}

/// The text of every cell of the file's table, row by row.
fn cells(src: &str) -> Vec<Vec<String>> {
    let doc = parse(src).unwrap();
    let BlockKind::Directive { children, .. } = &doc.body[0].kind else {
        panic!("no table directive");
    };
    let rows = children.iter().find_map(|block| match &block.kind {
        BlockKind::Table { rows, .. } => Some(rows),
        _ => None,
    });
    let text = |row: &pmd_parser::TableRow| {
        let cells = row.cells.iter();
        cells
            .map(|cell| cell.text().unwrap_or("?").to_string())
            .collect()
    };
    rows.unwrap().iter().map(text).collect()
}

#[test]
fn any_table_is_valid_once_its_formulas_are_worked_out() {
    let mut dice = Dice(0x2545_f491_4f6c_dd1d);
    let (mut wrong, mut changed) = (0, 0);
    for round in 0..600 {
        let src = table(&mut dice);
        let before = check(&parse(&src).unwrap_or_else(|e| panic!("round {round}: {e}\n{src}")));
        for error in &before {
            assert_eq!(error.code, "wrong-value", "round {round}: {error}\n{src}");
        }
        wrong += usize::from(!before.is_empty());

        let out = recalculated(&src).unwrap();
        let after = check(&parse(&out).unwrap());
        assert_eq!(after, [], "round {round}:\n{src}\n\n{out}");
        // Working it out once more changes nothing.
        assert_eq!(recalculated(&out).unwrap(), out, "round {round}");
        changed += usize::from(out != src);

        // The numbers that no formula is about are as they were: those of
        // `a` and `b` in the rows with no formula of their own.
        let (old, new) = (cells(&src), cells(&out));
        assert_eq!(old.len(), new.len(), "round {round}");
        assert_eq!(src.lines().count(), out.lines().count(), "round {round}");
        let rows = src.lines().filter(|line| line.starts_with('|')).skip(2);
        for ((old, new), line) in old.iter().zip(&new).zip(rows) {
            assert_eq!(old[0], new[0], "round {round}");
            if !line.contains(" is=") {
                assert_eq!(old[1..3], new[1..3], "round {round}: {line}");
            }
        }
    }
    assert!(wrong > 500 && changed > 500, "{wrong} {changed}");
}
