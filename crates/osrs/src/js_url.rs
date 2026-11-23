//! Byte-for-byte ports of JS's `encodeURIComponent`/`encodeURI`, used anywhere a URL built here
//! is returned to the frontend (so it must match the TS backend's string exactly) rather than
//! just read back by a server that doesn't care about encoding style.

/// `encodeURIComponent`: everything except `A-Za-z0-9 - _ . ! ~ * ' ( )` is percent-encoded
/// (uppercase hex), one `%XX` triplet per UTF-8 byte.
pub fn encode_uri_component(s: &str) -> String {
    encode(s, is_component_unreserved)
}

/// `encodeURI`: like `encodeURIComponent` but also leaves the URI-structural characters
/// `; / ? : @ & = + $ , #` unescaped, since a whole URI (not just one component) is expected.
pub fn encode_uri(s: &str) -> String {
    encode(s, is_uri_unreserved)
}

fn encode(s: &str, is_safe: fn(char) -> bool) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if is_safe(ch) {
            out.push(ch);
        } else {
            let mut buf = [0u8; 4];
            for byte in ch.encode_utf8(&mut buf).as_bytes() {
                out.push('%');
                out.push_str(&format!("{byte:02X}"));
            }
        }
    }
    out
}

fn is_component_unreserved(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-_.!~*'()".contains(c)
}

fn is_uri_unreserved(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-_.!~*'();/?:@&=+$,#".contains(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_escapes_spaces_and_slashes() {
        assert_eq!(encode_uri_component("a b/c"), "a%20b%2Fc");
    }

    #[test]
    fn component_leaves_mark_characters() {
        assert_eq!(encode_uri_component("-_.!~*'()"), "-_.!~*'()");
    }

    #[test]
    fn uri_leaves_structural_characters_but_escapes_spaces() {
        assert_eq!(
            encode_uri("Rfd#Sir_Amik's (quest)"),
            "Rfd#Sir_Amik's%20(quest)"
        );
    }

    #[test]
    fn non_ascii_is_percent_encoded_as_utf8_bytes() {
        // "café" -> c a f %C3 %A9 under encodeURIComponent.
        assert_eq!(encode_uri_component("café"), "caf%C3%A9");
    }
}
