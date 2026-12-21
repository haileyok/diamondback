"""Changes that are no bugs, beside json_text.py, json_cbor.py, json_number.py and json_parse.py: tools/rattle/plant.py json tools/data/planted/json_harmless.py.
See json_document_harmless.py."""
ROUNDS = [
    {
        'text-lossy': ('text.rt', "text.push('\\u{fffd}');", 'text.push_str("\\u{fffd}");'),
        'number-number_text': ('number.rt', 'Ok(value) => write_float(value, &mut out),', 'Ok(float) => write_float(float, &mut out),'),
        'from_cbor-content': ('from_cbor.rt', 'Ok(head.after + head.number as usize)', 'Ok(head.number as usize + head.after)'),
        'from_cbor-array': ('from_cbor.rt', "if left > 0 {\n            out.push(b',');", 'if left > 0 {\n            out.extend_from_slice(b",");'),
        'write-write': ('write.rt', 'is_first = false;\n                write(value, out);', 'write(value, out);\n                is_first = false;'),
        'base64-digit': ('base64.rt', 'Some(62)', 'Some(60 + 2)'),
        'parse-impl-Parser-a-skip_digits': ('parse.rt', 'self.bytes[self.at].is_ascii_digit() {\n            self.at += 1;', 'self.bytes[self.at].is_ascii_digit() {\n            self.at = 1 + self.at;'),
        'parse-impl-Parser-a-taken': ('parse.rt', 'Some(text) => String::from(text),', 'Some(part) => String::from(part),'),
        'parse-impl-Parser-a-unit': ('parse.rt', 'unit % 0x1000 * 16 + digit as u16', 'digit as u16 + unit % 0x1000 * 16'),
        'special-is_blob': ('special.rt', 'Some(Json::Surrogates(mime)) => has_slash(mime.as_slice()),', 'Some(Json::Surrogates(kind)) => has_slash(kind.as_slice()),'),
    },
]
