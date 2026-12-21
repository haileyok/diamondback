#!/usr/bin/env python3
"""Names that two branches took without knowing of each other, and that git merges without a word.

    tools/clash.py HEAD BRANCH...       compares each two of them, by what both added since they parted. Only reads.
    tools/clash.py --letters BRANCH...  also says which letters no row's key begins with on any of them

It ends with 1 if it finds something, and with 2 if it can't be relied on: before it looks, it has to find what is planted in CONTROL. It is here for what happened once: `c/` was
the row of an import that is under way on one branch, and on another one the row of the networks somebody signs in from. rows.rt merged by itself. A sign-in during an import would
have removed what keeps half a repository from being activated.

It looks at the .rt files of crates/ (not at their tests) for
- a text in quotes that is new on both: keys of rows, routes, settings, limits, labels of MACs, names of draws, scopes;
- a row's key that both build anew, or that is new on one and begins like another one on the other, as a scan of the shorter one gives both;
- a member that both added to the same row (rows.rt);
- two constants with one value in the same file, if they are bytes or texts, as the kinds of records in a file are;
- a text that both use more often than before, in the same file. That may be no more than a coincidence.

What it can't see: one word with two meanings that was there before the branches parted, numbers that aren't constants, what is put together from pieces, and anything outside of crates/.
Whether a name that it finds is a mistake, a person has to say."""
import collections, itertools, pathlib, re, string, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parents[1]
TEXT = re.compile(r'"((?:[^"\\]|\\.)+)"')
KEY = re.compile(r'"([a-z]/[^" ]*)"')
CONSTANT = re.compile(r"\bconst (\w+): ([^=;]+) = ([^;]+);")
MEMBER = re.compile(r'\.\w+\("([^"]+)"')


def git(*command):
    return subprocess.run(["git", "-C", str(ROOT), *command], capture_output=True, text=True, errors="replace", check=True).stdout


def code(text):
    """Without comments, and without the tests at the end."""
    text = re.split(r"\n#\[cfg\(test\)\]\n(?:pub(?:\(crate\))? )?mod ", text)[0]
    lines = (re.sub(r"\s//.*", "", line) for line in text.split("\n") if not line.strip().startswith("//"))
    return "\n".join(line.replace("'\"'", "''") for line in lines)


def read(commit):
    paths = [path for path in git("ls-tree", "-r", "--name-only", commit, "crates").split("\n") if path.endswith(".rt")]
    if not any(path.endswith("/rows.rt") for path in paths):
        sys.exit(f"{commit} has no rows.rt, so this looks in the wrong place")
    # All at once, as each is a process of its own otherwise.
    found = subprocess.run(["git", "-C", str(ROOT), "cat-file", "--batch"], input="".join(f"{commit}:{path}\n" for path in paths).encode(), capture_output=True, check=True).stdout
    files, at = {}, 0
    for path in paths:
        end = found.index(b"\n", at)
        size = int(found[at:end].split()[2])
        files[path] = code(found[end + 1:end + 1 + size].decode(errors="replace"))
        at = end + 1 + size + 1
    return files


class Names:
    def __init__(self, files):
        self.texts, self.uses, self.keys, self.members, self.constants = collections.defaultdict(set), collections.Counter(), {}, collections.defaultdict(set), set()
        for path, text in files.items():
            for line in text.split("\n"):
                for found in TEXT.findall(line):
                    self.texts[found].add(f"{path}: {line.strip()[:140]}")
                    self.uses[path, found] += 1
                for found in KEY.findall(line):
                    # Of one that is put together, what stands before the first piece.
                    self.keys.setdefault(found.split("{")[0], f"{path}: {line.strip()[:140]}")
            for name, kind, value in CONSTANT.findall(text):
                if "u8" in kind or "str" in kind:
                    self.constants.add((path, name, value))
            if path.endswith("/rows.rt"):
                for row, body in re.findall(r"\nimpl (\w+) \{(.*?)\n\}", text, re.S):
                    self.members[row].update(MEMBER.findall(body))


def clashes(base, one, other):
    """What both took, as (what it is, where it is on the one, where on the other)."""
    found = []
    both = [text for text in one.texts if text in other.texts and text not in base.texts]
    for text in both:
        if one.texts[text] == other.texts[text]:
            continue  # The same line on both: somebody has taken it over.
        found.append((f'both have the new text "{text}"', min(one.texts[text] - other.texts[text], default=min(one.texts[text])), min(other.texts[text] - one.texts[text], default=min(other.texts[text]))))
    for key in (one.keys.keys() & other.keys.keys()) - base.keys.keys():
        if one.keys[key] != other.keys[key] and not any(text.startswith(key) for text in both):
            found.append((f"both build a new key that begins with {key}", one.keys[key], other.keys[key]))
    for first, second, is_turned in ((one, other, False), (other, one, True)):
        for key in first.keys.keys() - base.keys.keys():
            for longer in second.keys:
                is_said = is_turned and longer not in base.keys
                if key != longer and not is_said and (key.startswith(longer) or longer.startswith(key)):
                    places = [first.keys[key], second.keys[longer]]
                    found.append((f"the new key {key} and {longer} begin alike", *(reversed(places) if is_turned else places)))
    for row in one.members:
        for member in (one.members[row] - base.members[row]) & (other.members[row] - base.members[row]):
            found.append((f"both added the member {member} to the row {row}", "", ""))
    known = {constant[:2] for constant in base.constants}
    for path, name, value in one.constants:
        for path2, name2, value2 in other.constants:
            if path == path2 and value == value2 and name != name2 and (path, name) not in known and (path2, name2) not in known:
                found.append((f"both have a new constant with the value {value}", f"{path}: {name}", f"{path}: {name2}"))
    for (path, text), count in one.uses.items():
        before = base.uses[path, text]
        if before and count > before and other.uses[path, text] > before and one.texts[text] != other.texts[text]:
            found.append((f'both use "{text}" more often than before in {path}', "", ""))
    return sorted(found)


BEFORE = 'pub const ACCOUNT: &[u8] = b"a/";\npub fn blob(cid: &str) -> Vec<u8> {\n    format!("f/{}", cid)\n}\n\nimpl Grant {\n    fn write() {\n        Members::new().text("app", a).done()\n    }\n}\n'
# The one that was there, and one of each other kind. The words are what has to be in the answer.
CONTROL = [
    ('const COMING: &[u8] = b"c/";', 'const NETWORKS: &[u8] = b"c/";', 'text "c/"'),
    ('format!("v/{}/", name)', 'format!("v/{}", code)', "new key that begins with v/"),
    ('const ALL: &[u8] = b"f";\nformat!("j/x/{}", name)', 'const J: &[u8] = b"j/";', "j/x/ and j/ begin alike"),
    ('const A: u8 = 7;', 'const B: u8 = 7;', "constant with the value 7"),
    ('server.limits.count("a/", ip);', 'turn.draw("a/", 8);', 'use "a/" more often'),
]


def is_reliable():
    names = lambda text: Names({"crates/server/src/rows.rt": code(text)})
    base = names(BEFORE)
    for one, other, word in CONTROL:
        # A comment and a test that have it are no use of it.
        quiet = clashes(base, names(BEFORE + one + "\n"), names(BEFORE + f"// {other}\n#[cfg(test)]\nmod tests {{\n{other}\n}}\n"))
        if quiet or not any(word in what for what, *_ in clashes(base, names(BEFORE + one + "\n"), names(BEFORE + other + "\n"))):
            return False
    one, other = (BEFORE.replace(".done()", f'{more}.done()') for more in ('.number("until", 1)', '.text("until", b)'))
    return any("member until to the row Grant" in what for what, *_ in clashes(base, names(one), names(other)))


def main():
    arguments = sys.argv[1:]
    asks = "--letters" in arguments
    branches = [it for it in arguments if it != "--letters"]
    if not is_reliable():
        print("it doesn't find what is planted in CONTROL, so what it says is worth nothing")
        return 2
    if len(branches) < 2 or any(it.startswith("-") for it in branches):
        print(__doc__)
        return 2
    for branch in branches:
        if subprocess.run(["git", "-C", str(ROOT), "rev-parse", "-q", "--verify", branch + "^{commit}"], capture_output=True).returncode:
            print(f"there is no {branch} here")
            return 2
    names = {branch: Names(read(branch)) for branch in branches}
    count = 0
    for one, other in itertools.combinations(branches, 2):
        commit = git("merge-base", one, other).strip()
        base = names.setdefault(commit, None) or Names(read(commit))
        names[commit] = base
        found = clashes(base, names[one], names[other])
        count += len(found)
        new = [len(names[it].texts.keys() - base.texts.keys()) for it in (one, other)]
        print(f"{one} and {other}, parted at {commit[:8]}, {new[0]} and {new[1]} new texts: {len(found) or 'nothing'}")
        for what, *places in found:
            print("    " + what, *(f"        {place}" for place in places if place), sep="\n")
    if asks:
        taken = {key[0] for branch in branches for key in names[branch].keys}
        print("no key of a row begins with:", " ".join(sorted(set(string.ascii_lowercase) - taken)) or "all letters are taken")
    return 1 if count else 0


if __name__ == "__main__":
    sys.exit(main())
