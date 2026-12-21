"""Checks crates/lexicon/specs/Types.antt.later against stand-ins for the types that the compiler will generate."""
import json, os, pathlib, subprocess, sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import paths  # noqa: E402
root = pathlib.Path(sys.argv[1]) / "crates"
work = pathlib.Path(os.environ["ANTT_CACHE_DIR"]).parent / "specs-projects/types-try"
(work / "src").mkdir(parents=True, exist_ok=True)
def data(name, *constructors):
    return f"pub data {name} : Type 0 where\n" + "".join(f"  {c.partition(' ')[0]} : {c.partition(' ')[2] + ' → ' if ' ' in c else ''}{name}\n" for c in constructors) + "\n"
def record(name, *fields):
    return f"pub record {name} : Type 0 where\n" + "".join(f"  pub {f}\n" for f in fields) + "\n"
HEAD = "from Prim.Native.Nat use ℕ\nfrom RattleIntegers.Integer use ℤ\nfrom RattleOwnership.References use RefValue\nfrom std.Bool use Bool as Truth\nfrom std.List use List\nfrom std.Option use Option\n"
(work / "src/JsonTypes.antt").write_text(HEAD + """
mutual
  pub data json-Json : Type 0 where
    Null : json-Json
    Bool : Truth → json-Json
    Number : List ℕ → json-Json
    Text : List ℕ → json-Json
    Surrogates : List ℕ → json-Json
    Array : json-Json-list → json-Json
    Object : json-Json-Object-pair-list → json-Json

  pub data json-Json-list : Type 0 where
    json-Json-list-nil : json-Json-list
    json-Json-list-cons : json-Json → json-Json-list → json-Json-list

  pub data json-Json-Object-pair-list : Type 0 where
    json-Json-Object-pair-list-nil : json-Json-Object-pair-list
    json-Json-Object-pair-list-cons :
        json-Json-Object-pair → json-Json-Object-pair-list → json-Json-Object-pair-list

  pub data json-Json-Object-pair : Type 0 where
    json-Json-Object-pair-make : List ℕ → json-Json → json-Json-Object-pair
""")
(work / "src/LexTypes.antt").write_text(HEAD + "from Run.JsonTypes use json-Json\n\n"
    + data("check-Mode", "Check", "Read")
    + data("formats-Format", *"AtIdentifier AtUri Cid Datetime Did Handle Language Nsid RecordKey SpaceRef Tid Uri".split())
    + data("graphemes-Class", *"Other Cr Lf Control Extend Joiner Regional Prepend SpacingMark Leading Vowel Trailing OpenSyllable ClosedSyllable Pictograph Consonant Linker ConjunctExtend".split())
    + record("graphemes-Before", "last : graphemes-Class", *(f"{f} : Truth" for f in "is_half_flag is_pictograph is_joined is_consonant is_linked".split()))
    + data("issue-Step", "Key List ℕ", "Index ℕ")
    + record("issue-Issue", "message : List ℕ", "path : List issue-Step")
    + data("lexicons-Validity", "Valid", "Unknown", "Invalid List ℕ")
    + data("schema-KeyRule", "Any", "Tid", "Nsid", "Literal List ℕ")
    + record("schema-TextRules", *(f"{f} : Option ℕ" for f in "min_length max_length min_graphemes max_graphemes".split()), "format : Option formats-Format")
    + record("schema-Property", "name : List ℕ", "schema : ℕ", "is_required : Truth", "is_nullable : Truth")
    + data("schema-Schema", "Text schema-TextRules", "Integer Option ℤ → Option ℤ", "Boolean", "OneOf List json-Json", "Token List ℕ",
           "Bytes Option ℕ → Option ℕ", "Link", "Blob Option (List (List ℕ)) → Option ℤ", "Array ℕ → Option ℕ → Option ℕ",
           "Object Option (List ℕ) → List schema-Property", "Record schema-KeyRule → List ℕ → ℕ", "Union List (List ℕ × ℕ) → Truth",
           "Unknown", "Default json-Json → ℕ", "Never")
    + record("schema-Method", "parameters : List schema-Property", "input : Option ℕ")
    + record("schema-Schemas", "all : List schema-Schema", "names : List (List ℕ × ℕ)", "methods : List (List ℕ × schema-Method)")
    + data("shape-Shape", "Link RefValue (List ℕ)", "Bytes ℕ", "Object RefValue (List (List ℕ × json-Json))", "Other"))
source = (root / "json/specs/Types.antt.later").read_text()
(work / "src/JsonData.antt").write_text("""from Prim.Native.Nat use ℕ
from Rattle.json.specs.Data use
    Array, Bool, Items, Json, Members, Null, Number, Object, Surrogates, Text, item_then,
    member_then, no_items, no_members
from Run.JsonTypes use
    Array, Bool, Null, Number, Object, Surrogates, Text, json-Json, json-Json-Object-pair-list,
    json-Json-Object-pair-list-cons, json-Json-Object-pair-list-nil, json-Json-Object-pair-make,
    json-Json-list, json-Json-list-cons, json-Json-list-nil
from RattleOwnership.References use RefValue
from std.List use List, [], ◌∷◌

""" + source[source.index("abbrev mutual"):source.index("abbrev pub special_data")])
types = (root / "lexicon/specs/Types.antt.later").read_text()
for old, new in [("pub from Rattle.json.specs use\n    are_sound, are_sound_members, borrowed_json, is_sound, is_wtf8, json_data, member_of, members_data\n",
                  "pub from Rattle.json.specs use are_sound, are_sound_members, is_sound, is_wtf8, member_of\npub from Run.JsonData use borrowed_json, json_data, members_data\n"),
                 ("from Rattle.json.specs.Types use json_data, members_data\n", ""),
                 ("pub from Rattle.cbor.specs use optional\n", ""),
                 ("Rattle.json.types", "Run.JsonTypes"), ("Rattle.lexicon.types", "Run.LexTypes")]:
    assert old in types, old
    types = types.replace(old, new)
(work / "src/Types.antt").write_text(types)
(work / "src/Lib.antt").write_text("pub mod JsonTypes\npub mod LexTypes\npub mod JsonData\npub mod Types\n")
project = json.loads((work.parent / "lexicon/antt-project.json").read_text())
project["name"] = "Run"
project["mounts"]["Rattle.lexicon.specs"] = str(work.parent / "lexicon")
(work / "antt-project.json").write_text(json.dumps(project))
antt = paths.RATTLE_REPO / "rattle/build/cargo/release/antt"
sys.exit(subprocess.run([*paths.GENTLY, antt, "check", "src"], cwd=work).returncode)
