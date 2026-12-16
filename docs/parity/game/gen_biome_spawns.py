"""Biome 別のスポーン一覧 (natural_mob_spawns) を TSV に書き出す。

使い方: python docs/parity/game/gen_biome_spawns.py <biome json ディレクトリ> crates/composter-data/data/biome_spawns.tsv
列: biome, category, type, weight, min, max
第3引数を渡すと creature_world_gen_spawn_probability を持つ群系だけ (biome, 確率) で書き出す。
"""
import glob
import json
import os
import sys


def count_range(count):
    if isinstance(count, int):
        return count, count
    return count["min_inclusive"], count["max_inclusive"]


def main():
    src, dst = sys.argv[1], sys.argv[2]
    rows = []
    chances = []
    for path in sorted(glob.glob(os.path.join(src, "*.json"))):
        name = "minecraft:" + os.path.basename(path)[:-5]
        attrs = json.load(open(path, encoding="utf-8"))["attributes"]
        chance = attrs.get("minecraft:gameplay/creature_world_gen_spawn_probability")
        if chance is not None:
            chances.append((name, chance))
        spawns = attrs.get("minecraft:gameplay/natural_mob_spawns")
        if not spawns:
            continue
        for category, entries in spawns["argument"]["spawns_by_category"].items():
            for e in entries:
                lo, hi = count_range(e["count"])
                rows.append((name, category, e["type"], e["weight"], lo, hi))
    with open(dst, "w", encoding="utf-8", newline="\n") as out:
        for row in rows:
            out.write("\t".join(str(v) for v in row) + "\n")

    if len(sys.argv) > 3:
        with open(sys.argv[3], "w", encoding="utf-8", newline="\n") as out:
            for name, chance in chances:
                out.write(f"{name}\t{chance}\n")


main()
