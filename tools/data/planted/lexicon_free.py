"""Bugs that lexicon's proofs let pass, since no contract says which schema a document stands for. Only the tests can notice them:
tools/data/mutants.py --planted lexicon tools/data/planted/lexicon_free.py. For tools/rattle/plant.py each has to be PASSED: if one is refused, a contract says more
than this knows. Two in `read_properties` are "name only": the call of `has`, whose fact the answer names, is gone."""
ROUNDS = [
    {
        # Another schema than the document's, and a sound one
        'load-read_definition': ('load.rt', '"token" => Ok(Schema::Token(full)),', '"token" => Ok(Schema::OneOf(vec![Json::Null])),'),
        'load-contained': ('load.rt', 'Ok(add(schemas, schema))\n}', 'Ok(add(schemas, Schema::OneOf(vec![Json::Null])))\n}'),
        'load-read_union': ('load.rt', 'return Ok(Schema::Never);\n    }\n    let mut choices', 'return Ok(Schema::OneOf(vec![Json::Null]));\n    }\n    let mut choices'),
        'load-read_schema': ('load.rt', 'None => Schema::Boolean,', 'None => Schema::OneOf(vec![Json::Null]),'),
        # Functions with no contract
        'load-definitions': ('load.rt', 'Some(Json::Object(definitions)) => Ok(definitions.as_slice()),', 'Some(Json::Object(definitions)) => Ok(definitions.as_slice().split_at(0).0),'),
        'load-full_name': ('load.rt', "full.push('#');", "full.push('/');"),
        'load-resolved': ('load.rt', 'Some((id, name)) => full_name(id, name),', 'Some((id, _)) => full_name(id, "main"),'),
        'load-text_rules': ('load.rt', 'min_graphemes: size(json, "minGraphemes")?,', 'min_graphemes: size(json, "minLength")?,'),
        'load-key_rule': ('load.rt', '"nsid" => Ok(KeyRule::Nsid),', '"nsid" => Ok(KeyRule::Any),'),
        'load-number': ('load.rt', 'Some(value) => Ok(Some(value)),\n            None => Err(about("no integer', 'Some(_) => Ok(Some(1)),\n            None => Err(about("no integer'),
        'load-size': ('load.rt', 'Ok(Some(value as usize))', 'Ok(Some(value as usize / 2))'),
    },
    {
        'load-read_definition': ('load.rt', 'KeyRule::Any,\n                Some(_)', 'KeyRule::Tid,\n                Some(_)'),
        'load-read_method': ('load.rt', 'Ok(Method { parameters, input: Some(input) })', 'Ok(Method { parameters, input: Some(input / 2) })'),
        'load-read_union': ('load.rt', 'Ok(Schema::Union { choices, is_closed })', 'Ok(Schema::Union { choices, is_closed: false })'),
        'load-read_schema': ('load.rt', '"cid-link" => Schema::Link,', '"cid-link" => Schema::Unknown,'),
        'load-read_properties': ('load.rt', 'is_nullable: has(nullable.as_slice(), name.as_str()),', 'is_nullable: false,'),
        'load-key_rule': ('load.rt', 'Ok(KeyRule::Literal(String::from(literal)))', 'Ok(KeyRule::Literal(String::from(text)))'),
    },
    {
        'load-read_schema': ('load.rt', 'maximum: size(json, "maxLength")?,\n            }', 'maximum: None,\n            }'),
        'load-read_properties': ('load.rt', 'is_required: has(required.as_slice(), name.as_str()),', 'is_required: false,'),
    },
]
