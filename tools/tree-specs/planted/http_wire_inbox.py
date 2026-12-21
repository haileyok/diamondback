"""Bugs in inbox.rt of http_wire, each of which would lose bytes that a client sent, or show them twice or in another order. For run.py and noticed.py here."""
# The rounds from this one on change the text of a condition, and with it the names of goals and facts.
CONDITIONS = 6
ROUNDS = [
    {
        'inbox-impl-Inbox-new': ('inbox.rt', 'Inbox { bytes: Vec::new(), used: 0 }', 'let mut bytes = Vec::new();\n        bytes.push(13);\n        Inbox { bytes, used: 0 }'),
        # Bytes that were all used still count as waiting.
        'inbox-impl-Inbox-is_empty': ('inbox.rt', 'self.bytes.len() <= self.used', 'self.bytes.is_empty()'),
        'inbox-impl-Inbox-held': ('inbox.rt', 'self.bytes.capacity()', 'self.used'),
        # The bytes that came now are lost.
        'inbox-impl-Inbox-show': ('inbox.rt', '            self.bytes.extend_from_slice(new);\n        }\n        &', '        }\n        &'),
        # What was used before comes again.
        'inbox-impl-Inbox-keep': ('inbox.rt', 'self.used += used;', 'self.used = used;'),
    },
    {
        # A single byte is taken for none, and lost.
        'inbox-impl-Inbox-is_empty': ('inbox.rt', 'self.bytes.len() <= self.used', 'self.bytes.len() <= self.used || self.bytes.len() - self.used == 1'),
        'inbox-impl-Inbox-held': ('inbox.rt', 'self.bytes.capacity()', 'self.bytes.capacity() / 2'),
        # The end of what was left over stands there twice, once behind itself.
        'inbox-impl-Inbox-show': ('inbox.rt', '                self.bytes.truncate(left);\n', ''),
        # All of a read comes again.
        'inbox-impl-Inbox-keep': ('inbox.rt', '&new[used..]', 'new'),
    },
    {
        # Bytes that weren't used are passed over.
        'inbox-impl-Inbox-show': ('inbox.rt', 'self.bytes.truncate(left);\n                self.used = 0;', 'self.bytes.truncate(left);'),
        # What was all used comes again.
        'inbox-impl-Inbox-keep': ('inbox.rt', '        self.bytes = Vec::new();\n        self.used = 0;\n', '        self.used = 0;\n'),
    },
    {
        # What was used is shown again if nothing new came.
        'inbox-impl-Inbox-show': ('inbox.rt', '&self.bytes[self.used..]', '&self.bytes[..]'),
        'inbox-impl-Inbox-keep': ('inbox.rt', '        self.bytes = Vec::new();\n        self.used = 0;\n', '        self.bytes = Vec::new();\n'),
    },
    # Used bytes stand in the place of those that are left.
    {'inbox-impl-Inbox-show': ('inbox.rt', '                self.bytes.copy_within(self.used.., 0);\n', '')},
    # What it shows is right, and bytes that were used before come back afterwards.
    {'inbox-impl-Inbox-show': ('inbox.rt', '            return new;', '            self.used = 0;\n            return new;')},
    # ---- In conditions
    {
        # What waits is only shown when more comes, so the second of two requests gets no answer.
        'inbox-impl-Inbox-show': ('inbox.rt', 'if self.is_empty() {', 'if self.is_empty() || new.is_empty() {'),
        # The end of the new bytes comes again behind all that was left over.
        'inbox-impl-Inbox-keep': ('inbox.rt', 'if had_nothing && used < new.len() {', 'if used < new.len() {'),
    },
    # A single byte that is left over is lost.
    {'inbox-impl-Inbox-keep': ('inbox.rt', 'if had_nothing && used < new.len() {', 'if had_nothing && used < new.len() && new.len() - used > 1 {')},
]
NOT_COUNTED = []
HARMLESS = [
    {
        'inbox-impl-Inbox-new': ('inbox.rt', 'used: 0 }', 'used: 1 }'),
        'inbox-impl-Inbox-is_empty': ('inbox.rt', 'self.bytes.len() <= self.used', 'self.used >= self.bytes.len()'),
        'inbox-impl-Inbox-held': ('inbox.rt', 'self.bytes.capacity()', 'self.bytes.capacity() + 0'),
    },
    # antt refuses the ones from here on, whose proof has another shape.
    {
        'inbox-impl-Inbox-show': ('inbox.rt', '&self.bytes[self.used..]', '&self.bytes[self.used..self.bytes.len()]'),
        'inbox-impl-Inbox-keep': ('inbox.rt', 'self.used += used;', 'self.used = used + self.used;'),
    },
    {
        # It moves the rest one read later.
        'inbox-impl-Inbox-show': ('inbox.rt', 'if self.used > 0 {', 'if self.used > 1 {'),
        'inbox-impl-Inbox-keep': ('inbox.rt', '&new[used..]', '&new[used..new.len()]'),
    },
    {'inbox-impl-Inbox-show': ('inbox.rt', 'if !new.is_empty() {', 'if new.len() > 0 {')},
]
