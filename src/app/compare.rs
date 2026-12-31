//! Compares two sets of rows. The engine pairs the rows by their key and finds the differences; what
//! counts as the same is decided here, and every row that only passed by such a rule is counted.

use std::collections::{HashMap, HashSet};

use dbx_core::data_compare::{CompareDataRowsOptions, compare_data_rows};
use serde_json::Value;

use super::decimal::Decimal;

/// Columns and rows of one side.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Side {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

/// A column of the left side and the one of the right side it is compared with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pair {
    pub left: usize,
    pub right: usize,
    pub key: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    /// Numbers that differ by no more are the same.
    pub tolerance: Option<Decimal>,
    pub null_is_empty: bool,
    pub ignore_case: bool,
    /// Space at the beginning and the end of a text.
    pub ignore_space: bool,
}

/// A row that both sides have, with the values that differ.
#[derive(Clone, Debug, PartialEq)]
pub struct Changed {
    pub key: Vec<Value>,
    /// The column of the left side, its value, and that of the right side.
    pub cells: Vec<(String, Value, Value)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparison {
    pub same: usize,
    /// Of these, the rows that are only the same by the rules or in another way of writing.
    pub same_by_rule: usize,
    pub changed: Vec<Changed>,
    /// The key and the values, in the order of the pairs.
    pub only_left: Vec<(Vec<Value>, Vec<Value>)>,
    pub only_right: Vec<(Vec<Value>, Vec<Value>)>,
    /// Rows whose key an earlier row of the same side has. They are paired in their order.
    pub repeated: (usize, usize),
    /// How many rows differ in each column.
    pub columns: Vec<(String, usize)>,
}

impl Comparison {
    pub fn is_same(&self) -> bool {
        self.changed.is_empty() && self.only_left.is_empty() && self.only_right.is_empty()
    }
}

/// The columns with the same name on both sides. The key is `key` if both have it, or else the first
/// columns that tell the rows of both sides apart.
pub fn pairs_by_name(left: &Side, right: &Side, key: &[String]) -> Vec<Pair> {
    let mut taken = HashSet::new();
    let mut pairs = Vec::new();
    for (ix, name) in left.columns.iter().enumerate() {
        let free = |at: &usize| !taken.contains(at);
        let exact = (0..right.columns.len()).filter(free).find(|at| right.columns[*at] == *name);
        let found = exact
            .or_else(|| (0..right.columns.len()).filter(free).find(|at| right.columns[*at].eq_ignore_ascii_case(name)));
        if let Some(at) = found {
            taken.insert(at);
            pairs.push(Pair { left: ix, right: at, key: false });
        }
    }
    let is_key = |pair: &Pair| key.iter().any(|name| name.eq_ignore_ascii_case(&left.columns[pair.left]));
    if !key.is_empty() && pairs.iter().filter(|pair| is_key(pair)).count() == key.len() {
        pairs.iter_mut().for_each(|pair| pair.key = is_key(pair));
        return pairs;
    }
    let tells_apart = |rows: &[Vec<Value>], at: &[usize]| {
        let mut seen = HashSet::new();
        rows.iter().all(|row| {
            let key: Vec<_> = at.iter().map(|at| plain_text(row.get(*at).unwrap_or(&Value::Null))).collect();
            key.iter().all(Option::is_some) && seen.insert(key)
        })
    };
    let works = |chosen: &[usize]| {
        tells_apart(&left.rows, &chosen.iter().map(|ix| pairs[*ix].left).collect::<Vec<_>>())
            && tells_apart(&right.rows, &chosen.iter().map(|ix| pairs[*ix].right).collect::<Vec<_>>())
    };
    let single = (0..pairs.len()).find(|ix| works(&[*ix])).map(|ix| vec![ix]);
    let first = pairs.len().min(6);
    let two = || (0..first).flat_map(|a| (a + 1..first).map(move |b| vec![a, b])).find(|two| works(two));
    for ix in single.or_else(two).unwrap_or_default() {
        pairs[ix].key = true;
    }
    pairs
}

/// Adds or changes pairs from a text such as `price = amount, id = number`.
pub fn pair_as_said(pairs: &mut Vec<Pair>, said: &str, left: &Side, right: &Side) -> Result<(), String> {
    for part in said.split([',', ';', '\n']).map(str::trim).filter(|part| !part.is_empty()) {
        let (from, to) = part.split_once('=').ok_or(format!("“{part}” names no two columns. Write left = right."))?;
        let place = |side: &Side, name: &str, which: &str| {
            let name = name.trim();
            let exact = side.columns.iter().position(|column| column == name);
            exact
                .or_else(|| side.columns.iter().position(|column| column.eq_ignore_ascii_case(name)))
                .ok_or(format!("The {which} side has no column {name}."))
        };
        let (from, to) = (place(left, from, "left")?, place(right, to, "right")?);
        let key = pairs.iter().any(|pair| pair.key && (pair.left == from || pair.right == to));
        pairs.retain(|pair| pair.left != from && pair.right != to);
        pairs.push(Pair { left: from, right: to, key });
    }
    pairs.sort_by_key(|pair| pair.left);
    Ok(())
}

/// The same value written the same way, whatever server it came from: numbers without needless
/// zeros, times without the `T` and an empty fraction. `None` for `NULL`.
fn plain_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Bool(yes) => Some(if *yes { "1" } else { "0" }.into()),
        Value::Number(number) => {
            let text = number.to_string();
            Some(Decimal::parse(&text).map_or(text, |number| number.to_string()))
        }
        Value::String(text) => Some(plain_time(text).unwrap_or_else(|| text.clone())),
        other => Some(other.to_string()),
    }
}

/// `2026-12-31T10:00:00.000` as `2026-12-31 10:00:00`. `None` if it is no time.
fn plain_time(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    let is_time = bytes.len() >= 19
        && text.is_ascii()
        && digits(0..4)
        && bytes[4] == b'-'
        && digits(5..7)
        && bytes[7] == b'-'
        && digits(8..10)
        && matches!(bytes[10], b' ' | b'T')
        && digits(11..13)
        && bytes[13] == b':';
    if !is_time {
        return None;
    }
    let rest = &text[19..];
    let fraction = rest.strip_prefix('.').map_or(0, |rest| rest.bytes().take_while(u8::is_ascii_digit).count());
    let (fraction, zone) = if fraction == 0 { ("", rest) } else { rest.split_at(fraction + 1) };
    Some(format!("{} {}{}{zone}", &text[..10], &text[11..19], fraction.trim_end_matches('0').trim_end_matches('.')))
}

impl Rules {
    /// What a value is compared as.
    fn read(&self, value: &Value) -> Option<String> {
        let text = plain_text(value);
        let text = text.map(|text| if self.ignore_space { text.trim().to_string() } else { text });
        let text = text.map(|text| if self.ignore_case { text.to_lowercase() } else { text });
        text.filter(|text| !(self.null_is_empty && text.is_empty()))
    }

    fn same(&self, left: &Value, right: &Value) -> bool {
        let (left, right) = (self.read(left), self.read(right));
        if left == right {
            return true;
        }
        let (Some(left), Some(right)) = (left, right) else { return false };
        // `007` is a code and not the number 7.
        let is_code = |text: &str| {
            let digits = text.trim_start_matches(['-', '+']).as_bytes();
            digits.len() > 1 && digits[0] == b'0' && digits[1].is_ascii_digit()
        };
        if is_code(&left) || is_code(&right) {
            return false;
        }
        // One server gives a number as a number, another as a text.
        let (Some(left), Some(right)) = (Decimal::parse(&left), Decimal::parse(&right)) else { return false };
        left == right || self.tolerance.as_ref().is_some_and(|most| left.subtract(&right).absolute() <= *most)
    }
}

pub fn compare(left: &Side, right: &Side, pairs: &[Pair], rules: &Rules) -> Result<Comparison, String> {
    if !pairs.iter().any(|pair| pair.key) {
        return Err("No column tells the rows apart. Name the columns of the key.".into());
    }
    // The names are only places here: both sides can have the same name twice.
    let mut columns: Vec<String> = (0..pairs.len()).map(|ix| ix.to_string()).collect();
    let mut keys: Vec<String> = (0..pairs.len()).filter(|ix| pairs[*ix].key).map(|ix| ix.to_string()).collect();
    columns.push("nth".into());
    keys.push("nth".into());
    let empty = Value::Null;
    let line_up = |rows: &[Vec<Value>], of: &dyn Fn(&Pair) -> usize| {
        let (mut seen, mut repeated) = (HashMap::<Vec<Option<String>>, u64>::new(), 0);
        let rows: Vec<Vec<Value>> = rows
            .iter()
            .map(|row| {
                let at = |pair: &Pair| row.get(of(pair)).unwrap_or(&empty);
                let key: Vec<_> = pairs.iter().filter(|pair| pair.key).map(|pair| rules.read(at(pair))).collect();
                let nth = seen.entry(key.clone()).or_default();
                *nth += 1;
                repeated += usize::from(*nth > 1);
                let mut key = key.into_iter();
                let value = |pair: &Pair| match pair.key {
                    true => key.next().flatten().map_or(Value::Null, Value::String),
                    false => at(pair).clone(),
                };
                pairs.iter().map(value).chain([Value::from(*nth)]).collect()
            })
            .collect();
        (rows, repeated)
    };
    let (source_rows, left_repeated) = line_up(&left.rows, &|pair| pair.left);
    let (target_rows, right_repeated) = line_up(&right.rows, &|pair| pair.right);
    let both = source_rows.len();
    let options =
        CompareDataRowsOptions { columns, key_columns: keys, ignored_columns: Vec::new(), source_rows, target_rows };
    let found = compare_data_rows(options)?;

    let place = |name: &str| name.parse::<usize>().ok();
    let key_of = |values: &HashMap<String, Value>| {
        let value = |(ix, _): (usize, &Pair)| values.get(&ix.to_string()).cloned().unwrap_or(Value::Null);
        pairs.iter().enumerate().filter(|(_, pair)| pair.key).map(value).collect::<Vec<_>>()
    };
    let all_of = |values: &HashMap<String, Value>| {
        (0..pairs.len()).map(|ix| values.get(&ix.to_string()).cloned().unwrap_or(Value::Null)).collect::<Vec<_>>()
    };
    let mut out = Comparison {
        only_left: found.added.iter().map(|row| (key_of(&row.key_values), all_of(&row.values))).collect(),
        only_right: found.removed.iter().map(|row| (key_of(&row.key_values), all_of(&row.values))).collect(),
        repeated: (left_repeated, right_repeated),
        ..Comparison::default()
    };
    let mut counts = vec![0; pairs.len()];
    let shared = both - out.only_left.len();
    for row in found.modified {
        let mut cells = Vec::new();
        for change in row.changes {
            let Some(ix) = place(&change.column).filter(|_| !rules.same(&change.source, &change.target)) else {
                continue;
            };
            counts[ix] += 1;
            cells.push((left.columns[pairs[ix].left].clone(), change.source, change.target));
        }
        if cells.is_empty() {
            out.same_by_rule += 1;
        } else {
            out.changed.push(Changed { key: key_of(&row.key_values), cells });
        }
    }
    out.same = shared - out.changed.len();
    let named = pairs.iter().zip(counts).filter(|(_, count)| *count > 0);
    out.columns = named.map(|(pair, count)| (left.columns[pair.left].clone(), count)).collect();
    out.columns.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    Ok(out)
}

/// The differences as rows of their own: what it is, the key, the column, and both values.
pub fn as_rows(found: &Comparison, left: &Side, pairs: &[Pair]) -> (Vec<String>, Vec<Vec<Value>>) {
    let keys = pairs.iter().filter(|pair| pair.key).map(|pair| left.columns[pair.left].clone());
    let mut columns = vec!["Difference".to_string()];
    columns.extend(keys);
    columns.extend(["Column", "Left", "Right"].map(String::from));
    let text = |text: &str| Value::String(text.into());
    let whole = |values: &[Value]| {
        let named = pairs.iter().zip(values).filter(|(pair, _)| !pair.key);
        let shown = named.map(|(pair, value)| {
            let value = match value {
                Value::String(text) => text.clone(),
                Value::Null => "NULL".into(),
                other => other.to_string(),
            };
            format!("{}: {value}", left.columns[pair.left])
        });
        Value::String(shown.collect::<Vec<_>>().join(", "))
    };
    let mut rows = Vec::new();
    for changed in &found.changed {
        for (column, from, to) in &changed.cells {
            let mut row = vec![text("Changed")];
            row.extend(changed.key.iter().cloned());
            row.extend([text(column), from.clone(), to.clone()]);
            rows.push(row);
        }
    }
    for (key, values) in &found.only_left {
        let mut row = vec![text("Only left")];
        row.extend(key.iter().cloned());
        row.extend([Value::Null, whole(values), Value::Null]);
        rows.push(row);
    }
    for (key, values) in &found.only_right {
        let mut row = vec![text("Only right")];
        row.extend(key.iter().cloned());
        row.extend([Value::Null, Value::Null, whole(values)]);
        rows.push(row);
    }
    (columns, rows)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn side(columns: &[&str], rows: Value) -> Side {
        Side {
            columns: columns.iter().map(|name| name.to_string()).collect(),
            rows: serde_json::from_value(rows).expect("rows"),
        }
    }

    #[test]
    fn finds_what_differs_and_what_is_missing() {
        let left = side(&["id", "name", "price"], json!([[1, "tent", "10.50"], [2, "lamp", 5], [3, "rope", null]]));
        let right = side(&["ID", "price", "name"], json!([["1", 10.5, "tent"], [2, 6, "Lamp"], [4, 1, "mug"]]));
        let pairs = pairs_by_name(&left, &right, &[]);
        assert_eq!(
            pairs.iter().map(|p| (p.left, p.right, p.key)).collect::<Vec<_>>(),
            [(0, 0, true), (1, 2, false), (2, 1, false)]
        );
        let found = compare(&left, &right, &pairs, &Rules::default()).expect("compared");
        assert_eq!((found.same, found.same_by_rule), (1, 1));
        assert_eq!(found.changed.len(), 1);
        assert_eq!(found.changed[0].cells.len(), 2);
        assert_eq!((found.only_left.len(), found.only_right.len()), (1, 1));
        assert_eq!(found.only_right[0].0, [json!("4")]);
        let (columns, rows) = as_rows(&found, &left, &pairs);
        assert_eq!(columns, ["Difference", "id", "Column", "Left", "Right"]);
        assert_eq!(rows.len(), 4);

        let rules = Rules { ignore_case: true, tolerance: Decimal::parse("1"), ..Rules::default() };
        let found = compare(&left, &right, &pairs, &rules).expect("compared");
        assert_eq!((found.same, found.changed.len()), (2, 0));
        assert!(!found.is_same());
    }

    #[test]
    fn repeated_keys_are_paired_in_their_order_and_counted() {
        let left = side(&["k", "v"], json!([["a", 1], ["a", 2], [null, 3]]));
        let right = side(&["k", "v"], json!([["a", 1], [null, 3], ["a", 2], ["a", 9]]));
        assert!(pairs_by_name(&left, &right, &[]).iter().any(|pair| pair.key), "both columns together are a key");
        let pairs = pairs_by_name(&left, &right, &["k".into()]);
        let found = compare(&left, &right, &pairs, &Rules::default()).expect("compared");
        assert_eq!((found.same, found.repeated), (3, (1, 2)));
        assert_eq!(found.only_right.len(), 1);
    }

    #[test]
    fn columns_are_paired_as_somebody_says() {
        let left = side(&["id", "cost"], json!([[1, 2]]));
        let right = side(&["number", "price"], json!([[1, 2]]));
        let mut pairs = pairs_by_name(&left, &right, &[]);
        assert!(compare(&left, &right, &pairs, &Rules::default()).is_err());
        pair_as_said(&mut pairs, "id = number, cost = PRICE", &left, &right).expect("known columns");
        pairs[0].key = true;
        assert!(compare(&left, &right, &pairs, &Rules::default()).expect("compared").is_same());
        assert!(pair_as_said(&mut pairs, "id = nothing", &left, &right).unwrap_err().contains("right"));
    }

    #[test]
    fn null_is_not_empty_unless_said() {
        let left = side(&["id", "v"], json!([[1, null], [2, " x "], [3, "2026-12-31T10:00:00.120"]]));
        let right = side(&["id", "v"], json!([[1, ""], [2, "x"], [3, "2026-12-31 10:00:00.12"]]));
        let pairs = pairs_by_name(&left, &right, &["id".into()]);
        assert_eq!(compare(&left, &right, &pairs, &Rules::default()).expect("compared").changed.len(), 2);
        let rules = Rules { null_is_empty: true, ignore_space: true, ..Rules::default() };
        assert_eq!(compare(&left, &right, &pairs, &rules).expect("compared").changed.len(), 0);
    }
}
