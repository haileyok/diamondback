"""The bugs that the proofs of members.rt and error.rt were tried on: tools/rattle/plant.py json tools/data/planted/json_members.py. json_members_harmless.py has the
changes that are none, and tools/data/mutants.py --planted says what the tests notice.

`place`, `unexpected_token` and `push_units` promise only that no index is out of range and no count goes over, so only bugs that break that are here for them. The tests
have the messages themselves.

Without its two `with_capacity`, `ordered` does the same and takes twice the memory. No proof can tell. json_memory.rs notices the first, and not the second, which costs less."""
ROUNDS = [
    {
        # A repeated key stays there twice.
        'members-settle': ('members.rt', '{ latest(members) }', '{ members }'),
        # It keeps its first value.
        'members-latest': ('members.rt', 'latest[place].1 = value;', 'let _ = value;'),
        # The indices stay in the order in which they came.
        'members-ordered': ('members.rt', '|it| (it.0, it.1)', '|it| (it.1, it.0)'),
        # The first two of many keys aren't compared.
        'members-has_repeat': ('members.rt', 'let mut i = 1;', 'let mut i = 2;'),
        # Each member is the first with its key.
        'members-first_places': ('members.rt', 'firsts[place] = first;', 'firsts[place] = place;'),
        # They aren't sorted. Its answer names what the sort gives, so this is refused by a name alone.
        'members-by_key': ('members.rt', 'sorted.sort_unstable();\n', ''),
        # More than there are, for one index
        'members-count_indices': ('members.rt', 'count += 1;', 'count += 2;'),
        # Past the end, for a text of one byte and `end` 1
        'error-place': ('error.rt', 'let c = text[at];', 'let c = text[at + 1];'),
        # Below 0, for a long text with the token at 10
        'error-unexpected_token': ('error.rt', 'start = position - 10;', 'start = position - 11;'),
        # The second cut is after the end of the first part, for every character.
        'error-push_units': ('error.rt', 'text.split_at(at).0.split_at(first).1', 'text.split_at(first).0.split_at(at).1'),
        'error-into_text': ('error.rt', 'Ok(text) => text,', 'Ok(_) => String::new(),'),
        'error-impl-JsonError-message': ('error.rt', 'JsonError::Data(message) => message.clone(),', 'JsonError::Data(_) => String::new(),'),
    },
    {
        # Array indices don't come first.
        'members-settle': ('members.rt', '{ ordered(members) }', '{ latest(members) }'),
        # After a repeated key, the next new one gets the place after its own.
        'members-latest': ('members.rt', 'places.push(latest.len());', 'places.push(places.len());'),
        # Of 3 and 2 the first one stays first.
        'members-ordered': ('members.rt', 'indices.push((index, place, member));', 'indices.push((index / 2, place, member));'),
        # Of few keys, neighbours aren't compared.
        'members-has_repeat': ('members.rt', 'let mut j = i + 1;', 'let mut j = i + 2;'),
        # The place among the sorted keys, and not the member's
        'members-first_places': ('members.rt', 'first = place;', 'first = i;'),
        # Two members have the same place.
        'members-by_key': ('members.rt', 'sorted.push((key.as_str(), place));', 'sorted.push((key.as_str(), place / 2));'),
        # More units than twice the bytes, for four letters
        'error-place': ('error.rt', 'place.units += units;', 'place.units += units + at;'),
        # A place after the end, for the third of three bytes
        'error-unexpected_token': ('error.rt', 'let position = place(text, at).units;', 'let position = place(text, at * 2).units;'),
        # Past the end, for a text of one byte
        'error-push_units': ('error.rt', 'let width = units_of(text[at]);\n        at += 1;', 'at += 1;\n        let width = units_of(text[at]);'),
        # Nothing is said of what isn't UTF-8. No message here has such bytes, so only the contract can tell: it is false for [0xff].
        'error-into_text': ('error.rt', 'Err(error) => lossy(error.into_bytes().as_slice()),', 'Err(_) => String::new(),'),
        'error-impl-JsonError-message': ('error.rt', '"Input is too deeply nested"),', '"Input is nested too deeply"),'),
    },
    {
        # A new key gets no value.
        'members-latest': ('members.rt', 'latest.push((key, value));', 'latest.push((key, Json::Null));'),
        # The indices are lost.
        'members-ordered': ('members.rt', 'indices.push((index, place, member));', 'others.push(member);'),
        # Of many sorted keys, only the first and second, the third and fourth and so on are compared.
        'members-has_repeat': ('members.rt', 'i += 1;\n        }\n        return false;', 'i += 2;\n        }\n        return false;'),
        'members-first_places': ('members.rt', 'let mut first = 0;\n    let mut i = 0;', 'let mut first = 0;\n    let mut i = 1;'),
        # From the 21st on, the places start again.
        'members-by_key': ('members.rt', 'sorted.push((key.as_str(), place));', 'sorted.push((key.as_str(), place % 20));'),
    },
]
