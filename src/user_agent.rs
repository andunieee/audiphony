use std::hash::{DefaultHasher, Hash, Hasher};

use jiff::civil::Date;

const WORDS: [&[&str]; 4] = [
    &[
        "Amber", "Bright", "Calm", "Clever", "Cozy", "Daily", "Easy", "Gentle", "Happy", "Little",
        "Lunar", "Mellow", "Quiet", "Simple", "Sunny", "Swift",
    ],
    &[
        "Audio", "Cast", "Channel", "Chat", "Ear", "Episode", "Feed", "Pod", "Radio", "Show",
        "Sound", "Story", "Talk", "Tune", "Voice", "Wave",
    ],
    &[
        "Basket", "Box", "Corner", "Deck", "Garden", "Harbor", "House", "Nest", "Port", "Room",
        "Shelf", "Stand", "Station", "Stream", "Tower", "Yard",
    ],
    &[
        "App", "Catcher", "Client", "Go", "Hub", "Listener", "Lite", "Mobile", "Now", "One",
        "Player", "Plus", "Pro", "Queue", "Tuner", "X",
    ],
];

/// A made-up name, the same for a device all day.
pub fn made_up(device: u64, day: Date) -> String {
    let mut hasher = DefaultHasher::new();
    (device, day.year(), day.month(), day.day()).hash(&mut hasher);
    let mut hash = hasher.finish() as usize;
    WORDS
        .iter()
        .map(|words| {
            let word = words[hash % words.len()];
            hash /= words.len();
            word
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use jiff::civil::date;

    use super::*;

    #[test]
    fn changes_with_the_device_and_the_day() {
        let day = date(2027, 1, 1);
        assert_eq!(made_up(1, day), made_up(1, day));
        let by_device: HashSet<_> = (0..50).map(|device| made_up(device, day)).collect();
        let by_day: HashSet<_> = (day.series(jiff::Span::new().days(1)).take(50))
            .map(|day| made_up(1, day))
            .collect();
        assert!(by_device.len() > 45 && by_day.len() > 45);
    }
}
