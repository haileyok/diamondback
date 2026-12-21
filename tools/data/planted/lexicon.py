"""The bugs that lexicon's proofs were tried on: tools/rattle/plant.py lexicon tools/data/planted/lexicon.py

tools/data/mutants.py --planted lexicon tools/data/planted/lexicon.py runs the tests with each. These no test can notice, and this is where the refused goal is false:

    graphemes-first_runs     block 0, where the first run begins with the block. `class_of` finds the same class from one run earlier
    check-accepts            a MIME type that is `null`, which `is_blob` has refused before
    check-has_forbidden_key  no steps left. `parse` takes nothing as deep as `MOST_STEPS`
    schema-order             "a" and "b". What is sorted and searched by it stays findable in any order
    schema-impl-Schemas-at   a place behind the last schema, and `load` writes none
    lexicons-impl-Lexicons-load   any lexicons, since the name that is added is out of order
    load-load                two methods of one name, which the contract of `read_documents` allows. Their names are definitions' names, and `places` has refused two of those
    load-read_properties, load-is_property   members that have "a" twice. `parse` leaves one

The functions that read a schema promise that what they give is sound, and that every value in it can be quoted. They don't promise that it is the schema that the document has:
lexicon_free.py has bugs that they let pass, for the tests to notice."""
ROUNDS = [
    {
        'graphemes-count_graphemes': ('graphemes.rt', 'count += 1;', 'count += 2;', 1),
        'graphemes-class_of': ('graphemes.rt', '9 => Class::Leading,\n        10 => Class::Vowel,', '9 => Class::Vowel,\n        10 => Class::Leading,'),
    },
    # The compiler computes this one's table, so its bug would reach `class_of`.
    {
        'graphemes-first_runs': ('graphemes.rt', '/ 32 <= block as u32 * BLOCK {', '/ 32 < block as u32 * BLOCK {'),
    },
    {
        # The first one's result is lost when the second property of the same name is read: `put` with the value that was given.
        'check-impl-Schemas-check_properties': ('check.rt', 'all[at].1 = new;', 'all[at].1 = value.clone();'),
        'check-impl-Schemas-check_items': ('check.rt', 'items[i] = new;', 'items[i] = values[i].clone();'),
        # Another schema than the choice's
        'check-impl-Schemas-check': ('check.rt', 'self.check(json, choices[at].1, mode, steps - 1)', 'self.check(json, choices[at].1 / 2, mode, steps - 1)'),
        # What the message of a closed union says
        'check-wrong_kind': ('check.rt', 'let mut names = Vec::with_capacity(choices.len());', 'let mut names = vec![Json::Null];'),
        'check-place_of': ('check.rt', 'return Some(i);', 'return Some(0);'),
    },
    {
        # Messages: a word, the order of two numbers, or where it is
        'issue-impl-Issue-wrong_type': ('issue.rt', 'b" value type (got "', 'b" value type (is "'),
        'issue-impl-Issue-wrong_value': ('issue.rt', '{ b" or " }', '{ b" and " }'),
        'issue-impl-Issue-wrong_text': ('issue.rt', 'let mut values = Vec::with_capacity(expected.len());', 'let mut values = vec![Json::Null];'),
        'issue-impl-Issue-wrong_value_of_missing': ('issue.rt', 'b" (got undefined)"', 'b" (got null)"'),
        'issue-impl-Issue-missing': ('issue.rt', 'message.push_str("\\"");', 'message.push_str("\'");'),
        'issue-impl-Issue-too_big': ('issue.rt', '" too big (maximum ", maximum, got)', '" too big (maximum ", got, maximum)'),
        'issue-impl-Issue-too_small': ('issue.rt', '" too small (minimum ", minimum, got)', '" too small (maximum ", minimum, got)'),
        'issue-impl-Issue-measured': ('issue.rt', 'message.push_str(", got ");', 'message.push_str(", not ");'),
        'issue-impl-Issue-wrong_format': ('issue.rt', 'b"Invalid "', 'b"Wrong "'),
        'issue-impl-Issue-other': ('issue.rt', 'String::from(message), path', 'String::from("wrong"), path'),
        'issue-impl-Issue-new': ('issue.rt', 'text_of(message), path: Vec::new()', 'text_of(message), path: vec![Step::Index(0)]'),
        'issue-impl-Issue-inside': ('issue.rt', 'self.path.push(step);', 'self.path.push(Step::Index(0));'),
        'issue-impl-Issue-in_key': ('issue.rt', 'Step::Key(String::from(key))', 'Step::Key(String::from("key"))'),
        'issue-impl-Issue-message': ('issue.rt', '        self.message\n', '        String::from("wrong")\n'),
        'issue-impl-Issue-message_at': ('issue.rt', 'message.push_str(" at ");', 'message.push_str(" in ");'),
        'issue-text_of': ('issue.rt', 'Ok(text) => text,', 'Ok(_) => String::new(),'),
        'issue-text_value': ('issue.rt', 'copy.push_str(text);', 'copy.push_str("");'),
        'issue-is_identifier': ('issue.rt', 'let mut at = 1;', 'let mut at = 2;'),
        'issue-write_preview': ('issue.rt', 'b": ..."', 'b": .."'),
        'issue-write_short': ('issue.rt', 'first_units(text, MOST_UNITS)', 'first_units(text, MOST_UNITS - 1)'),
        # What a value may be
        'check-check_text': ('check.rt', '"String contains a lone surrogate"', '"string contains a lone surrogate"'),
        # The message gives the number of units if those are too few already.
        'check-check_rules': ('check.rt', 'check_size("grapheme", units, rules.min_graphemes, None)?', 'check_size("grapheme", units, None, None)?'),
        'check-check_size': ('check.rt', 'too_small(what, minimum.to_string(), size.to_string())', 'too_small(what, size.to_string(), minimum.to_string())'),
        'check-check_integer': ('check.rt', 'too_big("integer", maximum.to_string(), value.to_string())', 'too_big("integer", value.to_string(), maximum.to_string())'),
        'check-check_blob': ('check.rt', '.in_key("mimeType")', '.in_key("mimetype")'),
        'check-accepts': ('check.rt', '_ => return false,', '_ => return true,'),
        'check-check_any': ('check.rt', 'return Err(issue.inside(Step::Index(i)));', 'return Err(issue.inside(Step::Index(i + 1)));'),
        'check-has_forbidden_key': ('check.rt', 'return true;\n    }\n    match json {\n        Json::Array(items) => {\n            for item', 'return false;\n    }\n    match json {\n        Json::Array(items) => {\n            for item'),
        'check-is_one_of': ('check.rt', 'let mut i = 0;\n    while i < values.len() {\n        if is_same_value', 'let mut i = 1;\n    while i < values.len() {\n        if is_same_value'),
        'check-is_same_value': ('check.rt', '(Some(one), Some(other)) => one == other,\n            _ => false,', '(Some(one), Some(other)) => one == other,\n            _ => true,'),
        'check-is_text': ('check.rt', 'it.as_str() == text,\n        _ => false,', 'it.as_str() == text,\n        _ => true,'),
        'check-member': ('check.rt', 'place_of(members, key)?]', 'place_of(members, key)? / 2]'),
        'load-has': ('load.rt', 'let mut i = 0;\n    while i < texts.len()', 'let mut i = 1;\n    while i < texts.len()'),
        'shape-shape_of': ('shape.rt', 'Shape::Bytes(bytes.len())', 'Shape::Bytes(bytes.len() / 2)'),
        'shape-link_text': ('shape.rt', 'String::from("b")', 'String::from("B")'),
        # Graphemes
        'graphemes-plain': ('graphemes.rt', 'is_half_flag: false', 'is_half_flag: true'),
        'graphemes-joins': ('graphemes.rt', 'Class::Consonant => before.is_linked', 'Class::Consonant => before.is_joined'),
        'graphemes-after': ('graphemes.rt', 'now.is_joined = before.is_pictograph', 'now.is_joined = before.is_joined'),
        # Queries: the values of a name that is there twice, in the other order
        'params-read_params': ('params.rt', 'vec![first, item]', 'vec![item, first]'),
        'params-place_of': ('params.rt', 'return Some(i);', 'return Some(0);'),
        'params-coerced': ('params.rt', '"false" => Ok(Json::Bool(false))', '"false" => Ok(Json::Bool(true))'),
        'params-is_digits': ('params.rt', '{ 1 } else { 0 }', '{ 0 } else { 0 }'),
        # Finding a schema
        'schema-order': ('schema.rt', 'one.cmp(other)', 'other.cmp(one)'),
        'schema-impl-Schemas-find': ('schema.rt', 'self.names[at].1', 'self.names[at / 2].1'),
        'schema-impl-Schemas-method': ('schema.rt', 'self.methods[at].1', 'self.methods[at / 2].1'),
        'schema-impl-Schemas-at': ('schema.rt', '&Schema::Never }', '&Schema::Unknown }'),
        'schema-impl-Schemas-default_of': ('schema.rt', 'Schema::Default(value, _) => Some(value)', 'Schema::Default(_, _) => None'),
        'schema-impl-Schemas-inner': ('schema.rt', 'self.at(*inner)', 'self.at(place)'),
        'formats-impl-Format-named': ('formats.rt', '"tid" => Format::Tid', '"tid" => Format::Cid'),
        'formats-impl-Format-description': ('formats.rt', '"AT identifier"', '"at-identifier"'),
        'formats-impl-Format-fits': ('formats.rt', 'syntax::is_handle(text)', 'syntax::is_did(text)'),
        # The server's answers. The name that is added is out of order, so what `Lexicons` promises is gone.
        'lexicons-impl-Lexicons-load': ('lexicons.rt', 'Ok(Lexicons { schemas: load(lists)? })', 'let mut schemas = load(lists)?;\n        schemas.names.push((String::new(), 0));\n        Ok(Lexicons { schemas })'),
        'lexicons-impl-Lexicons-validate_record': ('lexicons.rt', 'issue.message_at(at)', 'issue.message_at("$")'),
        'lexicons-impl-Lexicons-check_params': ('lexicons.rt', '" params: "', '" params:"'),
        # Defaults would be missing.
        'lexicons-impl-Lexicons-check_input': ('lexicons.rt', 'Mode::Read', 'Mode::Check'),
        'lexicons-invalid': ('lexicons.rt', 'message.push_str(middle);', 'message.push_str(start);'),
        'lexicons-check_key': ('lexicons.rt', '"Invalid TID string format"', '"Invalid tid string format"'),
    },
    # load.rt. `check` relies on it that no value of a schema is `null` or a container, that no property is there twice, and that the names are in order.
    {
        # Two methods of one name
        'load-load': ('load.rt', 'are_apart(schemas.methods.as_slice())?;', 'are_apart(schemas.methods.as_slice().split_at(0).0)?;'),
        # Two definitions of one name
        'load-places': ('load.rt', 'are_apart(schemas.names.as_slice())?;', 'are_apart(schemas.names.as_slice().split_at(0).0)?;'),
        'load-read_documents': ('load.rt', 'schemas.all[place] = schema;', 'schemas.all[place] = Schema::OneOf(vec![Json::Surrogates(vec![0xff])]);'),
        'load-are_apart': ('load.rt', 'let mut i = 1;', 'let mut i = 2;'),
        'load-read_definition': ('load.rt', '"token" => Ok(Schema::Token(full)),', '"token" => Ok(Schema::OneOf(vec![Json::Surrogates(vec![0xff])])),'),
        # The method goes where the definitions' names are.
        'load-add_method': ('load.rt', 'schemas.methods.push((name, method));', 'schemas.names.push((name, method.parameters.len()));'),
        'load-add': ('load.rt', 'schemas.all.push(schema);', 'schemas.all.push(Schema::OneOf(vec![Json::Surrogates(vec![0xff])]));'),
        'load-contained': ('load.rt', 'Ok(add(schemas, schema))\n}', 'Ok(add(schemas, Schema::OneOf(vec![Json::Surrogates(vec![0xff])])))\n}'),
        'load-read_union': ('load.rt', 'return Ok(Schema::Never);\n    }\n    let mut choices', 'return Ok(Schema::OneOf(vec![Json::Surrogates(vec![0xff])]));\n    }\n    let mut choices'),
        # The second of two properties with one name is taken.
        'load-read_properties': ('load.rt', 'is_property(properties.as_slice(), name.as_str())', 'is_property(properties.as_slice().split_at(0).0, name.as_str())'),
        'load-is_property': ('load.rt', 'let mut i = 0;\n    while i < properties.len()', 'let mut i = 1;\n    while i < properties.len()'),
        # An `enum` with null or a list in it
        'load-one_of': ('load.rt', 'them.push(literal(value)?);', 'them.push(value.clone());'),
        'load-literal': ('load.rt', 'Json::Bool(it) => Ok(Json::Bool(*it)),', 'Json::Bool(it) => Ok(Json::Bool(!*it)),'),
    },
    {
        'load-read_method': ('load.rt', 'Ok(Method { parameters, input: Some(input) })', 'schemas.names = Vec::new();\n    Ok(Method { parameters, input: Some(input) })'),
        'load-read_schema': ('load.rt', 'None => Schema::Boolean,', 'None => Schema::OneOf(vec![Json::Surrogates(vec![0xff])]),'),
        # The rest of the definitions is read into no place.
        'load-read_documents': ('load.rt', 'schemas.all[place] = schema;', 'schemas.all = vec![schema];\n                schemas.names = Vec::new();'),
        # A `const` of null
        'load-one_of': ('load.rt', 'vec![literal(value)?]', 'vec![value.clone()]'),
        'load-literal': ('load.rt', 'Json::Number(text) => Ok(Json::Number(text.clone())),', 'Json::Number(text) => Ok(Json::Text(text.clone())),'),
    },
]
