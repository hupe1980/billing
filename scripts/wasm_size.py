#!/usr/bin/env python3
"""Size budget and linkage check for the WebAssembly reference consumers (`just size`).

    wasm_size.py check BUDGETS NAME=STRIPPED.wasm:NAMED.wasm ...
    wasm_size.py names NAMED.wasm

`check` prints each consumer's stripped size against its budget and fails when a
size is above its budget, when a consumer named in WIDE_FREE links any function of
the 256-bit arithmetic, or when one named in WIDE_USED links none (so the rule
cannot pass vacuously). Function names come from the module's `name` section, so
the NAMED build must be unstripped. Standard library only.
"""

import re
import sys

# A consumer that never reduces a ratio links none of these; one that does, some.
WIDE = re.compile(r"billing.*wide|ratio_units_wide")
WIDE_FREE = {"minimal"}
WIDE_USED = {"vat"}


def leb(data, i):
    """An unsigned LEB128 at `i`: (value, next index)."""
    value = shift = 0
    while True:
        byte = data[i]
        i += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if byte < 0x80:
            return value, i


def function_names(path):
    """Every function name in the module's `name` section (subsection 1)."""
    data = open(path, "rb").read()
    if data[:4] != b"\0asm":
        sys.exit(f"✗ {path}: not a WebAssembly module")
    names, i = [], 8
    while i < len(data):
        section, i = data[i], i + 1
        size, i = leb(data, i)
        end = i + size
        if section == 0:
            length, j = leb(data, i)
            if data[j : j + length] == b"name":
                j += length
                while j < end:
                    sub, j = data[j], j + 1
                    sub_size, j = leb(data, j)
                    sub_end = j + sub_size
                    if sub == 1:
                        count, j = leb(data, j)
                        for _ in range(count):
                            _, j = leb(data, j)
                            n, j = leb(data, j)
                            names.append(data[j : j + n].decode("utf-8", "replace"))
                            j += n
                    j = sub_end
        i = end
    return names


def read_budgets(path):
    budgets = {}
    for line in open(path, encoding="utf-8"):
        line = line.split("#", 1)[0].split()
        if line:
            budgets[line[0]] = int(line[1])
    return budgets


def check(budgets_path, specs):
    budgets = read_budgets(budgets_path)
    failed = False
    print(f"{'consumer':<10} {'bytes':>8} {'budget':>8} {'headroom':>9}")
    for spec in specs:
        name, files = spec.split("=", 1)
        stripped, named = files.split(":", 1)
        size = len(open(stripped, "rb").read())
        budget = budgets.get(name)
        if budget is None:
            print(f"✗ {name}: no budget in {budgets_path}")
            failed = True
            continue
        print(f"{name:<10} {size:>8} {budget:>8} {100 * (budget - size) / budget:>8.1f}%")
        if size > budget:
            print(f"✗ {name}: {size} bytes is over its budget of {budget}")
            failed = True
        wide = [n for n in function_names(named) if WIDE.search(n)]
        if not function_names(named):
            print(f"✗ {name}: {named} has no name section (build it unstripped)")
            failed = True
        elif name in WIDE_FREE and wide:
            print(f"✗ {name}: links the 256-bit arithmetic: {', '.join(wide[:5])}")
            failed = True
        elif name in WIDE_USED and not wide:
            print(f"✗ {name}: links no 256-bit arithmetic, so the linkage check proves nothing")
            failed = True
    if failed:
        sys.exit(1)
    print("✓ every reference consumer within its budget; the 256-bit arithmetic only where a ratio is reduced")


def main(argv):
    if len(argv) >= 3 and argv[1] == "check":
        check(argv[2], argv[3:])
    elif len(argv) == 3 and argv[1] == "names":
        print("\n".join(function_names(argv[2])))
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv)
