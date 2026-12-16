package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

import dev.composter.bridge.Dto.*;

/**
 * The flat encodings used on the JNI boundary. Everything here is a pure function so that both sides
 * (and the tests) agree on the exact layouts documented on {@link Natives}.
 *
 * <h2>Stack list ("packed stacks")</h2>
 * A list of N slots, each either empty or one {@link Stack}, is carried by two arrays:
 * <pre>
 * int[]    ints = [ N,
 *                   then for each slot:  0                       (empty slot)
 *                                    or  1, item, count, damage, flags, loreCount, enchCount,
 *                                        (enchId, enchLevel) * enchCount ]
 * String[] strs = for each non-empty slot in order:  [ name if (flags &amp; 2) ] ++ lore lines (loreCount)
 * flags: bit 0 = unbreakable, bit 1 = has a custom name, bit 2 = has preserved components
 * (strs order per stack: name, components, lore lines; components = hex of network-NBT bytes)
 * </pre>
 * A single stack (or an absent one) is the list with N = 1. Returned by natives as
 * {@code Object[2] { int[] ints, String[] strs }}; passed to natives as two parameters {@code (int[] ints, String[] strs)}.
 */
final class Codec {
    private Codec() {}

    /** The two arrays of a packed stack list. */
    record Packed(int[] ints, String[] strs) {}

    static Packed encodeStacks(List<Stack> stacks) {
        List<Integer> ints = new ArrayList<>();
        List<String> strs = new ArrayList<>();
        ints.add(stacks.size());
        for (Stack s : stacks) {
            if (s == null) {
                ints.add(0);
                continue;
            }
            ints.add(1);
            ints.add(s.item());
            ints.add(s.count());
            ints.add(s.damage());
            ints.add((s.unbreakable() ? 1 : 0) | (s.name() != null ? 2 : 0) | (s.components() != null ? 4 : 0));
            ints.add(s.lore().size());
            ints.add(s.enchants().size());
            for (Ench e : s.enchants()) {
                ints.add(e.id());
                ints.add(e.level());
            }
            if (s.name() != null) strs.add(s.name());
            if (s.components() != null) strs.add(s.components());
            strs.addAll(s.lore());
        }
        return new Packed(ints.stream().mapToInt(Integer::intValue).toArray(), strs.toArray(new String[0]));
    }

    static Packed encodeStack(Stack s) {
        return encodeStacks(java.util.Collections.singletonList(s));
    }

    static List<Stack> decodeStacks(int[] ints, String[] strs) {
        int at = 0;
        int sat = 0;
        int n = ints[at++];
        List<Stack> out = new ArrayList<>(n);
        for (int i = 0; i < n; i++) {
            if (ints[at++] == 0) {
                out.add(null);
                continue;
            }
            int item = ints[at++];
            int count = ints[at++];
            int damage = ints[at++];
            int flags = ints[at++];
            int lore = ints[at++];
            int ench = ints[at++];
            List<Ench> enchants = new ArrayList<>(ench);
            for (int k = 0; k < ench; k++) {
                enchants.add(new Ench(ints[at], ints[at + 1]));
                at += 2;
            }
            String name = (flags & 2) != 0 ? strs[sat++] : null;
            String components = (flags & 4) != 0 ? strs[sat++] : null;
            List<String> loreLines = new ArrayList<>(lore);
            for (int k = 0; k < lore; k++) loreLines.add(strs[sat++]);
            out.add(new Stack(item, count, damage, name, loreLines, enchants, (flags & 1) != 0, components));
        }
        return out;
    }

    static Stack decodeStack(int[] ints, String[] strs) {
        return decodeStacks(ints, strs).get(0);
    }

    /** From a native's {@code Object[2] {int[], String[]}}; null stays null. */
    static List<Stack> fromObjects(Object[] o) {
        return o == null ? null : decodeStacks((int[]) o[0], (String[]) o[1]);
    }

    // ---- player snapshot ----
    /**
     * Player numbers: {@code double[17] = x, y, z, yaw, pitch, onGround(0/1), gameMode(0..3), entityId, health,
     * food, saturation, dead(0/1), sneaking(0/1), sprinting(0/1), heldSlot, op(0/1), edition(0 Java, 1 Bedrock)}.
     */
    static final int PLAYER_NUMBERS = 17;

    static double[] encodePlayer(PlayerInfo p) {
        return new double[] {p.pos().x(), p.pos().y(), p.pos().z(), p.rot().yaw(), p.rot().pitch(),
            p.onGround() ? 1 : 0, p.gameMode(), p.entityId(), p.health(), p.food(), p.saturation(),
            p.dead() ? 1 : 0, p.sneaking() ? 1 : 0, p.sprinting() ? 1 : 0, p.heldSlot(), p.op() ? 1 : 0,
            p.edition()};
    }

    static PlayerInfo decodePlayer(UUID uuid, String name, double[] d) {
        if (d.length != PLAYER_NUMBERS) {
            throw new IllegalArgumentException("player state has " + d.length + " numbers, expected " + PLAYER_NUMBERS);
        }
        return new PlayerInfo(uuid, name, (int) d[16], (int) d[7], new Pos(d[0], d[1], d[2]),
                new Rot((float) d[3], (float) d[4]), d[5] != 0, (int) d[6], (float) d[8], (int) d[9],
                (float) d[10], d[11] != 0, d[12] != 0, d[13] != 0, (int) d[14], d[15] != 0);
    }

    // ---- entity snapshot ----
    /** Entity numbers: {@code double[8] = kind, x, y, z, vx, vy, vz, age}. */
    static final int ENTITY_NUMBERS = 8;

    static double[] encodeEntity(EntityInfo e) {
        return new double[] {e.kind(), e.pos().x(), e.pos().y(), e.pos().z(), e.vel().x(), e.vel().y(), e.vel().z(),
            e.age()};
    }

    static EntityInfo decodeEntity(int id, String uuid, double[] d, Stack stack) {
        if (d.length != ENTITY_NUMBERS) {
            throw new IllegalArgumentException("entity state has " + d.length + " numbers, expected " + ENTITY_NUMBERS);
        }
        return new EntityInfo(id, UUID.fromString(uuid), (int) d[0], stack, new Pos(d[1], d[2], d[3]),
                new Vel(d[4], d[5], d[6]), (int) d[7]);
    }

    // ---- sidebar ----
    static String[] sidebarTexts(Sidebar s) {
        return s.lines().stream().map(SidebarLine::text).toArray(String[]::new);
    }

    static int[] sidebarScores(Sidebar s) {
        return s.lines().stream().mapToInt(SidebarLine::score).toArray();
    }

    static Sidebar decodeSidebar(String title, String[] texts, int[] scores) {
        List<SidebarLine> lines = new ArrayList<>();
        for (int i = 0; i < texts.length; i++) lines.add(new SidebarLine(texts[i], scores[i]));
        return new Sidebar(title, lines);
    }

    // ---- slots ----
    static int slotKind(SlotRef s) {
        return s.kind();
    }
}
