"""Changes that are no bugs, beside json_members.py: tools/rattle/plant.py json tools/data/planted/json_members_harmless.py. See json_document_harmless.py."""
ROUNDS = [
    {
        'members-settle': ('members.rt', 'if has_index(members.as_slice()) { ordered(members) } else { members }', 'let it = if has_index(members.as_slice()) { ordered(members) } else { members };\n    it'),
        'members-latest': ('members.rt', 'latest[place].1 = value;\n            places.push(place);', 'places.push(place);\n            latest[place].1 = value;'),
        'members-ordered': ('members.rt', '|it| (it.0, it.1)', '|it| (it.0, it.1, 0u8)'),
        'members-has_repeat': ('members.rt', 'i += 1;\n        }\n        return false;', 'i = 1 + i;\n        }\n        return false;'),
        # Each place is written.
        'members-first_places': ('members.rt', 'firsts.resize(members.len(), 0);', 'firsts.resize(members.len(), 1);'),
        'members-by_key': ('members.rt', 'let place = sorted.len();\n        sorted.push((key.as_str(), place));', 'sorted.push((key.as_str(), sorted.len()));'),
        'members-count_indices': ('members.rt', 'count += 1;', 'count = 1 + count;'),
        'error-place': ('error.rt', 'place.units += units;\n        place.column += units;', 'place.column += units;\n        place.units += units;'),
        'error-unexpected_token': ('error.rt', 'end = position + 10;', 'end = 10 + position;'),
        'error-push_units': ('error.rt', 'units += width;', 'units = width + units;'),
        'error-into_text': ('error.rt', 'Ok(text) => text,', 'Ok(valid) => valid,'),
        'error-impl-JsonError-message': ('error.rt', 'JsonError::Data(message) => message.clone(),', 'JsonError::Data(message) => String::from(message.as_str()),'),
    },
    {
        'members-latest': ('members.rt', 'places.push(latest.len());\n            latest.push((key, value));', 'latest.push((key, value));\n            places.push(latest.len() - 1);'),
        'members-has_repeat': ('members.rt', 'let mut j = i + 1;', 'let mut j = 1 + i;'),
        'members-first_places': ('members.rt', 'let mut first = 0;', 'let mut first = 7;'),
        'error-place': ('error.rt', 'place.line += 1;', 'place.line = 1 + place.line;'),
        'error-push_units': ('error.rt', 'text.split_at(at).0.split_at(first).1', 'text.split_at(first).1.split_at(at - first).0'),
    },
    {
        # Only the place of a key's first member is ever read.
        'members-latest': ('members.rt', 'places.push(place);', 'places.push(first);'),
    },
]
