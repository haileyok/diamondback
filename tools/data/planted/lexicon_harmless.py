"""Changes that are no bugs, for tools/rattle/plant.py lexicon. A proof that refuses one has only lost the shape that it expects, so this says how much a "refused" in lexicon.py is
worth without the tests. tools/data/mutants.py --planted has to miss them all."""
ROUNDS = [
    {
        'load-load': ('load.rt', 'let documents = documents(lists)?;\n    let mut schemas = places(documents.as_slice())?;\n    read_documents(&mut schemas, documents.as_slice())?;', 'let them = documents(lists)?;\n    let mut schemas = places(them.as_slice())?;\n    read_documents(&mut schemas, them.as_slice())?;'),
        'load-is_property': ('load.rt', 'if properties[i].name.as_str() == name {\n            return true;\n        }\n        i += 1;', 'if properties[i].name.as_str() == name {\n            return true;\n        }\n        i = 1 + i;'),
        'load-are_apart': ('load.rt', 'return Err(about("two definitions of ", them[i].0.as_str()));\n        };\n        i += 1;', 'return Err(about("two definitions of ", them[i].0.as_str()));\n        };\n        i = 1 + i;'),
        'load-add': ('load.rt', 'schemas.all.len() - 1', '{ let count = schemas.all.len(); count - 1 }'),
        'load-read_schema': ('load.rt', '"boolean" => match one_of(json)? {\n            Some(schema) => schema,', '"boolean" => match one_of(json)? {\n            Some(it) => it,'),
        'load-literal': ('load.rt', 'Json::Bool(it) => Ok(Json::Bool(*it)),', 'Json::Bool(it) => { let value = *it; Ok(Json::Bool(value)) }'),
        'load-one_of': ('load.rt', 'let mut them = Vec::with_capacity(values.len());', 'let mut them = Vec::new();'),
        'graphemes-count_graphemes': ('graphemes.rt', 'count += 1;', 'count = 1 + count;', 1),
        'params-coerced': ('params.rt', '"false" => Ok(Json::Bool(false))', '"false" => Ok(Json::Bool(!true))'),
        'schema-impl-Schemas-at': ('schema.rt', '&Schema::Never }', '{ let never = &Schema::Never; never } }'),
        'check-place_of': ('check.rt', 'return Some(i);', 'let place = i;\n            return Some(place);'),
        'lexicons-invalid': ('lexicons.rt', 'message.push_str(middle);', '{ let more = middle; message.push_str(more); }'),
    },
]
