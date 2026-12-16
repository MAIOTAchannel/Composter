"""Regenerates docs/parity/game/BLOCK-BEHAVIOURS.md.

Enumerates the Block classes of the decompiled vanilla source (.reference/java-26.3) that override the
behaviour hooks, and states for each class and hook whether the Rust core covers it.  Random tick,
bone meal and scheduled-tick coverage is listed explicitly (see the sets below); the other hooks are
judged by whether the block's name occurs in crates/composter-core/src or crates/composter-blocks/src (a heuristic,
reported as `implemented` / `missing`).  `BEFORE_REF` is the git revision of the audit's starting point.

    python docs/parity/game/gen_block_behaviours.py [BEFORE_REF]
"""
import re, subprocess, sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
SRC = ROOT / ".reference/java-26.3/src/net/minecraft/world/level/block"
BEFORE_REF = sys.argv[1] if len(sys.argv) > 1 else "goal/full-parity"
SEARCH = ["crates/composter-core/src", "crates/composter-blocks/src"]
HOOKS = {
    "randomTick": r"void randomTick\(", "tick": r"void tick\(", "isRandomlyTicking": r"boolean isRandomlyTicking\(",
    "performBonemeal": r"void performBonemeal\(", "isValidBonemealTarget": r"boolean isValidBonemealTarget\(",
    "entityInside": r"void entityInside\(", "stepOn": r"void stepOn\(", "fallOn": r"void fallOn\(",
    "onProjectileHit": r"void onProjectileHit\(", "useItemOn": r"InteractionResult useItemOn\(",
    "useWithoutItem": r"InteractionResult useWithoutItem\(", "neighborChanged": r"void neighborChanged\(",
    "updateShape": r"BlockState updateShape\(", "onPlace": r"void onPlace\(",
    "onRemove": r"void affectNeighborsAfterRemoval\(|void onRemove\(",
}
RANDOM = ("randomTick", "isRandomlyTicking")
BONE = ("performBonemeal", "isValidBonemealTarget")

# Random-tick classes that the core handled before this round (crops, farmland, ore, lava, vines, ghast, copper, dripstone).
RT_BEFORE = {"BeetrootBlock", "CropBlock", "FarmlandBlock", "RedStoneOreBlock", "LiquidBlock", "VineBlock", "DriedGhastBlock",
             "PointedDripstoneBlock"} | {c for c in () }
RT_BEFORE_PREFIX = ("WeatheringCopper", "WeatheringLantern", "WeatheringLightning")
RT_AFTER_NEW = {"EyeblossomBlock", "FlowerPotBlock", "BambooSaplingBlock", "BambooStalkBlock", "BuddingAmethystBlock", "CactusBlock", "ChorusFlowerBlock", "CocoaBlock",
                "GrowingPlantHeadBlock", "IceBlock", "LeavesBlock", "MangrovePropaguleBlock", "MushroomBlock", "NetherWartBlock",
                "NyliumBlock", "PitcherCropBlock", "SaplingBlock", "SnowLayerBlock", "SpreadingSnowyBlock", "StemBlock",
                "SugarCaneBlock", "SweetBerryBushBlock", "TorchflowerCropBlock", "TurtleEggBlock"}
RT_APPROX = {
    "LeavesBlock": "distance は write_block の隣接フックで再計算（updateShape の遅延 tick を 1 tick で模擬）",
    "SpreadingSnowyBlock": "明るさ判定は light_opacity による近似",
    "CactusBlock": "支えを失った際の破壊は composter-blocks の連鎖で即時（vanilla は 1 tick 遅延）",
    "SugarCaneBlock": "同上", "BambooStalkBlock": "同上", "ChorusFlowerBlock": "同上",
    "IceBlock": "融解先と明るさ判定は block_light による",
}
RT_MISSING = {"NetherPortalBlock": "ピグリン湧き（難易度・ゲームルール）", "SpeleothemBlock": "硫黄スパイクの成長"}
# Bone meal targets handled by bonemeal.rs; the rest is missing.
BM_MISSING = {"GlowLichenBlock", "MossyCarpetBlock"}
BM_APPROX = {"GrassBlock": "草・花の分布は バイオーム別の簡易表（vanilla は placed feature）"}

def snake(name):
    name = re.sub(r"Block$", "", name)
    return re.sub(r"(?<!^)(?=[A-Z])", "_", name).lower()

def git_grep(ref, term):
    cmd = ["git", "grep", "-l", "-i", "-E", term] + ([ref, "--"] if ref else ["--"]) + SEARCH
    out = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True).stdout
    return any("/tests" not in l and not l.endswith("tests.rs") for l in out.splitlines())

cache = {}
def named(ref, cls):
    key = (ref, cls)
    if key not in cache:
        s = snake(cls)
        words = [w for w in s.split("_") if w not in ("abstract", "base")]
        term = "|".join({re.escape(s), re.escape(cls), re.escape("_".join(words))})
        cache[key] = git_grep(ref, term)
    return cache[key]

def classes():
    out = {}
    for f in sorted(SRC.glob("*.java")):
        t = f.read_text(encoding="utf8")
        m = re.search(r"class (\w+)(?:<[^>]*>)?(?: extends (\w+))?", t)
        if not m:
            continue
        hs = [h for h, p in HOOKS.items() if re.search(p, t)]
        if hs:
            out[m.group(1)] = hs
    return out

def status(cls, hook, after):
    if hook in RANDOM:
        if cls in RT_MISSING:
            return "missing", RT_MISSING[cls], "-"
        new = cls in RT_AFTER_NEW
        old = cls in RT_BEFORE or cls.startswith(RT_BEFORE_PREFIX)
        if not (new or old):
            return "missing", "", "-"
        if new and not after:
            return "missing", "", "-"
        if cls in RT_APPROX and after:
            return "approx", RT_APPROX[cls], "game/random_ticks/*.rs"
        return "implemented", "", "game/random_ticks.rs" if old else "game/random_ticks/*.rs"
    if hook in BONE:
        if cls in BM_MISSING or not after:
            return "missing", "", "-"
        if cls in BM_APPROX:
            return "approx", BM_APPROX[cls], "game/random_ticks/bonemeal.rs"
        return "implemented", "", "game/random_ticks/bonemeal.rs"
    found = named(BEFORE_REF if not after else None, cls)
    return ("implemented" if found else "missing"), "", ("crates/composter-core / composter-blocks" if found else "-")

def main():
    cl = classes()
    rows, before, after = [], Counter(), Counter()
    for cls, hs in sorted(cl.items()):
        for h in hs:
            b = status(cls, h, False)
            a = status(cls, h, True)
            before[b[0]] += 1
            after[a[0]] += 1
            rows.append((cls, h, b[0], a[0], a[1], a[2]))
    by_hook = {}
    for cls, h, b, a, note, f in rows:
        by_hook.setdefault(h, Counter())
        by_hook[h][(b, a)] += 1
    out = ["# ブロック挙動の網羅監査（Java 26.3）", "",
           "vanilla の `net.minecraft.world.level.block` で挙動フックを上書きしているブロッククラスを列挙し、コア（`composter-core` / `composter-blocks`）が実装しているかを表にしたもの。"
           "`python docs/parity/game/gen_block_behaviours.py` で再生成できる（`.reference` が必要）。", "",
           "## 判定の方法と限界", "",
           "- ランダムティック（`randomTick` / `isRandomlyTicking`）と骨粉（`performBonemeal` / `isValidBonemealTarget`）は、実装したクラスを明示した集合で判定する（確度が高い）。",
           "- その他のフック（`tick` / `useItemOn` / `entityInside` など）は、ブロック名がコアのソースに現れるかによる推定。名前が現れても個々のフックまで実装しているとは限らず、`implemented` は上限、`missing` は確実な未実装に近い。",
           "- `approx` は挙動はあるが vanilla と差があるもの（備考に差分）。", "",
           "## 集計（フック × クラスの組）", "",
           "| 区分 | 着手前 実装 | 着手前 未実装 | 着手後 実装 | 着手後 approx | 着手後 未実装 |", "|---|---|---|---|---|---|"]
    tot = Counter()
    for h in HOOKS:
        c = by_hook.get(h)
        if not c:
            continue
        bi = sum(v for (b, a), v in c.items() if b == "implemented")
        bm = sum(v for (b, a), v in c.items() if b == "missing")
        ai = sum(v for (b, a), v in c.items() if a == "implemented")
        aa = sum(v for (b, a), v in c.items() if a == "approx")
        am = sum(v for (b, a), v in c.items() if a == "missing")
        out.append(f"| `{h}` | {bi} | {bm} | {ai} | {aa} | {am} |")
    out.append(f"| **合計** | {before['implemented']} | {before['missing']} | {after['implemented']} | {after['approx']} | {after['missing']} |")
    out += ["", f"クラス数 {len(cl)}、組 {len(rows)}。", "", "## 残り（この表で未実装のランダムティック・骨粉）", ""]
    for c, why in RT_MISSING.items():
        out.append(f"- `{c}`: {why}")
    for c in sorted(BM_MISSING):
        out.append(f"- `{c}`: 骨粉")
    out += ["", "## 一覧", "", "| ブロッククラス | フック | 着手前 | 着手後 | ファイル | 備考 |", "|---|---|---|---|---|---|"]
    for cls, h, b, a, note, f in rows:
        out.append(f"| `{cls}` | `{h}` | {b} | {a} | {f} | {note} |")
    (ROOT / "docs/parity/game/BLOCK-BEHAVIOURS.md").write_text("\n".join(out) + "\n", encoding="utf8")
    print(before, after, len(rows))

main()
