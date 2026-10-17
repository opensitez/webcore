use super::{CounterRepresentation, CounterSymbol, PredefinedCounterAlgorithm, bounded_counter_symbols};

pub(super) fn format(
    algorithm: PredefinedCounterAlgorithm,
    value: i64,
    symbols: &[std::sync::Arc<CounterSymbol>],
) -> Option<CounterRepresentation> {
    match algorithm {
        PredefinedCounterAlgorithm::ChineseInformal => chinese(value, symbols, true),
        PredefinedCounterAlgorithm::ChineseFormal => chinese(value, symbols, false),
        PredefinedCounterAlgorithm::EthiopicNumeric => ethiopic(value, symbols),
    }
}

// CSS Counter Styles 3 #limited-chinese: digits, then tens/hundreds/thousands markers.
fn chinese(
    value: i64,
    symbols: &[std::sync::Arc<CounterSymbol>],
    informal: bool,
) -> Option<CounterRepresentation> {
    if !(0..=9999).contains(&value) || symbols.len() != 13 {
        return None;
    }
    if value == 0 {
        return bounded_counter_symbols(&[symbols[0].as_ref()]);
    }
    let mut parts = Vec::with_capacity(7);
    let mut pending_zero = false;
    for (place, marker) in [(1000, 12), (100, 11), (10, 10), (1, 0)] {
        let digit = (value / place % 10) as usize;
        if digit == 0 {
            pending_zero = !parts.is_empty();
            continue;
        }
        if pending_zero {
            parts.push(symbols[0].as_ref());
            pending_zero = false;
        }
        if !(informal && place == 10 && (10..=19).contains(&value)) {
            parts.push(symbols[digit].as_ref());
        }
        if place != 1 {
            parts.push(symbols[marker].as_ref());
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
