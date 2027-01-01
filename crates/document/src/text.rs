//! Reads the encodings commonly found on Windows and writes them back
//! unchanged. In memory the text is always UTF-8 with `\n` line endings.

use thiserror::Error;

/// On-disk character encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// Superset of GBK, common for older Chinese Windows files.
    Gb18030,
}

/// On-disk line ending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    #[default]
    CrLf,
    Lf,
}

/// How a text file was stored, so that saving does not silently convert it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextFormat {
    pub encoding: Encoding,
    pub line_ending: LineEnding,
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("无法识别文件编码，为避免损坏内容已拒绝打开")]
pub struct DecodeError;

pub fn decode(bytes: &[u8]) -> Result<(String, TextFormat), DecodeError> {
    let (encoding, body) = match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => (Encoding::Utf8Bom, rest),
        [0xFF, 0xFE, rest @ ..] => (Encoding::Utf16Le, rest),
        [0xFE, 0xFF, rest @ ..] => (Encoding::Utf16Be, rest),
        _ if std::str::from_utf8(bytes).is_ok() => (Encoding::Utf8, bytes),
        _ => (Encoding::Gb18030, bytes),
    };
    let raw = match encoding {
        Encoding::Utf8 | Encoding::Utf8Bom => {
            String::from_utf8(body.to_vec()).map_err(|_| DecodeError)?
        }
        Encoding::Utf16Le => utf16(body, u16::from_le_bytes)?,
        Encoding::Utf16Be => utf16(body, u16::from_be_bytes)?,
        Encoding::Gb18030 => encoding_rs::GB18030
            .decode_without_bom_handling_and_without_replacement(body)
            .ok_or(DecodeError)?
            .into_owned(),
    };
    // A NUL means a binary file, not Markdown.
    if raw.contains('\0') {
        return Err(DecodeError);
    }
    let crlf = raw.matches("\r\n").count();
    let lf = raw.matches('\n').count() - crlf;
    let line_ending = if lf > crlf {
        LineEnding::Lf
    } else {
        LineEnding::CrLf
    };
    let format = TextFormat {
        encoding,
        line_ending,
    };
    Ok((raw.replace("\r\n", "\n"), format))
}

fn utf16(body: &[u8], read: fn([u8; 2]) -> u16) -> Result<String, DecodeError> {
    let (pairs, rest) = body.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(DecodeError);
    }
    char::decode_utf16(pairs.iter().map(|p| read(*p)))
        .collect::<Result<_, _>>()
        .map_err(|_| DecodeError)
}

pub fn encode(text: &str, format: TextFormat) -> Vec<u8> {
    let text = text.replace("\r\n", "\n");
    let text = match format.line_ending {
        LineEnding::Lf => text,
        LineEnding::CrLf => text.replace('\n', "\r\n"),
    };
    match format.encoding {
        Encoding::Utf8 => text.into_bytes(),
        Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF], text.as_bytes()].concat(),
        Encoding::Utf16Le => [0xFF, 0xFE]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect(),
        Encoding::Utf16Be => [0xFE, 0xFF]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_be_bytes))
            .collect(),
        Encoding::Gb18030 => encoding_rs::GB18030.encode(&text).0.into_owned(),
    }
}

/// Characters in `text` that `format`'s encoding cannot represent
/// (only GB18030 can fail; UTF-8/16 represent everything). Saving a
/// GBK file containing e.g. emoji must warn instead of silently
/// writing numeric character references.
pub fn unencodable_chars(text: &str, format: TextFormat) -> Vec<char> {
    if format.encoding != Encoding::Gb18030 {
        return Vec::new();
    }
    let mut out: Vec<char> = Vec::new();
    for ch in text.chars() {
        if ch.is_ascii() || out.contains(&ch) {
            continue;
        }
        let mut buf = [0u8; 4];
        // GB18030 can encode everything (4-byte sequences), but a
        // GBK file must stay GBK: anything needing >2 bytes (emoji
        // etc.) would break GBK readers, so report it.
        let (encoded, _, had_errors) = encoding_rs::GB18030.encode(ch.encode_utf8(&mut buf));
        if had_errors || encoded.len() > 2 {
            out.push(ch);
        }
    }
    out
}

/// `encode`, but refuses (listing the offending characters) when
/// the target encoding cannot represent the text.
pub fn encode_checked(text: &str, format: TextFormat) -> Result<Vec<u8>, Vec<char>> {
    let bad = unencodable_chars(text, format);
    if bad.is_empty() {
        Ok(encode(text, format))
    } else {
        Err(bad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_every_encoding() {
        for encoding in [
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
            Encoding::Gb18030,
        ] {
            let format = TextFormat {
                encoding,
                line_ending: LineEnding::CrLf,
            };
            let bytes = encode("# 标题\n\n正文\n", format);
            let (text, detected) = decode(&bytes).unwrap();
            assert_eq!(text, "# 标题\n\n正文\n");
            assert_eq!(detected, format);
        }
    }

    #[test]
    fn gbk_preserved_and_unencodable_reported() {
        let format = TextFormat {
            encoding: Encoding::Gb18030,
            line_ending: LineEnding::CrLf,
        };
        // GBK bytes on disk decode as Gb18030 and re-encode identically.
        let bytes = encode("# 中文标题\n", format);
        let (text, detected) = decode(&bytes).unwrap();
        assert_eq!(detected.encoding, Encoding::Gb18030);
        assert_eq!(encode(&text, detected), bytes);
        // Emoji cannot go back into GBK: reported, not silently mangled.
        assert_eq!(unencodable_chars("中文🙂", format), vec!['🙂']);
        assert!(encode_checked("中文🙂", format).is_err());
        assert!(encode_checked("中文", format).is_ok());
        assert!(unencodable_chars("🙂", TextFormat::default()).is_empty());
    }

    #[test]
    fn rejects_binary() {
        assert_eq!(decode(b"\x89PNG\0\0"), Err(DecodeError));
    }
}
