//! Binary RPC payloads. Image, attachment and upload chunks carry their bytes
//! as base64 in a `"data":"…"` string; packed, those strings cross the wire
//! as raw bytes (a quarter of the payload smaller) and are base64 again on
//! arrival, so neither the handlers nor their callers change.
//!
//! A packed payload starts with `0x00`, which JSON never does:
//! `0x00 ‖ u32 json_len ‖ json ‖ (u32 at ‖ u32 len ‖ raw)*`, big-endian,
//! `json` the frame with those strings emptied and `at` the offset in it
//! where each string's content goes back.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

const KEY: &[u8] = b"\"data\":\"";
/// Shorter strings aren't worth the bookkeeping.
const MIN_PACKED: usize = 1024;

/// `text` packed, or its bytes as they are when nothing in it is worth it.
pub fn pack(text: String) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut json = Vec::new();
    let mut segments: Vec<(usize, Vec<u8>)> = Vec::new();
    let (mut copied, mut search) = (0, 0);
    while let Some(found) = find(&bytes[search..], KEY) {
        let key = search + found;
        let start = key + KEY.len();
        search = start;
        // A key, not text inside a string: there every `"` is escaped, so
        // one right after `{` or `,` is structural.
        if key == 0 || !matches!(bytes[key - 1], b'{' | b',') {
            continue;
        }
        let Some(len) = bytes[start..].iter().position(|&b| b == b'"') else {
            break;
        };
        let end = start + len;
        // Standard base64 decodes only from its canonical form, so encoding
        // the bytes again gives back exactly this string.
        let raw = match STANDARD.decode(&bytes[start..end]) {
            Ok(raw) if len >= MIN_PACKED => raw,
            _ => continue,
        };
        if json.is_empty() {
            json.reserve(bytes.len());
        }
        json.extend_from_slice(&bytes[copied..start]);
        segments.push((json.len(), raw));
        copied = end;
        search = end;
    }
    if segments.is_empty() {
        return text.into_bytes();
    }
    json.extend_from_slice(&bytes[copied..]);
    let raw_len: usize = segments.iter().map(|(_, raw)| raw.len() + 8).sum();
    let mut out = Vec::with_capacity(5 + json.len() + raw_len);
    out.push(0);
    out.extend((json.len() as u32).to_be_bytes());
    out.extend(json);
    for (at, raw) in segments {
        out.extend((at as u32).to_be_bytes());
        out.extend((raw.len() as u32).to_be_bytes());
        out.extend(raw);
    }
    out
}

/// The JSON text of a payload, packed or not.
pub fn unpack(bytes: Vec<u8>) -> Result<String, String> {
    if bytes.first() != Some(&0) {
        return Ok(match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
        });
    }
    let mut rest = &bytes[1..];
    let json_len = take_u32(&mut rest)?;
    let json = std::str::from_utf8(take(&mut rest, json_len)?).map_err(|e| e.to_string())?;
    let mut out = String::with_capacity(json.len() + rest.len() * 4 / 3 + 4);
    let mut copied = 0;
    while !rest.is_empty() {
        let at = take_u32(&mut rest)?;
        let len = take_u32(&mut rest)?;
        let raw = take(&mut rest, len)?;
        if at < copied || !json.is_char_boundary(at) {
            return Err("binary payload out of order".into());
        }
        out.push_str(&json[copied..at]);
        STANDARD.encode_string(raw, &mut out);
        copied = at;
    }
    out.push_str(&json[copied..]);
    Ok(out)
}

fn take<'a>(rest: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
    if rest.len() < n {
        return Err("truncated binary payload".into());
    }
    let (head, tail) = rest.split_at(n);
    *rest = tail;
    Ok(head)
}

fn take_u32(rest: &mut &[u8]) -> Result<usize, String> {
    let bytes = take(rest, 4)?;
    Ok(u32::from_be_bytes(bytes.try_into().expect("four bytes")) as usize)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_base64_crosses_as_raw_bytes_and_comes_back_exact() {
        let image: Vec<u8> = (0..5000u32).map(|i| (i * 7) as u8).collect();
        let b64 = STANDARD.encode(&image);
        let text = format!(
            r#"{{"id":3,"ok":{{"data":"{b64}","done":false,"note":"a \"data\":\"x\" inside text","nested":{{"data":"{b64}"}}}}}}"#
        );
        let packed = pack(text.clone());
        assert_eq!(packed[0], 0);
        assert!(packed.len() < text.len() * 4 / 5, "{} vs {}", packed.len(), text.len());
        assert_eq!(unpack(packed).unwrap(), text);
    }

    #[test]
    fn plain_frames_pass_through() {
        for text in [
            r#"{"id":1,"ok":{"data":"short"}}"#.to_owned(),
            format!(r#"{{"id":1,"ok":{{"data":"{}!"}}}}"#, "A".repeat(4000)),
            format!(r#"{{"id":1,"ok":{{"metadata":"{}"}}}}"#, "AAAA".repeat(1000)),
        ] {
            let packed = pack(text.clone());
            assert_eq!(packed, text.as_bytes());
            assert_eq!(unpack(packed).unwrap(), text);
        }
    }
}
