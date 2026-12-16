package dev.composter.bridge;

import java.net.URI;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collection;
import java.util.Collections;
import java.util.EnumMap;
import java.util.List;
import java.util.Map;
import java.util.Random;
import java.util.UUID;

import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.ServerLinks;
import org.bukkit.World;
import org.bukkit.block.Biome;
import org.bukkit.block.data.BlockData;
import org.bukkit.boss.BarColor;
import org.bukkit.boss.BarStyle;
import org.bukkit.boss.BossBar;
import org.bukkit.boss.DragonBattle;
import org.bukkit.entity.EnderCrystal;
import org.bukkit.entity.EnderDragon;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntitySnapshot;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.HumanEntity;
import org.bukkit.entity.LivingEntity;
import org.bukkit.generator.ChunkGenerator.ChunkData;
import org.bukkit.generator.structure.GeneratedStructure;
import org.bukkit.generator.structure.Structure;
import org.bukkit.generator.structure.StructurePiece;
import org.bukkit.inventory.EntityEquipment;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.ItemStack;
import org.bukkit.loot.LootContext;
import org.bukkit.loot.LootTable;
import org.bukkit.material.MaterialData;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.util.BoundingBox;

import dev.composter.bridge.Dto.Stack;

/** The small API objects of the twelfth round: loot tables, server links, chunk data, structures, the dragon fight, mob equipment. */
final class McsExtras {
    private McsExtras() {}

    // ---- loot tables ----

    static final class McsLootTable implements LootTable {
        private final McsServer server;
        private final NamespacedKey key;

        McsLootTable(McsServer server, NamespacedKey key) {
            this.server = server;
            this.key = key;
        }

        /** The table of this name, or null when the data pack has none. */
        static LootTable of(McsServer server, NamespacedKey key) {
            String[] r = server.core().callStacks("loot_exists", List.of(), key.toString()) == null ? null : new String[0];
            return r == null ? null : new McsLootTable(server, key);
        }

        @Override public NamespacedKey getKey() { return key; }

        @Override
        public Collection<ItemStack> populateLoot(Random random, LootContext context) {
            if (random == null) throw new IllegalArgumentException("random");
            if (context == null) throw new IllegalArgumentException("context");
            Location at = context.getLocation();
            if (at == null || !(at.getWorld() instanceof McsWorld world)) throw new IllegalArgumentException("The context needs a location in a world");
            HumanEntity killer = context.getKiller();
            Entity looted = context.getLootedEntity();
            CoreBackend.StackAnswer answer = server.core().callStacks("loot_roll", List.of(), key.toString(),
                    Double.toString(at.getX()), Double.toString(at.getY()), Double.toString(at.getZ()), world.dimensionKey(),
                    Float.toString(context.getLuck()), killer == null ? "" : killer.getUniqueId().toString(),
                    looted == null ? "" : looted.getType().getKey().toString(), Long.toString(random.nextLong()));
            if (answer == null) throw new IllegalStateException("The loot table " + key + " could not be rolled");
            List<ItemStack> out = new ArrayList<>();
            for (Stack s : answer.stacks()) {
                if (s != null) out.add(Items.fromDto(s));
            }
            return out;
        }

        @Override
        public void fillInventory(Inventory inventory, Random random, LootContext context) {
            if (inventory == null) throw new IllegalArgumentException("inventory");
            List<ItemStack> loot = new ArrayList<>(populateLoot(random, context));
            // LootTable.fill: a plugin's fill is announced too (LootGenerateEvent#isPlugin) when a holder owns the inventory.
            if (inventory.getHolder() != null && context.getLocation().getWorld() != null) {
                Entity who = context.getLootedEntity() != null ? context.getLootedEntity() : context.getKiller();
                org.bukkit.event.world.LootGenerateEvent event = new org.bukkit.event.world.LootGenerateEvent(
                        context.getLocation().getWorld(), who, inventory.getHolder(), this, context, loot, true);
                Events.call(event);
                if (event.isCancelled()) return;
                loot = new ArrayList<>(event.getLoot());
            }
            List<Integer> free = new ArrayList<>();
            for (int i = 0; i < inventory.getSize(); i++) {
                ItemStack s = inventory.getItem(i);
                if (s == null || s.getType().isAir()) free.add(i);
            }
            Collections.shuffle(free, random);
            Collections.shuffle(loot, random);
            for (int i = 0; i < loot.size() && i < free.size(); i++) inventory.setItem(free.get(i), loot.get(i));
        }
    }

    // ---- server links ----

    static final class McsServerLinks implements ServerLinks {
        private final List<McsLink> links = new ArrayList<>();

        record McsLink(Type type, String name, URI url) implements ServerLink {
            @Override public Type getType() { return type; }
            @Override public String getDisplayName() { return name != null ? name : type.name(); }
            @Override public URI getUrl() { return url; }
        }

        @Override public ServerLink getLink(Type type) {
            for (McsLink l : links) if (l.type == type) return l;
            return null;
        }

        @Override public List<ServerLink> getLinks() { return List.copyOf(links); }

        @Override public ServerLink setLink(Type type, URI url) {
            if (type == null || url == null) throw new IllegalArgumentException("type and url must not be null");
            links.removeIf(l -> l.type == type);
            return addLink(type, url);
        }

        @Override public ServerLink addLink(Type type, URI url) {
            if (type == null || url == null) throw new IllegalArgumentException("type and url must not be null");
            McsLink l = new McsLink(type, null, url);
            links.add(l);
            return l;
        }

        @Override public ServerLink addLink(String displayName, URI url) {
            if (displayName == null || url == null) throw new IllegalArgumentException("displayName and url must not be null");
            McsLink l = new McsLink(null, displayName, url);
            links.add(l);
            return l;
        }

        @Override public boolean removeLink(ServerLink link) { return links.remove(link); }

        @Override public ServerLinks copy() {
            McsServerLinks c = new McsServerLinks();
            c.links.addAll(links);
            return c;
        }

        /** The arguments of the core's {@code server_links}: per link its known type id or "", the label and the URL. */
        String[] wire() {
            List<String> out = new ArrayList<>();
            for (McsLink l : links) {
                out.add(l.type == null ? "" : Integer.toString(l.type.ordinal()));
                out.add(l.name == null ? "" : l.name);
                out.add(l.url.toString());
            }
            return out.toArray(String[]::new);
        }
    }

    // ---- explorer maps and enchanting (core side: stack-returning ops) ----

    private static ItemStack explorer(McsServer server, World world, Location at, String destination, String decoration, int radius, boolean findUnexplored) {
        if (!(world instanceof McsWorld w)) throw new IllegalArgumentException("Unknown world");
        CoreBackend.StackAnswer a = server.core().callStacks("explorer_map", List.of(), w.dimensionKey(),
                Double.toString(at.getX()), Double.toString(at.getY()), Double.toString(at.getZ()),
                destination, decoration, "2", Integer.toString(radius), findUnexplored ? "1" : "0");
        if (a == null || a.stacks().isEmpty() || a.stacks().get(0) == null) return null;
        return Items.fromDto(a.stacks().get(0));
    }

    static ItemStack explorerMap(McsServer server, World world, Location at, org.bukkit.StructureType type, int radius, boolean findUnexplored) {
        if (type == null) throw new IllegalArgumentException("structureType");
        String name = type.getName();
        String[] m = switch (name) {
            case "village" -> new String[] {"#minecraft:village", "village_plains"};
            case "mineshaft" -> new String[] {"#minecraft:mineshaft", "red_x"};
            case "stronghold" -> new String[] {"minecraft:stronghold", "red_x"};
            case "jungle_pyramid" -> new String[] {"minecraft:jungle_pyramid", "jungle_temple"};
            case "desert_pyramid" -> new String[] {"minecraft:desert_pyramid", "red_x"};
            case "swamp_hut" -> new String[] {"minecraft:swamp_hut", "swamp_hut"};
            case "ocean_monument" -> new String[] {"minecraft:ocean_monument", "monument"};
            case "mansion" -> new String[] {"minecraft:mansion", "mansion"};
            case "ocean_ruin" -> new String[] {"#minecraft:ocean_ruin", "red_x"};
            case "shipwreck" -> new String[] {"#minecraft:shipwreck", "red_x"};
            case "buried_treasure" -> new String[] {"minecraft:buried_treasure", "red_x"};
            default -> new String[] {"minecraft:" + name, "red_x"};
        };
        return explorer(server, world, at, m[0], m[1], radius, findUnexplored);
    }

    static ItemStack explorerMap(McsServer server, World world, Location at, org.bukkit.map.MapCursor.Type type) {
        if (type == null) throw new IllegalArgumentException("type");
        String structure = switch (type.name()) {
            case "MANSION" -> "minecraft:mansion";
            case "MONUMENT" -> "minecraft:ocean_monument";
            case "TRIAL_CHAMBERS" -> "minecraft:trial_chambers";
            case "ANCIENT_CITY" -> "minecraft:ancient_city";
            case "JUNGLE_TEMPLE" -> "minecraft:jungle_pyramid";
            case "SWAMP_HUT" -> "minecraft:swamp_hut";
            case "DESERT_PYRAMID" -> "minecraft:desert_pyramid";
            case "MINESHAFT" -> "#minecraft:mineshaft";
            case "VILLAGE_PLAINS", "VILLAGE_DESERT", "VILLAGE_SAVANNA", "VILLAGE_SNOWY", "VILLAGE_TAIGA" -> "#minecraft:village";
            default -> throw new IllegalArgumentException("No structure is found with the map marker " + type);
        };
        return explorer(server, world, at, structure, type.name().toLowerCase(java.util.Locale.ROOT), 100, true);
    }

    static ItemStack enchant(McsServer server, ItemStack item, int level, boolean allowTreasure) {
        if (item == null) throw new IllegalArgumentException("itemStack");
        if (level < 1 || level > 30) throw new IllegalArgumentException("level must be between 1 and 30");
        CoreBackend.StackAnswer a = server.core().callStacks("enchant_item", List.of(Items.toDto(item)),
                Integer.toString(level), allowTreasure ? "1" : "0", Long.toString(new Random().nextLong()));
        if (a == null || a.stacks().isEmpty() || a.stacks().get(0) == null) {
            throw new IllegalArgumentException("The item " + item.getType() + " cannot be enchanted");
        }
        return Items.fromDto(a.stacks().get(0));
    }

    static final org.bukkit.entity.EntityFactory ENTITY_FACTORY = McsExtras::snapshotFromString;

    // ---- entity snapshots from text ----

    static EntitySnapshot snapshotFromString(String snbt) {
        return McsEntitySnapshot.fromData(SnapshotText.read(snbt));
    }

    // ---- chunk data ----

    static final class McsChunkData implements ChunkData {
        private final int min;
        private final int max;
        private final BlockData[] blocks;

        McsChunkData(World world) {
            this.min = world.getMinHeight();
            this.max = world.getMaxHeight();
            this.blocks = new BlockData[16 * 16 * (max - min)];
        }

        private int index(int x, int y, int z) {
            return ((y - min) * 16 + z) * 16 + x;
        }

        private boolean inside(int x, int y, int z) {
            return x >= 0 && x < 16 && z >= 0 && z < 16 && y >= min && y < max;
        }

        @Override public int getMinHeight() { return min; }
        @Override public int getMaxHeight() { return max; }
        @Override public Biome getBiome(int x, int y, int z) { return Biome.PLAINS; }

        @Override public void setBlock(int x, int y, int z, Material material) { setBlock(x, y, z, material.createBlockData()); }

        @SuppressWarnings("deprecation")
        @Override public void setBlock(int x, int y, int z, MaterialData material) { setBlock(x, y, z, material.getItemType().createBlockData()); }

        @Override public void setBlock(int x, int y, int z, BlockData blockData) {
            if (inside(x, y, z)) blocks[index(x, y, z)] = blockData;
        }

        @Override public void setRegion(int xMin, int yMin, int zMin, int xMax, int yMax, int zMax, Material material) {
            setRegion(xMin, yMin, zMin, xMax, yMax, zMax, material.createBlockData());
        }

        @SuppressWarnings("deprecation")
        @Override public void setRegion(int xMin, int yMin, int zMin, int xMax, int yMax, int zMax, MaterialData material) {
            setRegion(xMin, yMin, zMin, xMax, yMax, zMax, material.getItemType().createBlockData());
        }

        @Override public void setRegion(int xMin, int yMin, int zMin, int xMax, int yMax, int zMax, BlockData blockData) {
            for (int y = Math.max(yMin, min); y < Math.min(yMax, max); y++) {
                for (int z = Math.max(zMin, 0); z < Math.min(zMax, 16); z++) {
                    for (int x = Math.max(xMin, 0); x < Math.min(xMax, 16); x++) blocks[index(x, y, z)] = blockData;
                }
            }
        }

        @Override public Material getType(int x, int y, int z) { return getBlockData(x, y, z).getMaterial(); }

        @SuppressWarnings("deprecation")
        @Override public MaterialData getTypeAndData(int x, int y, int z) { return new MaterialData(getType(x, y, z)); }

        @Override public BlockData getBlockData(int x, int y, int z) {
            BlockData d = inside(x, y, z) ? blocks[index(x, y, z)] : null;
            return d == null ? Material.AIR.createBlockData() : d.clone();
        }

        @Override public byte getData(int x, int y, int z) { return 0; }
    }

    // ---- structures ----

    private record McsPiece(BoundingBox box) implements StructurePiece {
        @Override public BoundingBox getBoundingBox() { return box.clone(); }
    }

    private static final class McsGenerated implements GeneratedStructure {
        private final Structure structure;
        private final BoundingBox box;
        private final List<StructurePiece> pieces;

        McsGenerated(Structure structure, BoundingBox box, List<StructurePiece> pieces) {
            this.structure = structure;
            this.box = box;
            this.pieces = pieces;
        }

        @Override public BoundingBox getBoundingBox() { return box.clone(); }
        @Override public Structure getStructure() { return structure; }
        @Override public Collection<StructurePiece> getPieces() { return pieces; }

        private final PersistentDataContainer pdc = new McsPdc(new java.util.LinkedHashMap<>());

        /** A generated structure is a transient view; its data lives as long as this object does. */
        @Override public PersistentDataContainer getPersistentDataContainer() { return pdc; }
    }

    private static BoundingBox box(String text) {
        String[] p = text.split(";");
        // Minecraft's boxes include their maximum block; Bukkit's end after it.
        return new BoundingBox(Integer.parseInt(p[0]), Integer.parseInt(p[1]), Integer.parseInt(p[2]),
                Integer.parseInt(p[3]) + 1, Integer.parseInt(p[4]) + 1, Integer.parseInt(p[5]) + 1);
    }

    /** The structures that start in chunk ({@code cx}, {@code cz}) of {@code world}, optionally of one kind. */
    static Collection<GeneratedStructure> structures(McsServer server, McsWorld world, int cx, int cz, Structure only) {
        String[] lines = server.core().call("structures", world.dimensionKey(), Integer.toString(cx), Integer.toString(cz));
        List<GeneratedStructure> out = new ArrayList<>();
        if (lines == null) return out;
        for (String line : lines) {
            String[] f = line.split("\\|");
            NamespacedKey key = NamespacedKey.fromString(f[0]);
            Structure s = key == null ? null : org.bukkit.Registry.STRUCTURE.get(key);
            if (s == null || (only != null && !only.equals(s))) continue;
            List<StructurePiece> pieces = new ArrayList<>();
            for (int i = 2; i < f.length; i++) pieces.add(new McsPiece(box(f[i])));
            out.add(new McsGenerated(s, box(f[1]), pieces));
        }
        return out;
    }

    // ---- the dragon fight ----

    static final class McsDragonBattle implements DragonBattle {
        private final McsServer server;
        private final McsWorld world;
        private final BossBar bar;

        McsDragonBattle(McsServer server, McsWorld world) {
            this.server = server;
            this.world = world;
            this.bar = server.createBossBar("Ender Dragon", BarColor.PINK, BarStyle.SOLID);
        }

        private String[] state() {
            String[] r = server.core().call("dragon_state");
            if (r == null || r.length < 7) throw new IllegalStateException("There is no dragon fight");
            return r;
        }

        @Override public EnderDragon getEnderDragon() {
            String uuid = state()[3];
            if (uuid.isEmpty()) return null;
            Entity e = Bukkit.getEntity(UUID.fromString(uuid));
            return e instanceof EnderDragon d ? d : null;
        }

        /** Not the fight's own bar (the core keeps that one): a bar plugins can show and hide themselves. */
        @Override public BossBar getBossBar() { return bar; }

        @Override public Location getEndPortalLocation() {
            String p = state()[4];
            if (p.isEmpty()) return null;
            String[] c = p.split(";");
            return new Location(world, Integer.parseInt(c[0]), Integer.parseInt(c[1]), Integer.parseInt(c[2]));
        }

        @Override public boolean generateEndPortal(boolean withPortals) {
            if (state()[4].isEmpty()) {
                server.core().call("dragon_portal", withPortals ? "1" : "0");
                return true;
            }
            return false;
        }

        @Override public boolean hasBeenPreviouslyKilled() { return state()[1].equals("1"); }

        @Override public void setPreviouslyKilled(boolean previouslyKilled) {
            server.core().call("dragon_set", "previously_killed", previouslyKilled ? "1" : "0");
        }

        @Override public void initiateRespawn() { initiateRespawn(Collections.emptyList()); }

        @Override public boolean initiateRespawn(Collection<EnderCrystal> enderCrystals) {
            // The core looks for the four crystals around the portal itself.
            return server.core().call("dragon_respawn") != null;
        }

        @Override public RespawnPhase getRespawnPhase() {
            String stage = state()[2];
            return stage.isEmpty() ? RespawnPhase.NONE : RespawnPhase.valueOf(stage.toUpperCase(java.util.Locale.ROOT));
        }

        @Override public boolean setRespawnPhase(RespawnPhase phase) {
            if (phase == null) throw new IllegalArgumentException("phase");
            if (phase == RespawnPhase.NONE) return server.core().call("dragon_set", "stage_none") != null;
            return server.core().call("dragon_set", "stage", phase.name().toLowerCase(java.util.Locale.ROOT)) != null;
        }

        @Override public void resetCrystals() {
            // The spike crystals are regenerated by the core when a respawn ritual ends; nothing to do between rituals.
        }
    }

    // ---- mob equipment ----

    /** {@code LivingEntity.getEquipment} of a mob: the bridge keeps the items; online players see them when they are set. */
    static final class McsMobEquipment implements EntityEquipment {
        private final McsServer server;
        private final LivingEntity holder;
        private final EntityLocal local;

        McsMobEquipment(McsServer server, LivingEntity holder, EntityLocal local) {
            this.server = server;
            this.holder = holder;
            this.local = local;
        }

        private static boolean empty(ItemStack s) {
            return s == null || s.getType().isAir();
        }

        /** ArmorStand also exposes the deprecated equipment methods directly. */
        static Object armorStand(Entity base, LivingEntity stand, String method, Object[] args) {
            EquipmentSlot slot = switch (method) {
                case "getItemInHand", "setItemInHand" -> EquipmentSlot.HAND;
                case "getHelmet", "setHelmet" -> EquipmentSlot.HEAD;
                case "getChestplate", "setChestplate" -> EquipmentSlot.CHEST;
                case "getLeggings", "setLeggings" -> EquipmentSlot.LEGS;
                case "getBoots", "setBoots" -> EquipmentSlot.FEET;
                default -> null;
            };
            if (slot == null && !method.equals("getEquipment")) return SpeciesApi.NONE;
            McsServer server = (McsServer) base.getServer();
            McsMobEquipment equipment = new McsMobEquipment(server, stand, server.localOf(base.getUniqueId()));
            if (slot == null) return equipment;
            if (method.startsWith("get")) return equipment.getItem(slot);
            equipment.setItem(slot, (ItemStack) args[0]);
            return null;
        }

        private boolean liveStand() {
            return holder.getEntityId() >= 0 && holder.getType() == EntityType.ARMOR_STAND;
        }

        private List<Stack> readStand() {
            CoreBackend.StackAnswer answer = ((McsWorld) holder.getWorld()).inDimension(() ->
                    server.core().callStacks("stand_equipment", List.of(),
                            Integer.toString(holder.getEntityId()), holder.getUniqueId().toString()));
            return answer != null && answer.stacks().size() == 6
                    ? answer.stacks() : Collections.nCopies(6, null);
        }

        private void writeStand(int start, boolean silent, ItemStack... items) {
            if (start >= 6) return; // stands have neither body armor nor saddle slots
            List<Stack> stacks = new ArrayList<>(items.length);
            for (ItemStack item : items) {
                Stack stack = empty(item) ? null : Items.toDto(item);
                if (!empty(item) && stack == null) throw new IllegalArgumentException("invalid equipment");
                stacks.add(stack);
            }
            ((McsWorld) holder.getWorld()).inDimension(() -> server.core().callStacks(
                    "stand_set_equipment", stacks, Integer.toString(holder.getEntityId()),
                    holder.getUniqueId().toString(), Integer.toString(start), silent ? "1" : "0"));
        }

        @Override public void setItem(EquipmentSlot slot, ItemStack item) { setItem(slot, item, false); }

        @Override public void setItem(EquipmentSlot slot, ItemStack item, boolean silent) {
            if (slot == null) throw new IllegalArgumentException("slot");
            if (liveStand()) {
                writeStand(Animations.slot(slot), silent, item);
                return;
            }
            synchronized (local.equipment) {
                if (empty(item)) local.equipment.remove(slot);
                else local.equipment.put(slot, item.clone());
            }
            Stack dto = empty(item) ? null : Items.toDto(item);
            for (org.bukkit.entity.Player p : Bukkit.getOnlinePlayers()) {
                server.core().sendEquipment(p.getUniqueId(), holder.getEntityId(), Animations.slot(slot), dto);
            }
        }

        @Override public ItemStack getItem(EquipmentSlot slot) {
            if (liveStand()) {
                int index = Animations.slot(slot);
                return Items.fromDto(index >= 6 ? null : readStand().get(index));
            }
            synchronized (local.equipment) {
                ItemStack s = local.equipment.get(slot);
                return s == null ? new ItemStack(Material.AIR) : s.clone();
            }
        }

        @Override public ItemStack getItemInMainHand() { return getItem(EquipmentSlot.HAND); }
        @Override public void setItemInMainHand(ItemStack item) { setItem(EquipmentSlot.HAND, item); }
        @Override public void setItemInMainHand(ItemStack item, boolean silent) { setItem(EquipmentSlot.HAND, item, silent); }
        @Override public ItemStack getItemInOffHand() { return getItem(EquipmentSlot.OFF_HAND); }
        @Override public void setItemInOffHand(ItemStack item) { setItem(EquipmentSlot.OFF_HAND, item); }
        @Override public void setItemInOffHand(ItemStack item, boolean silent) { setItem(EquipmentSlot.OFF_HAND, item, silent); }
        @SuppressWarnings("deprecation") @Override public ItemStack getItemInHand() { return getItemInMainHand(); }
        @SuppressWarnings("deprecation") @Override public void setItemInHand(ItemStack stack) { setItemInMainHand(stack); }
        @Override public ItemStack getHelmet() { return getItem(EquipmentSlot.HEAD); }
        @Override public void setHelmet(ItemStack helmet) { setItem(EquipmentSlot.HEAD, helmet); }
        @Override public void setHelmet(ItemStack helmet, boolean silent) { setItem(EquipmentSlot.HEAD, helmet, silent); }
        @Override public ItemStack getChestplate() { return getItem(EquipmentSlot.CHEST); }
        @Override public void setChestplate(ItemStack chestplate) { setItem(EquipmentSlot.CHEST, chestplate); }
        @Override public void setChestplate(ItemStack chestplate, boolean silent) { setItem(EquipmentSlot.CHEST, chestplate, silent); }
        @Override public ItemStack getLeggings() { return getItem(EquipmentSlot.LEGS); }
        @Override public void setLeggings(ItemStack leggings) { setItem(EquipmentSlot.LEGS, leggings); }
        @Override public void setLeggings(ItemStack leggings, boolean silent) { setItem(EquipmentSlot.LEGS, leggings, silent); }
        @Override public ItemStack getBoots() { return getItem(EquipmentSlot.FEET); }
        @Override public void setBoots(ItemStack boots) { setItem(EquipmentSlot.FEET, boots); }
        @Override public void setBoots(ItemStack boots, boolean silent) { setItem(EquipmentSlot.FEET, boots, silent); }

        @Override public ItemStack[] getArmorContents() {
            if (liveStand()) return readStand().subList(2, 6).stream().map(Items::fromDto).toArray(ItemStack[]::new);
            return new ItemStack[] {getBoots(), getLeggings(), getChestplate(), getHelmet()};
        }

        @Override public void setArmorContents(ItemStack[] items) {
            if (items == null) throw new IllegalArgumentException("items");
            if (liveStand()) {
                if (items.length > 4) throw new IllegalArgumentException("too many armor pieces");
                writeStand(2, false, Arrays.copyOf(items, 4));
                return;
            }
            EquipmentSlot[] slots = {EquipmentSlot.FEET, EquipmentSlot.LEGS, EquipmentSlot.CHEST, EquipmentSlot.HEAD};
            for (int i = 0; i < slots.length; i++) setItem(slots[i], i < items.length ? items[i] : null);
        }

        @Override public void clear() {
            if (liveStand()) {
                writeStand(0, true, new ItemStack[6]);
                return;
            }
            for (EquipmentSlot s : new ArrayList<>(local.equipment.keySet())) setItem(s, null);
        }

        private float chance(EquipmentSlot s) {
            Float f = local.dropChances.get(s);
            return f == null ? 0.085f : f;
        }

        private void chance(EquipmentSlot s, float v) {
            local.dropChances.put(s, v);
        }

        @SuppressWarnings("deprecation") @Override public float getItemInHandDropChance() { return chance(EquipmentSlot.HAND); }
        @SuppressWarnings("deprecation") @Override public void setItemInHandDropChance(float chance) { chance(EquipmentSlot.HAND, chance); }
        @Override public float getItemInMainHandDropChance() { return chance(EquipmentSlot.HAND); }
        @Override public void setItemInMainHandDropChance(float chance) { chance(EquipmentSlot.HAND, chance); }
        @Override public float getItemInOffHandDropChance() { return chance(EquipmentSlot.OFF_HAND); }
        @Override public void setItemInOffHandDropChance(float chance) { chance(EquipmentSlot.OFF_HAND, chance); }
        @Override public float getHelmetDropChance() { return chance(EquipmentSlot.HEAD); }
        @Override public void setHelmetDropChance(float chance) { chance(EquipmentSlot.HEAD, chance); }
        @Override public float getChestplateDropChance() { return chance(EquipmentSlot.CHEST); }
        @Override public void setChestplateDropChance(float chance) { chance(EquipmentSlot.CHEST, chance); }
        @Override public float getLeggingsDropChance() { return chance(EquipmentSlot.LEGS); }
        @Override public void setLeggingsDropChance(float chance) { chance(EquipmentSlot.LEGS, chance); }
        @Override public float getBootsDropChance() { return chance(EquipmentSlot.FEET); }
        @Override public void setBootsDropChance(float chance) { chance(EquipmentSlot.FEET, chance); }
        @Override public Entity getHolder() { return holder; }
    }
}