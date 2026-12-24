//! Whether a requested singer name names anyone, read as kroak-time-pro reads it
//! (its `crates/kroak-app/src/requests/{names,emoticons}.rs`, OUTSTANDING Q8): emoticons become
//! emoji there ("<3" is ♥, ":D" is 😀) and `< > [ ]` are dropped, and a singer needs a letter or
//! a digit left after that. A name kroak-time-pro would read as no singer is refused here, on
//! submission. Keep the two emoticon lists in step.

/// Read anywhere in a name ("Saira<3" too).
const HEARTS: &[&str] = &["</3", "<3"];

/// Read only as a word of their own.
const EMOTICONS: &[&str] = &[
    ":)", ":-)", "(:", ":D", ":-D", "xD", "XD", ";)", ";-)", ":(", ":-(", ":'(", ">:(", ":P", ":p",
    ":-P", ":-p", ":O", ":o", ":-O", ":/", ":-/", ":*", ":-*", "B)", "8)", "^_^", "^^",
];

/// Whether `name` still has a letter or digit once its emoticons are taken out.
pub fn is_name(name: &str) -> bool {
    let words: Vec<&str> = name.split(' ').filter(|word| !EMOTICONS.contains(word)).collect();
    let rest = HEARTS.iter().fold(words.join(" "), |text, heart| text.replace(heart, " "));
    rest.chars().any(char::is_alphanumeric)
}

#[cfg(test)]
mod tests {
    use super::is_name;

    #[test]
    fn a_name_needs_a_letter_or_digit_besides_emoticons() {
        for name in ["Saira <3", "Saira<3", "Zoë", "Room 7", "Jo :D", "Bob B)", "Dan:D"] {
            assert!(is_name(name), "{name}");
        }
        for name in ["<3", "</3", "<3<3", ":D", "xD :) ;-)", "<>", "[ ]", "♥ ♥", "B) 8)"] {
            assert!(!is_name(name), "{name}");
        }
    }
}
