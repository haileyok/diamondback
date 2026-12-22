"""Prints the code in the last mail to an address: code.py FOLDER ADDRESS WORDS BEFORE. For script.mjs, which waits for it as a person would look into their mailbox."""

import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import network  # noqa: E402

folder, address, words, before = sys.argv[1:]
mailbox = network.Network.__new__(network.Network)
mailbox.folder, mailbox.programs = pathlib.Path(folder), {}
print(mailbox.code(address, words, int(before)))
