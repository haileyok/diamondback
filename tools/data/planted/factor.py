"""The bugs that factor's proofs were tried on: tools/rattle/plant.py factor tools/data/planted/factor.py"""
ROUNDS = [
    {
        # An account with keys gets in without one, if this server isn't set up.
        'decide-with_keys': ('decide.rt', 'return Outcome::Unset;', 'return Outcome::In(Pass { account: facts.account, is_main: true, spent: None });'),
        'decide-touched': ('decide.rt', 'count <= key.last', 'count < key.last'),
        'decide-key_of': ('decide.rt', 'return Some(keys[i]);', 'return Some(keys[0]);'),
        'decide-spend': ('decide.rt', 'last: spent.count }', 'last: key.last }'),
        'decide-decide': ('decide.rt', 'is_main: false, spent', 'is_main: true, spent'),
        'answer-judge': ('answer.rt', 'nothing(Fault::Unsigned)', 'Answer { said: Said::Wrong }'),
        'answer-signed': ('answer.rt', "text.push(b'&');", "text.push(b'+');"),
        'answer-value_of': ('answer.rt', 'return Some(&fields[i].value);', 'return Some(&fields[i].name);'),
        'answer-says': ('answer.rt', 'None => false,', 'None => true, // planted'),
        'answer-names_no_other': ('answer.rt', '''        None => true,
    }''', '''        None => false,
    }'''),
        'answer-count': ('answer.rt', 'session * 1000000000 + touch', 'session * 100000000 + touch'),
        'answer-number': ('answer.rt', '(c - 48) as u64', '(c - 47) as u64'),
        'same-is_same': ('same.rt', 'difference |= a[i] ^ b[i]', 'difference = a[i] ^ b[i]'),
        'enrol-enrol': ('enrol.rt', 'Some(_) => Enrolment::Known', 'Some(_) => Enrolment::Ask'),
        'enrol-first_touch': ('enrol.rt', 'last: count', 'last: 0'),
        'answer-impl-Answer-none': ('answer.rt', 'nothing(Fault::Silent)', 'Answer { said: Said::Wrong }'),
    },
    {
        # A key's name is enough.
        'decide-with_keys': ('decide.rt', 'None => Outcome::Wrong,', 'None => Outcome::Ask,'),
        'decide-touched': ('decide.rt', 'return Outcome::Silent;', 'return Outcome::Used;'),
        'decide-decide': ('decide.rt', 'Password::Wrong => Outcome::Refused', 'Password::Wrong => Outcome::Touch'),
        'answer-judge': ('answer.rt', '&hmac_sha1(question.secret, &signed(fields))', '&hmac_sha1(question.nonce, &signed(fields))'),
        'answer-signed': ('answer.rt', 'extend_from_slice(&fields[i].value)', 'extend_from_slice(&fields[0].value)'),
        'enrol-first_touch': ('enrol.rt', 'return Enrolment::Silent;', 'return Enrolment::Ask;'),
        'enrol-enrol': ('enrol.rt', 'return Enrolment::Full;', 'return Enrolment::Ask;'),
    },
    {
        'decide-touched': ('decide.rt', 'Verdict::Nothing => Outcome::Silent,', 'Verdict::Nothing => Outcome::In(Pass { account, is_main: true, spent: None }),'),
        'decide-with_keys': ('decide.rt', 'return Outcome::Locked;', 'return Outcome::Wrong;'),
        'decide-decide': ('decide.rt', '            with_keys(facts)', '            Outcome::In(Pass { account: facts.account, is_main: true, spent: None })'),
        'answer-judge': ('answer.rt', '''    if !says(fields, b"otp", question.otp) || !says(fields, b"nonce", question.nonce) {
        return nothing(Fault::Other);
    }
''', ''),
    },
    {
        'answer-judge': ('answer.rt', '''    if !says(fields, b"status", b"OK") {
        return nothing(Fault::Undecided);
    }
''', ''),
    },
    {
        'answer-judge': ('answer.rt', '''    if !names_no_other(fields, b"otp", question.otp) || !names_no_other(fields, b"nonce", question.nonce) {
        return nothing(Fault::Other);
    }
''', ''),
    },
]
