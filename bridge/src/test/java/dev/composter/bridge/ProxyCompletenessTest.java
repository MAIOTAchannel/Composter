package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.util.ArrayList;
import java.util.List;

import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.attribute.Attribute;
import org.bukkit.block.BlockState;
import org.bukkit.entity.LivingEntity;
import org.junit.jupiter.api.Test;

/**
 * Every method of the interfaces the bridge implements with a dynamic proxy is answered: none reaches
 * {@link Unhandled} (an {@link AbstractMethodError}) or an {@link UnsupportedOperationException}.
 */
class ProxyCompletenessTest extends Env {
    static Object zero(Class<?> t) {
        if (t == boolean.class) return false;
        if (t == int.class) return 0;
        if (t == long.class) return 0L;
        if (t == short.class) return (short) 0;
        if (t == byte.class) return (byte) 0;
        if (t == float.class) return 0f;
        if (t == double.class) return 0d;
        if (t == char.class) return 'a';
        if (t == String.class) return "";
        if (t.isEnum()) return t.getEnumConstants()[0];
        return null;
    }

    /** Calls every public method of {@code o} and returns the ones that were refused as unimplemented. */
    static List<String> walk(String label, Object o) {
        List<String> missing = new ArrayList<>();
        for (Method m : o.getClass().getMethods()) {
            if (Modifier.isStatic(m.getModifiers()) || m.getDeclaringClass() == Object.class) continue;
            String n = m.getName();
            if (n.equals("update") || n.equals("unregister") || n.startsWith("remove") || n.startsWith("clear") || n.equals("breakNaturally")) continue;
            Object[] args = new Object[m.getParameterCount()];
            for (int i = 0; i < args.length; i++) args[i] = zero(m.getParameterTypes()[i]);
            try {
                m.invoke(o, args);
            } catch (InvocationTargetException ex) {
                Throwable c = ex.getCause();
                if (c instanceof UnsupportedOperationException || c instanceof AbstractMethodError) {
                    missing.add(label + " " + m.getDeclaringClass().getSimpleName() + "#" + n + " " + c.getMessage());
                }
            } catch (IllegalArgumentException | ReflectiveOperationException ex) {
                // a proxy method of another interface than the object's own
            }
        }
        return missing;
    }

    private BlockState stateAt(Material m, int x) {
        World w = server.getWorlds().get(0);
        fake.setBlock(x, 64, 0, BlockIds.defaultState(m));
        return w.getBlockAt(x, 64, 0).getState();
    }

    @Test
    void attributeInstancesAndCriteriaAreComplete() {
        List<String> missing = new ArrayList<>();
        missing.addAll(walk("criteria", server.getScoreboardCriteria("dummy")));
        FakeBackend.P p = join("alice");
        missing.addAll(walk("player attribute", bukkit(p).getAttribute(Attribute.MAX_HEALTH)));
        int id = fake.addWorldEntity("minecraft:cow", true);
        LivingEntity cow = (LivingEntity) server.getWorlds().get(0).getEntities().stream().filter(e -> e.getEntityId() == id).findFirst().orElseThrow();
        missing.addAll(walk("mob attribute", cow.getAttribute(Attribute.MAX_HEALTH)));
        assertEquals(List.of(), missing);
    }

    @Test
    void blockStateProxiesAreComplete() {
        List<String> missing = new ArrayList<>();
        fake.callAnswers.put("spawner_get", new String[] {"20", "200", "800", "4", "6", "16", "4", "minecraft:zombie"});
        fake.callAnswers.put("structblock_get", new String[] {
                "", "", "", "0", "0", "0", "1", "1", "1", "NONE", "NONE", "SAVE", "1.0", "0", "0", "0", "0", "0"});
        missing.addAll(walk("spawner", stateAt(Material.SPAWNER, 3)));
        missing.addAll(walk("chest", stateAt(Material.CHEST, 5)));
        missing.addAll(walk("barrel", stateAt(Material.BARREL, 7)));
        missing.addAll(walk("sign", stateAt(Material.OAK_SIGN, 9)));
        missing.addAll(walk("trial spawner", stateAt(Material.TRIAL_SPAWNER, 11)));
        missing.addAll(walk("vault", stateAt(Material.VAULT, 13)));
        missing.addAll(walk("furnace", stateAt(Material.FURNACE, 15)));
        missing.addAll(walk("blast furnace", stateAt(Material.BLAST_FURNACE, 17)));
        missing.addAll(walk("smoker", stateAt(Material.SMOKER, 19)));
        missing.addAll(walk("hopper", stateAt(Material.HOPPER, 21)));
        missing.addAll(walk("dispenser", stateAt(Material.DISPENSER, 23)));
        missing.addAll(walk("dropper", stateAt(Material.DROPPER, 25)));
        missing.addAll(walk("brewing stand", stateAt(Material.BREWING_STAND, 27)));
        missing.addAll(walk("shulker box", stateAt(Material.SHULKER_BOX, 29)));
        missing.addAll(walk("structure", stateAt(Material.STRUCTURE_BLOCK, 31)));
        missing.addAll(walk("trapped chest", stateAt(Material.TRAPPED_CHEST, 39)));
        missing.addAll(walk("hanging sign", stateAt(Material.OAK_HANGING_SIGN, 41)));
        missing.addAll(walk("wall sign", stateAt(Material.OAK_WALL_SIGN, 43)));
        missing.addAll(walk("crafter", stateAt(Material.CRAFTER, 45)));
        missing.addAll(walk("campfire", stateAt(Material.CAMPFIRE, 47)));
        missing.addAll(walk("beehive", stateAt(Material.BEEHIVE, 49)));
        missing.addAll(walk("jukebox", stateAt(Material.JUKEBOX, 51)));
        missing.addAll(walk("decorated pot", stateAt(Material.DECORATED_POT, 53)));
        missing.addAll(walk("chiseled bookshelf", stateAt(Material.CHISELED_BOOKSHELF, 55)));
        missing.addAll(walk("command block", stateAt(Material.COMMAND_BLOCK, 57)));
        missing.addAll(walk("beacon", stateAt(Material.BEACON, 59)));
        missing.addAll(walk("enchanting table", stateAt(Material.ENCHANTING_TABLE, 61)));
        missing.addAll(walk("conduit", stateAt(Material.CONDUIT, 63)));
        missing.addAll(walk("bell", stateAt(Material.BELL, 65)));
        var lecternBase = (McsBlockState) stateAt(Material.LECTERN, 33);
        missing.addAll(walk("lectern", TileStates.lectern(server, lecternBase, null, 0)));
        int[] genTerrain = new int[256];
        genTerrain[0] = BlockIds.defaultState(Material.CHEST);
        genTerrain[1] = BlockIds.defaultState(Material.BARREL);
        String genTiles = Nbt.toHex(Nbt.write(java.util.Map.of(
                "0", java.util.Map.of("id", "minecraft:chest"),
                "1", java.util.Map.of("id", "minecraft:barrel"))));
        try (var gen = new StructureRegion(server.world(), 0, 0, 64, genTerrain, genTiles, null, null)) {
            missing.addAll(walk("gen chest", gen.stateAt(0)));
            missing.addAll(walk("gen barrel", gen.stateAt(1)));
        }
        assertEquals(List.of(), missing);

        var board = server.getScoreboardManager().getNewScoreboard();
        var obj = board.registerNewObjective("test", org.bukkit.scoreboard.Criteria.DUMMY, "Test");
        var team = board.registerNewTeam("t1");
        List<String> sbMissing = new ArrayList<>();
        sbMissing.addAll(walk("objective", obj));
        sbMissing.addAll(walk("team", team));
        sbMissing.addAll(walk("score", obj.getScore("alice")));
        sbMissing.addAll(walk("bossbar", server.createBossBar("bar", org.bukkit.boss.BarColor.BLUE, org.bukkit.boss.BarStyle.SOLID)));
        assertEquals(List.of(), sbMissing);

        fake.callAnswers.put("decoration_get", new String[] {Nbt.toHex(Nbt.write(java.util.Map.of()))});
        List<String> bannerMissing = walk("banner", stateAt(Material.WHITE_BANNER, 35));
        assertEquals(List.of("banner Flag#setBaseColor A banner block's base color is determined by its material"), bannerMissing);
        List<String> skullMissing = walk("skull", stateAt(Material.PLAYER_HEAD, 37));
        assertEquals(List.of("skull Head#setSkullType Skull#setSkullType is obsolete; use the block material"), skullMissing);
    }

    @Test
    void everyBlockDataMethodMapsToAProperty() {
        List<String> missing = new ArrayList<>();
        for (Material mat : Material.values()) {
            if (mat.isLegacy() || BlockIds.defaultState(mat) < 0) continue;
            org.bukkit.block.data.BlockData d = McsBlockData.ofMaterial(mat);
            for (Class<?> iface : d.getClass().getInterfaces()) {
                for (Method m : iface.getMethods()) {
                    if (Modifier.isStatic(m.getModifiers())) continue;
                    String n = m.getName();
                    if (n.equals("getPistonMoveReaction")
                            || n.equals("isSupported") || n.equals("canPlace") || n.equals("isPreferredTool") || n.equals("getDestroySpeed")
                            || n.equals("isRandomlyTicked") || n.equals("requiresCorrectToolForDrops")
                            || n.equals("getBlockDataClass") || n.equals("createBlockState")
                            || n.equals("getPlacementMaterial") || n.equals("getMaterial") || n.equals("getAsString")
                            || n.equals("clone") || n.equals("matches") || n.equals("merge") || n.equals("copyTo")
                            || n.equals("rotate") || n.equals("mirror")) continue;
                    Object[] args = new Object[m.getParameterCount()];
                    for (int i = 0; i < args.length; i++) {
                        Class<?> t = m.getParameterTypes()[i];
                        args[i] = t == org.bukkit.block.BlockFace.class ? org.bukkit.block.BlockFace.NORTH : zero(t);
                        if (t == org.bukkit.block.BlockSupport.class) args[i] = org.bukkit.block.BlockSupport.FULL;
                        if (t == org.bukkit.Note.class) args[i] = new org.bukkit.Note(1);
                    }
                    try {
                        m.invoke(d, args);
                    } catch (InvocationTargetException ex) {
                        Throwable c = ex.getCause();
                        if (c instanceof UnsupportedOperationException || c instanceof AbstractMethodError) {
                            missing.add(mat + " " + iface.getSimpleName() + "#" + n + " " + c.getMessage());
                        }
                    } catch (ReflectiveOperationException ex) {
                        throw new AssertionError(ex);
                    }
                }
            }
        }
        assertEquals(List.of(), missing.stream().map(x -> x.replaceFirst("^\\S+ ", "")).distinct().sorted().limit(60).toList());
    }
}
