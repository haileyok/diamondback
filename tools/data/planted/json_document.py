"""The bugs that the proofs of parse.rt's functions from `value` up were tried on: tools/rattle/plant.py json tools/data/planted/json_document.py"""
ROUNDS = [
    {
        'parse-impl-Parser-a-value': ('parse.rt', 'self.word(b"false", Json::Bool(false))', 'self.word(b"false", Json::Bool(true))'),
        'parse-impl-Parser-a-text': ('parse.rt', 'Err(error) => Ok(Json::Surrogates(error.into_bytes())),', 'Err(_) => Ok(Json::Text(String::new())),'),
        'parse-impl-Parser-a-key': ('parse.rt', 'Err(error) => Ok(without_surrogates(error.into_bytes().as_slice())),', 'Err(_) => Ok(String::new()),'),
        'parse-impl-Parser-a-array': ('parse.rt', "b',' => self.at += 1,\n                b']' => {", "b',' => self.at += 0,\n                b']' => {"),
        'parse-impl-Parser-a-object': ('parse.rt', 'Ok(Json::Object(settle(members)))', 'Ok(Json::Object(settle(Vec::new())))'),
        'parse-parse_text': ('parse.rt', 'Ok(value)\n}\n\n#[inline]\nfn is_space', 'Ok(Json::Null)\n}\n\n#[inline]\nfn is_space'),
        'parse-parse': ('parse.rt', 'Err(_) => parse_text(lossy(bytes).as_str(), limits),', 'Err(_) => parse_text("", limits),'),
        'parse-parse_body': ('parse.rt', 'return Ok(Json::Object(Vec::new()));\n    }\n    let mut at', 'return Ok(Json::Array(Vec::new()));\n    }\n    let mut at'),
    },
    {
        'parse-impl-Parser-a-value': ('parse.rt', "b'{' => self.object(depth),", "b'{' => self.object(0),"),
        'parse-impl-Parser-a-text': ('parse.rt', 'Some(text) => Ok(Json::Text(text)),', 'Some(text) => Ok(Json::Number(text)),'),
        'parse-impl-Parser-a-key': ('parse.rt', 'Some(text) => Ok(text),', 'Some(_) => Ok(String::new()),'),
        # The bracket of an empty array is left.
        'parse-impl-Parser-a-array': ('parse.rt', "if self.peek() == b']' {\n            self.at += 1;", "if self.peek() == b']' {\n            self.at += 0;"),
        'parse-impl-Parser-a-object': ('parse.rt', 'members.push((key, self.value(depth - 1)?));', 'members.push((String::new(), self.value(depth - 1)?));'),
        # A blob in the deepest container is refused.
        'parse-parse_text': ('parse.rt', 'limits.depth.saturating_add(DEPTH_OF_BLOB)', 'limits.depth.saturating_add(1)'),
        'parse-parse': ('parse.rt', 'Ok(text) => parse_text(text, limits),', 'Ok(_) => parse_text("null", limits),'),
        # The first byte isn't looked at.
        'parse-parse_body': ('parse.rt', 'let mut at = 0;\n    while at < body.len() && is_space(body[at])', 'let mut at = 1;\n    while at < body.len() && is_space(body[at])'),
    },
    {
        # No number below zero
        'parse-impl-Parser-a-value': ('parse.rt', "b'-' | b'0'..=b'9' => self.number(),", "b'0'..=b'9' => self.number(),"),
        # An array that nothing closes
        'parse-impl-Parser-a-array': ('parse.rt', '_ => return Err(self.error(Syntax::CommaOrBracket)),', '_ => return Ok(Json::Array(values)),'),
        # The member's value is lost.
        'parse-impl-Parser-a-object': ('parse.rt', 'members.push((key, self.value(depth - 1)?));', 'self.value(depth - 1)?;\n            members.push((key, Json::Null));'),
        'parse-parse_text': ('parse.rt', 'items: limits.items }', 'items: limits.depth }'),
        # An array is refused.
        'parse-parse_body': ('parse.rt', "body[at] != b'{' && body[at] != b'['", "body[at] != b'{'"),
    },
    {
        # The bracket is left.
        'parse-impl-Parser-a-array': ('parse.rt', "b',' => self.at += 1,\n                b']' => {\n                    self.at += 1;", "b',' => self.at += 1,\n                b']' => {\n                    self.at += 0;"),
        # Each member counts for two values.
        'parse-impl-Parser-a-object': ('parse.rt', "self.count()?;\n            self.skip_space();", "self.count()?;\n            self.count()?;\n            self.skip_space();"),
        # The body is parsed with its mark.
        'parse-parse_body': ('parse.rt', 'match parse(body, limits) {', 'match parse(bytes, limits) {'),
    },
]
