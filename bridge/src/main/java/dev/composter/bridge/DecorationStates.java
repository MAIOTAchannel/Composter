package dev.composter.bridge;

import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import org.bukkit.Chunk;
import org.bukkit.DyeColor;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.OfflinePlayer;
import org.bukkit.SkullType;
import org.bukkit.World;
import org.bukkit.block.Banner;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.block.BlockState;
import org.bukkit.block.Skull;
import org.bukkit.block.TileState;
import org.bukkit.block.banner.Pattern;
import org.bukkit.block.data.BlockData;
import org.bukkit.block.data.Directional;
import org.bukkit.block.data.Rotatable;
import org.bukkit.material.MaterialData;
import org.bukkit.metadata.MetadataValue;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.plugin.Plugin;
import org.bukkit.profile.PlayerProfile;
import org.bukkit.profile.PlayerSkinPatch;
import org.bukkit.profile.PlayerTextures;

/**
 * Captured BannerBlockEntity / SkullBlockEntity data. The item components and block entities
 * use the same codecs for patterns, profiles and sounds but different tag names. Reuse the
 * component readers; the only persistent state is the block entity, not an item or side file.
 */
@SuppressWarnings("deprecation")
abstract class DecorationStates implements TileState {
    private static final String PDC = "PublicBukkitValues";
    private final BlockState base;
    private final McsPdc pdc;
    private int original;
    private Map<String, Object> before;

    @SuppressWarnings("unchecked")
    private DecorationStates(BlockState base, Map<String, Object> fields) {
        this.base = base;
        this.original = McsBlockData.stateOf(base.getBlockData());
        this.pdc = new McsPdc(fields.get(PDC) instanceof Map<?, ?> values
                ? (Map<String, Object>) values : new LinkedHashMap<>());
    }

    private static SkullType skullType(Material type) {
        return switch (type) {
            case SKELETON_SKULL, SKELETON_WALL_SKULL -> SkullType.SKELETON;
            case WITHER_SKELETON_SKULL, WITHER_SKELETON_WALL_SKULL -> SkullType.WITHER;
            case ZOMBIE_HEAD, ZOMBIE_WALL_HEAD -> SkullType.ZOMBIE;
            case PLAYER_HEAD, PLAYER_WALL_HEAD -> SkullType.PLAYER;
            case CREEPER_HEAD, CREEPER_WALL_HEAD -> SkullType.CREEPER;
            case DRAGON_HEAD, DRAGON_WALL_HEAD -> SkullType.DRAGON;
            case PIGLIN_HEAD, PIGLIN_WALL_HEAD -> SkullType.PIGLIN;
            default -> null; // notably PISTON_HEAD
        };
    }

    static boolean supports(Material type) {
        return type.name().endsWith("_BANNER") || skullType(type) != null;
    }

    static BlockState placed(McsServer server, McsBlockState base) {
        McsWorld world = (McsWorld) base.getWorld();
        String[] data = world.inDimension(() -> server.core().call("decoration_get",
                Integer.toString(base.getX()), Integer.toString(base.getY()), Integer.toString(base.getZ()),
                Integer.toString(base.stateId())));
        // Do not present an editable empty tile over a stale, malformed or opaque payload.
        if (data == null || data.length != 1) return base;
        return snapshot(base, Nbt.read(Nbt.fromHex(data[0])));
    }

    static BlockState snapshot(BlockState base, Map<String, Object> fields) {
        DecorationStates tile = skullType(base.getType()) != null
                ? new Head(base, fields) : new Flag(base, fields);
        tile.before = Nbt.copyMap(tile.fields());
        return tile;
    }

    abstract void collect(Map<String, Object> fields);

    private Map<String, Object> fields() {
        Map<String, Object> result = new LinkedHashMap<>();
        if (!pdc.raw().isEmpty()) result.put(PDC, pdc.raw());
        collect(result);
        return result;
    }

    @Override public PersistentDataContainer getPersistentDataContainer() { return pdc; }
    @Override public BlockState copy() { return copy(getLocation()); }

    @Override
    public BlockState copy(Location at) {
        if (at == null) throw new IllegalArgumentException("location");
        var detached = new McsStructureManager.TemplateBlockState(getBlockData().clone(),
                at.getBlockX(), at.getBlockY(), at.getBlockZ());
        return snapshot(detached, Nbt.copyMap(fields()));
    }

    @Override public boolean update() { return update(false, true); }
    @Override public boolean update(boolean force) { return update(force, true); }

    @Override
    public boolean update(boolean force, boolean applyPhysics) {
        if (!isPlaced()) return true;
        McsWorld world = (McsWorld) getWorld();
        int target = McsBlockData.stateOf(getBlockData());
        Map<String, Object> now = Nbt.copyMap(fields());
        Map<String, Object> delta = new LinkedHashMap<>();
        // A concurrent edit to a different field must survive (especially signed profiles).
        before.keySet().forEach(k -> { if (!now.containsKey(k)) delta.put(k, (byte) 0); });
        now.forEach((k, v) -> { if (!Nbt.same(v, before.get(k))) delta.put(k, v); });
        String[] result = world.inDimension(() -> world.server().core().call("decoration_set",
                Integer.toString(getX()), Integer.toString(getY()), Integer.toString(getZ()),
                Integer.toString(original), Integer.toString(target), Boolean.toString(force),
                Boolean.toString(applyPhysics), Nbt.toHex(Nbt.write(delta))));
        if (result == null) return false;
        original = target;
        before = now;
        return true;
    }

    private void checkKind(Material type) {
        if (type == null || !supports(type) || ((this instanceof Head) != (skullType(type) != null))) {
            throw new IllegalArgumentException("Not the same block entity family: " + type);
        }
    }

    @Override public void setType(Material type) { checkKind(type); base.setType(type); }
    @Override public void setBlockData(BlockData data) { checkKind(data.getMaterial()); base.setBlockData(data); }
    @Override public void setData(MaterialData data) { checkKind(data.getItemType()); base.setData(data); }
    @Override public Material getType() { return base.getType(); }
    @Override public Block getBlock() { return base.getBlock(); }
    @Override public BlockData getBlockData() { return base.getBlockData(); }
    @Override public MaterialData getData() { return base.getData(); }
    @Override public boolean isPlaced() { return base.isPlaced(); }
    @Override public int getX() { return base.getX(); }
    @Override public int getY() { return base.getY(); }
    @Override public int getZ() { return base.getZ(); }
    @Override public Location getLocation() { return base.getLocation(); }
    @Override public Location getLocation(Location target) { return base.getLocation(target); }
    @Override public World getWorld() { return base.getWorld(); }
    @Override public Chunk getChunk() { return base.getChunk(); }
    @Override public byte getLightLevel() { return base.getLightLevel(); }
    @Override public byte getRawData() { return base.getRawData(); }
    @Override public void setRawData(byte data) { base.setRawData(data); }
    @Override public void setMetadata(String key, MetadataValue value) { base.setMetadata(key, value); }
    @Override public boolean hasMetadata(String key) { return base.hasMetadata(key); }
    @Override public List<MetadataValue> getMetadata(String key) { return base.getMetadata(key); }
    @Override public void removeMetadata(String key, Plugin plugin) { base.removeMetadata(key, plugin); }

    private static final class Flag extends DecorationStates implements Banner {
        private final ComponentMetas.Banner layers = new ComponentMetas.Banner();

        Flag(BlockState base, Map<String, Object> fields) {
            super(base, fields);
            if (fields.containsKey("patterns")) layers.components.put(ComponentMetas.Banner.KEY, fields.get("patterns"));
        }

        @Override void collect(Map<String, Object> fields) {
            if (layers.numberOfPatterns() != 0) fields.put("patterns", layers.components.get(ComponentMetas.Banner.KEY));
        }

        @Override public DyeColor getBaseColor() {
            return DyeColor.valueOf(getType().name().replace("_WALL_BANNER", "").replace("_BANNER", ""));
        }

        @Override public void setBaseColor(DyeColor color) {
            // Bukkit Banner#setBaseColor is only valid on shield pseudo-banners.
            throw new UnsupportedOperationException("A banner block's base color is determined by its material");
        }

        @Override public List<Pattern> getPatterns() { return layers.getPatterns(); }
        @Override public void setPatterns(List<Pattern> patterns) { layers.setPatterns(patterns); }
        @Override public void addPattern(Pattern pattern) { layers.addPattern(pattern); }
        @Override public Pattern getPattern(int i) { return layers.getPattern(i); }
        @Override public void setPattern(int i, Pattern pattern) { layers.setPattern(i, pattern); }
        @Override public Pattern removePattern(int i) { return layers.removePattern(i); }
        @Override public int numberOfPatterns() { return layers.numberOfPatterns(); }
    }

    private static final class Head extends DecorationStates implements Skull {
        private final ComponentMetas.Skull owner = new ComponentMetas.Skull();

        Head(BlockState base, Map<String, Object> fields) {
            super(base, fields);
            Object profile = fields.get("profile");
            if (profile instanceof String name) owner.setOwner(name); // alternative ResolvableProfile codec
            else if (profile != null) owner.components.put(ComponentMetas.Skull.KEY, profile);
            if (fields.containsKey("note_block_sound")) {
                owner.components.put(ComponentMetas.Skull.SOUND, fields.get("note_block_sound"));
            }
        }

        @Override void collect(Map<String, Object> fields) {
            if (owner.hasOwner()) fields.put("profile", owner.components.get(ComponentMetas.Skull.KEY));
            Object sound = owner.components.get(ComponentMetas.Skull.SOUND);
            if (sound != null) fields.put("note_block_sound", sound);
        }

        @Override public boolean hasOwner() { return owner.hasOwner(); }
        @Override public String getOwner() { return owner.getOwner(); }
        @Override public boolean setOwner(String name) {
            // A name-only ResolvableProfile is dynamic. Never make a web request in a tick.
            return name != null && !name.isBlank() && owner.setOwner(name);
        }

        @Override public OfflinePlayer getOwningPlayer() {
            PlayerProfile profile = owner.getOwnerProfile();
            if (profile != null && profile.getUniqueId() != null && profile.getName() != null) {
                return new McsOfflinePlayer(Bridge.server(), profile.getUniqueId(), profile.getName());
            }
            return owner.getOwningPlayer();
        }

        @Override public void setOwningPlayer(OfflinePlayer player) {
            if (player == null) throw new IllegalArgumentException("player");
            owner.setOwningPlayer(player);
        }

        private static NamespacedKey key(Object value) {
            return value instanceof String s ? NamespacedKey.fromString(s) : null;
        }

        @Override public PlayerProfile getOwnerProfile() {
            PlayerProfile profile = owner.getOwnerProfile();
            if (profile != null && owner.components.get(ComponentMetas.Skull.KEY) instanceof Map<?, ?> data) {
                PlayerSkinPatch patch = profile.getSkinPatch();
                patch.setTexturePatch(key(data.get("texture")));
                patch.setCapeTexturePatch(key(data.get("cape")));
                patch.setElytraTexturePatch(key(data.get("elytra")));
                if ("slim".equals(data.get("model"))) patch.setModelPatch(PlayerTextures.SkinModel.SLIM);
                if ("wide".equals(data.get("model"))) patch.setModelPatch(PlayerTextures.SkinModel.CLASSIC);
            }
            return profile;
        }

        @SuppressWarnings("unchecked")
        @Override public void setOwnerProfile(PlayerProfile profile) {
            if (profile == null) {
                owner.setOwnerProfile(null);
                return;
            }
            String name = profile.getName();
            if (name != null && (name.isBlank() || name.length() > 16)
                    || name == null && (profile.getUniqueId() == null || profile.getTextures().getSkin() == null)) {
                throw new IllegalArgumentException("A name or both UUID and skin are required");
            }
            owner.setOwnerProfile(profile);
            PlayerSkinPatch patch = profile.getSkinPatch();
            Map<String, Object> data = (Map<String, Object>) owner.components.get(ComponentMetas.Skull.KEY);
            if (patch.getTexturePatch() != null) data.put("texture", patch.getTexturePatch().toString());
            if (patch.getCapeTexturePatch() != null) data.put("cape", patch.getCapeTexturePatch().toString());
            if (patch.getElytraTexturePatch() != null) data.put("elytra", patch.getElytraTexturePatch().toString());
            if (patch.getModelPatch() != null) {
                data.put("model", patch.getModelPatch() == PlayerTextures.SkinModel.SLIM ? "slim" : "wide");
            }
        }

        @Override public NamespacedKey getNoteBlockSound() { return owner.getNoteBlockSound(); }
        @Override public void setNoteBlockSound(NamespacedKey sound) { owner.setNoteBlockSound(sound); }
        @Override public SkullType getSkullType() { return skullType(getType()); }
        @Override public void setSkullType(SkullType type) {
            throw new UnsupportedOperationException("Skull#setSkullType is obsolete; use the block material");
        }

        @Override public BlockFace getRotation() {
            BlockData data = getBlockData();
            return data instanceof Rotatable r ? r.getRotation() : ((Directional) data).getFacing();
        }

        @Override public void setRotation(BlockFace face) {
            if (face == null) throw new IllegalArgumentException("rotation");
            BlockData data = getBlockData();
            if (data instanceof Rotatable r) r.setRotation(face);
            else ((Directional) data).setFacing(face);
            setBlockData(data);
        }
    }
}
