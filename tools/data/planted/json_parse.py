"""The bugs that the proofs of parse.rt's functions below `value` were tried on, which are in no other table: tools/rattle/plant.py json tools/data/planted/json_parse.py

With tools/data/mutants.py --planted json, the tests don't notice that `peek` gives 1 instead of 0 at the end of the text: neither byte is one that a caller looks for."""
ROUNDS = [
    {
        'parse-impl-Parser-a-skip_space': ('parse.rt', 'is_space(self.bytes[self.at]) {\n            self.at += 1;', 'is_space(self.bytes[self.at]) {\n            self.at += 2;'),
        'parse-impl-Parser-a-peek': ('parse.rt', '{ self.bytes[self.at] } else { 0 }', '{ self.bytes[self.at] } else { 1 }'),
        'parse-impl-Parser-a-word': ('parse.rt', 'self.at += 1;\n            i += 1;', 'self.at += 1;\n            i += 2;'),
        'parse-impl-Parser-a-skip_digits': ('parse.rt', 'self.bytes[self.at].is_ascii_digit() {\n            self.at += 1;', 'self.bytes[self.at].is_ascii_digit() {\n            self.at += 2;'),
        'parse-impl-Parser-a-taken': ('parse.rt', 'Some(text) => String::from(text),', 'Some(_) => String::new(),'),
        'parse-impl-Parser-a-plain_text': ('parse.rt', 'self.at = end + 1;', 'self.at = end;'),
        'parse-impl-Parser-a-escaped_text': ('parse.rt', "b'b' => 8,", "b'b' => 9,"),
        'parse-impl-Parser-a-unit': ('parse.rt', "b'a'..=b'f' => c - b'a' + 10,", "b'a'..=b'f' => c - b'a' + 9,"),
        'parse-impl-Parser-a-count': ('parse.rt', 'self.items -= 1;', 'self.items = 0;'),
    },
    {
        'parse-impl-Parser-a-word': ('parse.rt', 'Ok(value)\n    }\n\n    fn skip_digits', 'Ok(Json::Null)\n    }\n\n    fn skip_digits'),
        'parse-impl-Parser-a-number': ('parse.rt', "if self.peek() == b'0' {\n            self.at += 1;", "if self.peek() == b'0' {\n            self.at += 0;"),
        'parse-impl-Parser-a-taken': ('parse.rt', 'self.text.get(start..self.at)', 'self.text.get(start..start)'),
        'parse-impl-Parser-a-plain_text': ('parse.rt', "if self.bytes[end] == b'\\\\' {\n            return Ok(None);", "if self.bytes[end] == b'\\\\' {\n            return Ok(Some(String::new()));"),
        'parse-impl-Parser-a-escaped_text': ('parse.rt', 'text.push(0x80 | (code >> 6 & 0x3f) as u8);', 'text.push(0x80 | (code >> 6 & 0x1f) as u8);'),
        'parse-impl-Parser-a-unit': ('parse.rt', 'unit % 0x1000 * 16', 'unit % 0x1000 * 8'),
        'parse-impl-Parser-a-count': ('parse.rt', 'return Err(JsonError::TooMany);', 'return Ok(());'),
    },
    {
        'parse-impl-Parser-a-number': ('parse.rt', 'Ok(Json::Number(self.taken(start)))', 'Ok(Json::Text(self.taken(start)))'),
        # The low half isn't joined with the high one before it.
        'parse-impl-Parser-a-escaped_text': ('parse.rt', 'high = if unit >= 0xd800 && unit < 0xdc00 { unit } else { 0 };', 'high = if unit >= 0xd800 && unit < 0xdc00 { 0 } else { 0 };'),
        'parse-impl-Parser-a-unit': ('parse.rt', 'self.at += 1;\n            left -= 1;', 'self.at += 2;\n            left -= 1;'),
    },
]
# Another word for an error passes, `Syntax::AfterMinus` -> `Syntax::Number` in `number` as well as `Syntax::ControlCharacter` -> `Syntax::Unexpected` in `plain_text`: the spec leaves
# free which error a refusal gives (specs/Grammar.antt). vectors/data/tests/json.rs compares the words with the reference's, and catches both.
