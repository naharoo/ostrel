/// The JSON name protoc gives a field that declares none: every underscore is dropped and the character after it
/// upper-cased; nothing else changes, so a leading capital stays.
pub(super) fn default_json_name(field_name: &str) -> String {
    let mut json_name = String::with_capacity(field_name.len());
    let mut capitalize_next = false;
    for character in field_name.chars() {
        if character == '_' {
            capitalize_next = true;
        } else if capitalize_next {
            json_name.push(character.to_ascii_uppercase());
            capitalize_next = false;
        } else {
            json_name.push(character);
        }
    }
    json_name
}

#[cfg(test)]
#[path = "json_name_test.rs"]
mod json_name_test;
