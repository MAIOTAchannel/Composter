"""Reference implementation of the bridge resource formats (phase 1 stopgap).

The Rust side (gen-blocks and friends in crates/composter-bukkit) is the long-term generator; both must
produce byte-identical files. Run from the repository root:
    python bridge/gen/gen_resources.py
Reads .reference/java-26.3 (git-ignored vanilla reports) and writes
bridge/src/main/resources/{composter-blocks.tsv,composter-items.tsv,composter-enchantments.tsv}.
"""
import json, os, glob

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), '..', '..'))
REF = os.path.join(ROOT, '.reference', 'java-26.3')
OUT = os.path.join(ROOT, 'bridge', 'src', 'main', 'resources')


def strip(n):
    return n[len('minecraft:'):] if n.startswith('minecraft:') else n


def blocks():
    data = json.load(open(os.path.join(REF, 'reports', 'blocks.json'), encoding='utf-8'))
    rows = []
    for name, b in data.items():
        ids = [s['id'] for s in b['states']]
        first, last = min(ids), max(ids)
        assert last - first + 1 == len(ids)
        default = next(s['id'] for s in b['states'] if s.get('default'))
        # properties sorted by name = state id order (first property slowest, last fastest)
        props = b.get('properties', {})
        spec = ';'.join(k + '=' + ','.join(props[k]) for k in sorted(props))
        rows.append((first, last, default, strip(name), spec))
    rows.sort()
    with open(os.path.join(OUT, 'composter-blocks.tsv'), 'w', encoding='utf-8', newline='\n') as f:
        for first, last, default, name, spec in rows:
            f.write(f'{name}\t{first}\t{last}\t{default}\t{spec}\n')
    return len(rows)


def items():
    reg = json.load(open(os.path.join(REF, 'reports', 'registries.json'), encoding='utf-8'))
    entries = reg['minecraft:item']['entries']
    rows = []
    for name, e in entries.items():
        comp_path = os.path.join(REF, 'reports', 'minecraft', 'components', 'item', strip(name) + '.json')
        stack, dmg = 64, 0
        if os.path.exists(comp_path):
            c = json.load(open(comp_path, encoding='utf-8')).get('components', {})
            stack = c.get('minecraft:max_stack_size', 64)
            dmg = c.get('minecraft:max_damage', 0)
        rows.append((e['protocol_id'], strip(name), stack, dmg))
    rows.sort()
    with open(os.path.join(OUT, 'composter-items.tsv'), 'w', encoding='utf-8', newline='\n') as f:
        for pid, name, stack, dmg in rows:
            f.write(f'{name}\t{pid}\t{stack}\t{dmg}\n')
    return len(rows)


def enchantments():
    rows = []
    for p in glob.glob(os.path.join(REF, 'data', 'minecraft', 'enchantment', '*.json')):
        name = os.path.basename(p)[:-5]
        rows.append((name, json.load(open(p, encoding='utf-8')).get('max_level', 1)))
    rows.sort()
    with open(os.path.join(OUT, 'composter-enchantments.tsv'), 'w', encoding='utf-8', newline='\n') as f:
        for i, (name, ml) in enumerate(rows):
            f.write(f'{name}\t{i}\t{ml}\n')
    return len(rows)


def sounds():
    reg = json.load(open(os.path.join(REF, 'reports', 'registries.json'), encoding='utf-8'))
    names = sorted(strip(n) for n in reg['minecraft:sound_event']['entries'])
    with open(os.path.join(OUT, 'composter-sounds.txt'), 'w', encoding='utf-8', newline='\n') as f:
        for n in names:
            f.write(n + '\n')
    return len(names)


if __name__ == '__main__':
    print('blocks', blocks(), 'items', items(), 'enchantments', enchantments(), 'sounds', sounds())
