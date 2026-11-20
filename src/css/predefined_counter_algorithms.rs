use super::{CounterRepresentation, CounterSymbol, PredefinedCounterAlgorithm, bounded_counter_symbols};

pub(super) fn format(
    algorithm: PredefinedCounterAlgorithm,
    value: i64,
    symbols: &[std::sync::Arc<CounterSymbol>],
) -> Option<CounterRepresentation> {
    match algorithm {
        PredefinedCounterAlgorithm::ChineseInformal => cjk_longhand(value, symbols, Cjk::Chinese, true),
        PredefinedCounterAlgorithm::ChineseFormal => cjk_longhand(value, symbols, Cjk::Chinese, false),
        PredefinedCounterAlgorithm::JapaneseInformal => cjk_longhand(value, symbols, Cjk::Japanese, true),
        PredefinedCounterAlgorithm::JapaneseFormal => cjk_longhand(value, symbols, Cjk::Japanese, false),
        PredefinedCounterAlgorithm::KoreanInformal => cjk_longhand(value, symbols, Cjk::Korean, true),
        PredefinedCounterAlgorithm::KoreanFormal => cjk_longhand(value, symbols, Cjk::Korean, false),
        PredefinedCounterAlgorithm::EthiopicNumeric => ethiopic(value, symbols),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cjk { Chinese, Japanese, Korean }

/// CSS Counter Styles 3 §7.1.2 (extended implementation) of the longhand
/// East Asian styles, which agrees with §7.1.1 on -9999..9999.
/// `symbols`: digits 0-9, the tens/hundreds/thousands digit markers, then the
/// second, third and fourth group markers (万/萬, 亿/億, 万亿/兆; 만 억 조).
/// The value is split into four-digit groups. Chinese keeps one zero for each
/// run of zeros that a later nonzero digit follows (across groups) and, in
/// the informal styles, drops the tens digit of a group worth 10-19. Japanese
/// and Korean drop every zero, the informal styles drop a 1 before a digit
/// marker (WPT and §7.1.1 `japanese`: 1000 is 千, 10 is 十), Korean informal
/// also writes a ten-thousands group of 1 as the bare marker (萬), and Korean
/// separates groups with a space.
fn cjk_longhand(
    value: i64,
    symbols: &[std::sync::Arc<CounterSymbol>],
    language: Cjk,
    informal: bool,
) -> Option<CounterRepresentation> {
    const LIMIT: i64 = 10_000_000_000_000_000;
    if !(0..LIMIT).contains(&value) || symbols.len() != 16 {
        return None;
    }
    if value == 0 {
        return bounded_counter_symbols(&[symbols[0].as_ref()]);
    }
    let space = CounterSymbol::text(" ");
    let mut groups = [0i64; 4];
    let mut count = 0;
    let mut remaining = value;
    while remaining > 0 {
        groups[count] = remaining % 10_000;
        remaining /= 10_000;
        count += 1;
    }
    let mut parts: Vec<&CounterSymbol> = Vec::with_capacity(40);
    let mut pending_zero = false;
    for index in (0..count).rev() {
        let group = groups[index];
        if group == 0 {
            pending_zero = language == Cjk::Chinese && !parts.is_empty();
            continue;
        }
        if language == Cjk::Korean && !parts.is_empty() {
            parts.push(&space);
        }
        for (place, marker) in [(1000, 12), (100, 11), (10, 10), (1, 0)] {
            let digit = (group / place % 10) as usize;
            if digit == 0 {
                if language == Cjk::Chinese && !parts.is_empty() { pending_zero = true; }
                continue;
            }
            if pending_zero {
                parts.push(symbols[0].as_ref());
                pending_zero = false;
            }
            let drop_digit = match language {
                Cjk::Chinese => informal && place == 10 && (10..=19).contains(&group),
                _ => informal && digit == 1 && (place != 1
                    || (language == Cjk::Korean && index == 1 && group == 1)),
            };
            if !drop_digit {
                parts.push(symbols[digit].as_ref());
            }
            if place != 1 {
                parts.push(symbols[marker].as_ref());
            }
        }
        if index > 0 {
            parts.push(symbols[12 + index].as_ref());
        }
    }
    bounded_counter_symbols(&parts)
}

// CSS Counter Styles 3 #ethiopic-numeric-counter-style: units, tens, then separators.
fn ethiopic(value: i64, symbols: &[std::sync::Arc<CounterSymbol>]) -> Option<CounterRepresentation> {
    if value <= 0 || symbols.len() != 20 { return None; }
    if value == 1 { return bounded_counter_symbols(&[symbols[0].as_ref()]); }
    let mut groups = [0u8; 10];
    let mut count = 0;
    let mut remaining = value;
    while remaining > 0 {
        groups[count] = (remaining % 100) as u8;
        remaining /= 100;
        count += 1;
    }
    let mut parts = Vec::with_capacity(count * 3);
    for index in (0..count).rev() {
        let group = groups[index];
        if group != 0 && !(group == 1 && (index == count - 1 || index % 2 == 1)) {
            let tens = usize::from(group / 10);
            let units = usize::from(group % 10);
            if tens != 0 { parts.push(symbols[8 + tens].as_ref()); }
            if units != 0 { parts.push(symbols[units - 1].as_ref()); }
        }
        if index % 2 == 1 {
            if group != 0 { parts.push(symbols[18].as_ref()); }
        } else if index != 0 {
            parts.push(symbols[19].as_ref());
        }
    }
    bounded_counter_symbols(&parts)
}
