"""村人・行商人の取引テーブル (VillagerTrades / VillagerTradesTagsProvider) を TSV に書き出す。

使い方:
  python docs/parity/game/gen_villager_trades.py <.reference/java-26.3/src/net/minecraft> <registries.json> crates/composter-data/data/villager_trades.tsv

列 (タブ区切り): set, trade, wants, wants_count, wants2, wants2_count, gives, gives_count,
max_uses, xp, price_multiplier, modifier, villager_types, flags
- set: 取引セット名 (armorer/level_1, wandering_trader/common ...)。行の順序は HolderSet の順序。
- modifier: none / enchant_item / enchant_book / dyed / stew / tipped_arrow / long_invisibility / explorer_map
- wants の `minecraft:potion[water]` は potion_contents=water を要求する。
- flags: `double` は double_trade_price_enchantments あり。
"""
import json
import re
import sys

COLORS = [
    "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray",
    "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
]


# Items.java の定数名と登録名が違うもの
ALIASES = {"dry_tall_grass": "tall_dry_grass"}


def snake(camel):
    return re.sub(r"([A-Z])", lambda m: "_" + m.group(1).lower(), camel)


def balanced(text, open_at):
    """text[open_at] == '(' に対応する閉じ括弧の位置を返す。"""
    depth = 0
    for i in range(open_at, len(text)):
        c = text[i]
        if c == "(":
            depth += 1
        elif c == ")":
            depth -= 1
            if depth == 0:
                return i
    raise ValueError("unbalanced")


def split_args(s):
    out, depth, cur = [], 0, ""
    for c in s:
        if c in "(<":
            depth += 1
        elif c in ")>":
            depth -= 1
        if c == "," and depth == 0:
            out.append(cur.strip())
            cur = ""
        else:
            cur += c
    if cur.strip():
        out.append(cur.strip())
    return out


def item_name(expr):
    expr = expr.strip()
    m = re.fullmatch(r"Items\.([A-Z0-9_]+)(?:\.builtInRegistryHolder\(\))?", expr)
    if m:
        name = m.group(1).lower()
        return ALIASES.get(name, name)
    m = re.fullmatch(r"Items\.(WOOL|DYE|BANNER|BED|CARPET|DYED_CANDLE|DYED_TERRACOTTA|GLAZED_TERRACOTTA)\.(\w+)\(\)", expr)
    if m:
        color = snake(m.group(2))
        base = {
            "WOOL": "{}_wool", "DYE": "{}_dye", "BANNER": "{}_banner", "BED": "{}_bed",
            "CARPET": "{}_carpet", "DYED_CANDLE": "{}_candle", "DYED_TERRACOTTA": "{}_terracotta",
            "GLAZED_TERRACOTTA": "{}_glazed_terracotta",
        }[m.group(1)]
        return base.format(color)
    return None


class Trade:
    def __init__(self, wants, n, wants2, n2, gives, gn, uses, xp, mult, modifier="none", types="-", flags=""):
        self.row = [wants, n, wants2 or "-", n2, gives, gn, uses, xp, mult, modifier, types, flags]


def parse_cost(expr):
    m = re.fullmatch(r"new TradeCost\((.*)\)", expr.strip(), re.S)
    args = split_args(m.group(1))
    if args[0].startswith("Items.POTION.builtInRegistryHolder()"):
        return "potion[water]", 1
    count = int(args[1]) if len(args) > 1 else 1
    return item_name(args[0]), count


def parse_gives(expr):
    m = re.fullmatch(r"new ItemStackTemplate\((.*)\)", expr.strip(), re.S)
    args = split_args(m.group(1))
    return item_name(args[0]), int(args[1]) if len(args) > 1 else 1


TYPE_RE = re.compile(r"VillagerType\.([A-Z]+)")


def parse_builder(text):
    """VillagerTrade.builder(...)...build() の式から Trade を作る。"""
    start = text.index("VillagerTrade.builder(") + len("VillagerTrade.builder")
    end = balanced(text, start)
    args = split_args(text[start + 1:end])
    tail = text[end + 1:]
    if len(args) == 5:
        wants, gives = parse_cost(args[0]), parse_gives(args[1])
        wants2 = ("-", 0)
        rest = args[2:]
    else:
        wants, wants2, gives = parse_cost(args[0]), parse_cost(args[1]), parse_gives(args[2])
        rest = args[3:]
    uses, xp, mult = int(rest[0]), int(rest[1]), float(rest[2].rstrip("Ff"))
    modifier = "none"
    for token, name in [
        ("enchantedBook(", "enchant_book"), ("enchantedItem(", "enchant_item"), ("dyedItem(", "dyed"),
        ("SetStewEffectFunction", "stew"), ("SetRandomPotionFunction", "tipped_arrow"),
        ("LONG_INVISIBILITY", "long_invisibility"), ("ExplorationMapFunction", "explorer_map"),
    ]:
        if token in tail:
            modifier = name
            break
    # Decompilers may import SetStewEffectFunction.Builder and emit only Builder.
    if modifier == "none" and gives[0] == "suspicious_stew" and re.search(
        r"new\s+Builder\(\)\s*\.withEffect\(", tail
    ):
        modifier = "stew"
    types = "-"
    m = re.search(r"merchantPredicate\(villagerTypeRestriction\(villagerTypeHolderSet\(villagerVariants, (.*?)\)\)\)", tail, re.S)
    if m:
        types = ",".join(t.lower() for t in TYPE_RE.findall(m.group(1)))
    flags = "double" if "doubleTradePriceEnchantments" in tail else ""
    return Trade(wants[0], wants[1], wants2[0], wants2[1], gives[0], gives[1], uses, xp, mult, modifier, types, flags)


def main():
    src, reg, dst = sys.argv[1], sys.argv[2], sys.argv[3]
    items = {n.split(":")[1] for n in json.load(open(reg))["minecraft:item"]["entries"]}
    java = open(src + "/world/item/trading/VillagerTrades.java", encoding="utf-8").read()
    tags = open(src + "/data/tags/VillagerTradesTagsProvider.java", encoding="utf-8").read()

    trades = {}  # Java 定数名 -> Trade、色ファミリーは "NAME" -> [16 個]

    # --- 直接登録 ---
    body = java[java.index("public static void bootstrap"):]
    for m in re.finditer(r"(?:context\.)?register\(\s*(?:context,\s*)?([A-Z0-9_]+),\s*VillagerTrade\.builder", body):
        name = m.group(1)
        end = balanced(body, body.index("(", m.start()))
        trades[name] = parse_builder(body[m.start():end])
    # --- ヘルパー経由 ---
    def sell(cost_item, cost_n, give, give_n, uses, xp, mult=0.05, types="-"):
        return Trade(cost_item, cost_n, None, 0, give, give_n, uses, xp, mult, "none", types)

    for m in re.finditer(r"register\(\s*(?:context,\s*)?([A-Z0-9_]+),\s*(create\w+)\(([^;]*?)\)\s*\)\s*;", body):
        name, fn, argtext = m.groups()
        args = split_args(argtext)
        if fn == "createWanderingTraderCoralBlockSell":
            trades[name] = sell("emerald", 3, item_name(args[0]), 1, 8, 1)
        elif fn == "createWanderingTraderLogSell":
            trades[name] = sell("emerald", 1, item_name(args[0]), 8, 4, 1)
        elif fn == "createWanderingTraderFlowerSell":
            trades[name] = sell("emerald", 1, item_name(args[0]), 1, int(args[1]), 1)
        elif fn == "createWanderingTraderSeedSell":
            trades[name] = sell("emerald", 1, item_name(args[0]), 1, 12, 1)
        elif fn == "createWanderingTraderSaplingSell":
            trades[name] = sell("emerald", 5, item_name(args[0]), 1, 8, 1)
        elif fn == "createMasonStoneSell":
            trades[name] = sell("emerald", 1, item_name(args[0]), 4, 16, 10)
        elif fn == "createMasonStoneBuy":
            trades[name] = sell(item_name(args[0]), 16, "emerald", 1, 16, 20)
        elif fn == "createShepherdWoolBuy":
            trades[name] = sell(item_name(args[0]), 18, "emerald", 1, 16, 2)
        elif fn == "createShepherdDyeBuy":
            trades[name] = sell(item_name(args[0]), 12, "emerald", 1, 16, int(args[1]))
        elif fn == "createMasonBoatBuyTrade":
            types = ",".join(t.lower() for t in TYPE_RE.findall(argtext))
            trades[name] = sell(item_name(args[1]), 1, "emerald", 1, 12, 30, types=types)
        elif fn == "createCartographerBannerSell":
            types = ",".join(t.lower() for t in TYPE_RE.findall(argtext))
            trades[name] = sell("emerald", 2, item_name(args[1]), 1, 12, 15, types=types)
        elif fn == "createBasicExplorerMapTrades":
            pass
        else:
            raise SystemExit("unhandled helper " + fn)
    # 探索地図 (構造物探索は未実装: 見つからない扱いで破棄される)
    for m in re.finditer(r"([A-Z0-9_]+),\s*createBasicExplorerMapTrades\(.*?Items\.(\w+),\s*List\.of\(([^)]*)\)", body, re.S):
        name, item, types = m.groups()
        trades[name] = Trade("emerald", 8, "compass", 1, item.lower(), 1, 12, 5, 0.2, "explorer_map",
                             ",".join(t.lower() for t in TYPE_RE.findall(types)))

    families = {}
    fam = [
        ("SHEPHERD_2_EMERALD_WOOL", lambda c: sell("emerald", 1, c + "_wool", 1, 16, 5)),
        ("SHEPHERD_2_EMERALD_CARPETS", lambda c: sell("emerald", 1, c + "_carpet", 4, 16, 5)),
        ("SHEPHERD_3_EMERALD_BED", lambda c: sell("emerald", 3, c + "_bed", 1, 12, 10)),
        ("SHEPHERD_4_EMERALD_BANNER", lambda c: sell("emerald", 3, c + "_banner", 1, 12, 15)),
        ("MASON_4_EMERALD_TERRACOTTA", lambda c: sell("emerald", 1, c + "_terracotta", 1, 12, 15)),
        ("MASON_4_EMERALD_GLAZED_TERRACOTTA", lambda c: sell("emerald", 1, c + "_glazed_terracotta", 1, 12, 15)),
        ("WANDERING_TRADER_EMERALD_DYE", lambda c: sell("emerald", 1, c + "_dye", 3, 12, 1)),
    ]
    for name, make in fam:
        families[name] = [make(c) for c in COLORS]

    # --- 取引セット ---
    sets = {}
    for m in re.finditer(r"this\.tag\(VillagerTradeTags\.([A-Z0-9_]+)\)", tags):
        end = tags.find("this.tag(", m.end())
        chain = tags[m.end(): end if end >= 0 else len(tags)]
        entries = []
        for call in re.finditer(r"\.(addAll|addTag|add)\(", chain):
            close = balanced(chain, call.end() - 1)
            inner = chain[call.end(): close]
            if call.group(1) == "add":
                for a in split_args(inner):
                    entries.append(("t", a.replace("VillagerTrades.", "").strip()))
            elif call.group(1) == "addAll":
                entries.append(("f", inner.replace("VillagerTrades.", "").replace(".asList()", "").strip()))
            else:
                entries.append(("s", inner.replace("VillagerTradeTags.", "").strip()))
        sets[m.group(1)] = entries

    def expand(set_name):
        out = []
        for kind, value in sets[set_name]:
            if kind == "t":
                out.append(trades[value])
            elif kind == "f":
                out.extend(families[value])
            else:
                out.extend(expand(value))
        return out

    rows = []
    for set_name in sets:
        if set_name.startswith("COMMON_SMITH"):
            continue
        # LEVEL_1 -> "armorer/level_1"、WANDERING_TRADER_BUYING -> "wandering_trader/buying"
        m = re.fullmatch(r"(.*)_LEVEL_(\d)", set_name)
        path = f"{m.group(1).lower()}/level_{m.group(2)}" if m else set_name.lower().replace("wandering_trader_", "wandering_trader/")
        for t in expand(set_name):
            for field in (t.row[0], t.row[2], t.row[4]):
                if field not in ("-", "potion[water]") and field not in items:
                    raise SystemExit(f"unknown item {field} in {path}")
            rows.append("\t".join([path] + [str(x) for x in t.row]))
    open(dst, "w", encoding="utf-8", newline="\n").write("\n".join(rows) + "\n")
    print(len(rows), "rows,", len({r.split(chr(9))[0] for r in rows}), "sets")


main()
