#!/usr/bin/env python3
"""Turn the IME1.0 language packs into crates/gos-ime/data/templates.tsv.

    build_templates.py <IME1.0/01_Source/language-packs> <output.tsv>

One line per (language)-[offers {weight}]->(template) edge:
extensions, trigger, weight, label, text.  `\\n` marks line breaks and `$0` the
caret; other placeholders become their own name.
"""
import json
import pathlib
import re
import sys

source, output = map(pathlib.Path, sys.argv[1:])
lines = []
for path in sorted(source.glob("*.json")):
    pack = json.loads(path.read_text(encoding="utf-8"))
    extensions = ",".join(e.lstrip(".") for e in pack["accepted_extensions"])
    for trigger in pack["triggers"]:
        for candidate in trigger["candidates"]:
            text = candidate["text"].replace("${cursor}", "$0")
            text = re.sub(r"\$\{([^}]+)\}", r"\1", text)
            assert "\t" not in text and "\\n" not in text, trigger["id"]
            fields = [extensions, trigger["pattern"], str(trigger["weight"]), candidate["label"], text.replace("\n", "\\n")]
            lines.append("\t".join(fields))
output.write_text("\n".join(lines) + "\n", encoding="utf-8")
print(len(lines), "templates")
