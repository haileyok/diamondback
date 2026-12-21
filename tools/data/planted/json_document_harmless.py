"""Changes that are no bugs, for tools/rattle/plant.py json. A proof that refuses one has only lost the shape that it expects, so this says how much a "refused" in
json_document.py is worth without the tests. tools/data/mutants.py --planted has to miss them all."""
ROUNDS = [
    {
        'parse-impl-Parser-a-value': ('parse.rt', 'b"null", Json::Null)', 'b"null", { let null = Json::Null; null })'),
        'parse-impl-Parser-a-text': ('parse.rt', 'Some(text) => Ok(Json::Text(text)),', 'Some(plain) => Ok(Json::Text(plain)),'),
        'parse-impl-Parser-a-key': ('parse.rt', 'Some(text) => Ok(text),', 'Some(text) => { let key = text; Ok(key) }'),
        'parse-impl-Parser-a-array': ('parse.rt', "b',' => self.at += 1,\n                b']' => {", "b',' => self.at = 1 + self.at,\n                b']' => {"),
        'parse-impl-Parser-a-object': ('parse.rt', "if self.peek() != b':' {\n                return Err(self.error(Syntax::Colon));\n            }\n            self.at += 1;", "if self.peek() != b':' {\n                return Err(self.error(Syntax::Colon));\n            }\n            self.at = 1 + self.at;"),
        'parse-parse_text': ('parse.rt', 'limits.depth.saturating_add(DEPTH_OF_BLOB)', 'DEPTH_OF_BLOB.saturating_add(limits.depth)'),
        'parse-parse': ('parse.rt', 'Err(_) => parse_text(lossy(bytes).as_str(), limits),', 'Err(_) => { let text = lossy(bytes); parse_text(text.as_str(), limits) }'),
        'parse-parse_body': ('parse.rt', "is_space(body[at]) {\n        at += 1;", "is_space(body[at]) {\n        at = 1 + at;"),
    },
    {
        'parse-impl-Parser-a-value': ('parse.rt', "b'-' | b'0'..=b'9' => self.number(),", "b'0'..=b'9' | b'-' => self.number(),"),
        'parse-impl-Parser-a-array': ('parse.rt', 'values.push(self.value(depth - 1)?);', 'let value = self.value(depth - 1)?;\n            values.push(value);'),
        'parse-impl-Parser-a-object': ('parse.rt', 'members.push((key, self.value(depth - 1)?));', 'let value = self.value(depth - 1)?;\n            members.push((key, value));'),
        'parse-parse_body': ('parse.rt', "body[at] != b'{' && body[at] != b'['", "body[at] != b'[' && body[at] != b'{'"),
    },
]
