#!/usr/bin/env python3
"""Summarise docs/FEATURE_PARITY.md: rows per section by status (IT/IU/P/NI).

    python3 scripts/parity_status.py            # table
    python3 scripts/parity_status.py --markdown # markdown table (paste into docs)
"""
import re, collections, sys
args = [a for a in sys.argv[1:] if not a.startswith('--')]
markdown = '--markdown' in sys.argv
s = open(args[0] if args else 'docs/FEATURE_PARITY.md').read()
sec = None
per = collections.defaultdict(collections.Counter)
tot = collections.Counter()
for l in s.splitlines():
    if l.startswith("## "):
        sec = l[3:].strip()
    m = re.match(r"\| ([A-Z]+(?:-[A-Z]+)?-\d+) \|.*\| (IT|IU|P|NI) \|\s*$", l)
    if m:
        per[sec][m.group(2)] += 1
        tot[m.group(2)] += 1
if markdown:
    print("| Area | Rows | IT | IU | P | NI |")
    print("|---|---|---|---|---|---|")
    for k, v in per.items():
        print(f"| {k} | {sum(v.values())} | {v['IT']} | {v['IU']} | {v['P']} | {v['NI']} |")
    print(f"| **Total** | {sum(tot.values())} | {tot['IT']} | {tot['IU']} | {tot['P']} | {tot['NI']} |")
else:
    for k, v in per.items():
        n = sum(v.values())
        print(f"{k[:42]:42s} {n:3d}  IT={v['IT']:2d} IU={v['IU']:2d} P={v['P']:2d} NI={v['NI']:2d}")
    print("TOTAL", sum(tot.values()), dict(tot))
