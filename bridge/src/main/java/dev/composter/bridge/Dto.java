package dev.composter.bridge;

import java.util.List;
import java.util.UUID;

/** Small immutable value types that cross the {@link CoreBackend} boundary. */
final class Dto {
    private Dto() {}

    /** An enchantment on a stack: registry id (see {@code composter-enchantments.tsv}) and level (1..255). */
    record Ench(int id, int level) {}

    /**
     * One non-empty item stack. {@code item} is the item registry (protocol) id, {@code count} at least 1.
     * An empty slot is {@code null}, never a Stack with count 0. {@code name} is null without a custom name.
     * {@code components} is the hex of the network-NBT bytes of the stack's preserved vanilla components (null
     * without): see {@link McsItemMeta}.
     */
    record Stack(int item, int count, int damage, String name, List<String> lore, List<Ench> enchants,
            boolean unbreakable, String components) {
        Stack {
            lore = List.copyOf(lore);
            enchants = List.copyOf(enchants);
        }

        static Stack of(int item, int count) {
            return new Stack(item, count, 0, null, List.of(), List.of(), false, null);
        }

        Stack withCount(int c) {
            return new Stack(item, c, damage, name, lore, enchants, unbreakable, components);
        }

        /** Same item, damage and meta (counts aside). */
        boolean stacksWith(Stack o) {
            return o != null && item == o.item && damage == o.damage && java.util.Objects.equals(name, o.name)
                    && lore.equals(o.lore) && enchants.equals(o.enchants) && unbreakable == o.unbreakable
                    && java.util.Objects.equals(components, o.components);
        }
    }

    record Pos(double x, double y, double z) {}

    record Rot(float yaw, float pitch) {}

    record Spawn(Pos position, Rot rotation) {}

    record Vel(double x, double y, double z) {}

    /** Slot kinds, numbered as in {@link Codec}. */
    static final int CURSOR = 0;
    static final int INVENTORY = 1;
    static final int CRAFT = 2;
    static final int CRAFT_RESULT = 3;
    static final int CONTAINER = 4;

    /** A place an item can be, from one player's point of view (mirrors {@code session::Slot}). */
    record SlotRef(int kind, int index) {
        static final SlotRef CURSOR_SLOT = new SlotRef(CURSOR, 0);

        static SlotRef inv(int i) {
            return new SlotRef(INVENTORY, i);
        }

        static SlotRef craft(int i) {
            return new SlotRef(CRAFT, i);
        }

        static SlotRef container(int i) {
            return new SlotRef(CONTAINER, i);
        }

        static final SlotRef RESULT = new SlotRef(CRAFT_RESULT, 0);
    }

    /** Result of reading a slot: {@code exists} false when the slot does not exist right now. */
    record SlotRead(boolean exists, Stack stack) {}

    /** {@code game_mode}: 0 survival, 1 creative, 2 adventure, 3 spectator. {@code edition}: 0 Java, 1 Bedrock. */
    record PlayerInfo(UUID uuid, String name, int edition, int entityId, Pos pos, Rot rot, boolean onGround,
            int gameMode, float health, int food, float saturation, boolean dead, boolean sneaking,
            boolean sprinting, int heldSlot, boolean op) {}

    /** Settable fields of a dropped item entity that {@link EntityInfo} lacks. */
    record ItemState(int pickupDelay, int ticks, int age, boolean unlimitedLifetime, boolean gravity, UUID owner,
            UUID thrower, boolean onGround) {
        ItemState withPickupDelay(int v) {
            return new ItemState(v, ticks, age, unlimitedLifetime, gravity, owner, thrower, onGround);
        }

        ItemState withTicksAndAge(int v) {
            return new ItemState(pickupDelay, v, v, unlimitedLifetime, gravity, owner, thrower, onGround);
        }

        ItemState withUnlimitedLifetime(boolean v) {
            return new ItemState(pickupDelay, ticks, age, v, gravity, owner, thrower, onGround);
        }

        ItemState withGravity(boolean v) {
            return new ItemState(pickupDelay, ticks, age, unlimitedLifetime, v, owner, thrower, onGround);
        }

        ItemState withOwner(UUID v) {
            return new ItemState(pickupDelay, ticks, age, unlimitedLifetime, gravity, v, thrower, onGround);
        }

        ItemState withThrower(UUID v) {
            return new ItemState(pickupDelay, ticks, age, unlimitedLifetime, gravity, owner, v, onGround);
        }
    }

    /** The static data of a block state ({@code composter_data::blocks}); {@code boxes} are collision boxes (6 doubles each). */
    record BlockProps(double hardness, double blastResistance, int lightEmission, int lightOpacity, int flags,
            int pushReaction, List<double[]> boxes) {
        static final int SOLID = 1;
        static final int FULL_CUBE = 2;
        static final int CONDUCTOR = 4;
        static final int REPLACEABLE = 8;
        static final int SIGNAL_SOURCE = 16;
        static final int NEEDS_TOOL = 32;

        boolean has(int flag) {
            return (flags & flag) != 0;
        }
    }

    record ServerSettings(int maxViewDistance, int simulationDistance, int defaultGameMode) {}

    /** {@code kind}: 1 = dropped item (the only non-player entity); {@code stack} is its stack. */
    record EntityInfo(int entityId, UUID uuid, int kind, Stack stack, Pos pos, Vel vel, int age) {
        static final int KIND_ITEM = 1;
    }

    /** A non-player entity of any kind; health and maxHealth are -1 for a non-living one. */
    record WorldEntityInfo(int entityId, UUID uuid, String type, Pos pos, Vel vel, double health, double maxHealth,
            int age, double width, double height) {
        boolean living() {
            return maxHealth >= 0;
        }

        /** Parses one line of the core's ntities listing. */
        static WorldEntityInfo parse(String line) {
            String[] f = line.split("\\|");
            return new WorldEntityInfo(Integer.parseInt(f[0]), UUID.fromString(f[1]), f[2],
                    new Pos(Double.parseDouble(f[3]), Double.parseDouble(f[4]), Double.parseDouble(f[5])),
                    new Vel(Double.parseDouble(f[6]), Double.parseDouble(f[7]), Double.parseDouble(f[8])),
                    Double.parseDouble(f[9]), Double.parseDouble(f[10]), Integer.parseInt(f[11]),
                    Double.parseDouble(f[12]), Double.parseDouble(f[13]));
        }
    }

    /** Player state beyond {@link PlayerInfo}. */
    record PlayerStatus(int fireTicks, double fallDistance, int air, float exhaustion, float absorption,
            float maxHealth, int invulnerableTicks) {}

    /** A mob effect: duration is -1 for an infinite one. */
    record EffectDto(int effect, int amplifier, int duration, boolean ambient, boolean particles, boolean icon) {}

    record SidebarLine(String text, int score) {}

    /** Top to bottom, at most 15 lines. */
    record Sidebar(String title, List<SidebarLine> lines) {
        Sidebar {
            lines = List.copyOf(lines);
        }
    }

    record CommandInfo(String name, String description) {}
}
