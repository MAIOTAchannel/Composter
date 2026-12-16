package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

import dev.composter.bridge.Dto.*;

/** {@link CoreBackend} over the JNI natives of {@link Natives}. */
final class JniBackend implements CoreBackend {
    private static String u(UUID id) {
        return id.toString();
    }

    private static Stack stackOf(Object[] packed) {
        return packed == null ? null : Codec.decodeStack((int[]) packed[0], (String[]) packed[1]);
    }

    @Override public int maxPlayers() { return Natives.maxPlayers(); }
    @Override public long currentTick() { return Natives.currentTick(); }
    @Override public void requestShutdown() { Natives.requestShutdown(); }
    @Override public void saveAll() { Natives.saveAll(); }
    @Override public void consoleMessage(String text) { Natives.consoleMessage(text); }

    @Override
    public void setCommands(List<CommandInfo> commands) {
        Natives.setCommands(commands.stream().map(CommandInfo::name).toArray(String[]::new),
                commands.stream().map(CommandInfo::description).toArray(String[]::new));
    }

    @Override
    public void setCommandPermissions(UUID player, List<String> labels) {
        Natives.setCommandPermissions(u(player), labels.toArray(String[]::new));
    }

    @Override public boolean isOp(UUID player) { return Natives.isOp(u(player)); }
    @Override public void setOp(UUID player, String name, boolean op) { Natives.setOp(u(player), name, op); }

    @Override public String worldName() { return Natives.worldName(); }
    @Override public long worldSeed() { return Natives.worldSeed(); }

    @Override
    public Spawn worldSpawn() {
        double[] d = Natives.worldSpawn();
        return new Spawn(new Pos(d[0], d[1], d[2]), new Rot((float) d[3], (float) d[4]));
    }

    @Override
    public boolean setWorldSpawn(Spawn spawn) {
        Pos p = spawn.position();
        Rot r = spawn.rotation();
        return Natives.setWorldSpawn(p.x(), p.y(), p.z(), r.yaw(), r.pitch());
    }

    @Override public int difficulty() { return Natives.difficulty(); }
    @Override public void setDifficulty(int difficulty) { Natives.setDifficulty(difficulty); }
    @Override public long[] time() { return Natives.time(); }
    @Override public void setTimeOfDay(long t) { Natives.setTimeOfDay(t); }
    @Override public int[] weather() { return Natives.weather(); }
    @Override public void setWeather(int clear, int rain, int thunder, boolean raining, boolean thundering) {
        Natives.setWeather(clear, rain, thunder, raining ? 1 : 0, thundering ? 1 : 0);
    }
    @Override public int block(int x, int y, int z) { return Natives.getBlock(x, y, z); }
    @Override public boolean setBlock(int x, int y, int z, int s) { return Natives.setBlock(x, y, z, s); }
    @Override public int blockIn(int d, int x, int y, int z) { return Natives.getBlockIn(d, x, y, z); }
    @Override public boolean setBlockIn(int d, int x, int y, int z, int s) { return Natives.setBlockIn(d, x, y, z, s); }
    @Override public int playerDimension(UUID p) { return Natives.playerDimension(u(p)); }

    @Override
    public boolean teleportDimension(UUID p, int dimension, Pos pos, Rot rot) {
        return Natives.teleportDimension(u(p), dimension, pos.x(), pos.y(), pos.z(), rot.yaw(), rot.pitch());
    }
    @Override public int highestBlockY(int x, int z) { return Natives.highestBlockY(x, z); }
    @Override public int enterDimension(int dimension) { return Natives.enterDimension(dimension); }

    @Override
    public double[] respawnPoint(UUID player) {
        double[] d = Natives.respawnPoint(u(player));
        return d == null || d.length == 0 ? null : d;
    }

    @Override
    public boolean setRespawnPoint(UUID player, int dimension, int x, int y, int z, boolean forced, boolean clear) {
        return Natives.setRespawnPoint(u(player), dimension, x, y, z, forced, clear);
    }

    @Override public double[] worldBorder(int dimension) { return Natives.worldBorder(dimension); }
    @Override public boolean setWorldBorder(int dimension, int what, double a, double b) {
        return Natives.setWorldBorder(dimension, what, a, b);
    }

    @Override
    public void playSound(Pos p, String sound, float volume, float pitch, int source, long seed) {
        Natives.playSound(p.x(), p.y(), p.z(), sound, volume, pitch, source, seed);
    }

    @Override
    public List<EntityInfo> entities() {
        List<EntityInfo> out = new ArrayList<>();
        for (int id : Natives.entityIds()) {
            EntityInfo e = entity(id);
            if (e != null) out.add(e);
        }
        return out;
    }

    @Override
    public EntityInfo entity(int id) {
        double[] d = Natives.entityState(id);
        if (d == null) return null;
        String uuid = Natives.entityUuid(id);
        if (uuid == null) return null;
        return Codec.decodeEntity(id, uuid, d, stackOf(Natives.entityStack(id)));
    }

    @Override
    public int spawnItem(Pos p, Stack stack, Vel v) {
        Codec.Packed k = Codec.encodeStack(stack);
        return Natives.spawnItem(p.x(), p.y(), p.z(), v.x(), v.y(), v.z(), k.ints(), k.strs());
    }

    @Override
    public ItemState itemState(int id) {
        long[] d = Natives.itemState(id);
        if (d == null) return null;
        String owner = Natives.itemActor(id, 0);
        String thrower = Natives.itemActor(id, 1);
        return new ItemState((int) d[0], (int) d[1], (int) d[2], d[3] != 0, d[4] != 0,
                owner == null ? null : UUID.fromString(owner), thrower == null ? null : UUID.fromString(thrower), d[5] != 0);
    }

    @Override
    public boolean setItemState(int id, ItemState s) {
        return Natives.setItemState(id, s.pickupDelay(), s.ticks(), s.age(), s.unlimitedLifetime(), s.gravity(),
                s.owner() == null ? null : s.owner().toString(), s.thrower() == null ? null : s.thrower().toString());
    }

    @Override public int light(int x, int y, int z) { return Natives.lightAt(x, y, z); }
    @Override public String biome(int x, int y, int z) { return Natives.biomeAt(x, y, z); }
    @Override public int powerFrom(int x, int y, int z, int face) { return Natives.powerFrom(x, y, z, face); }

    @Override
    public List<Stack> blockDrops(int x, int y, int z, Stack tool) {
        Codec.Packed k = Codec.encodeStack(tool);
        List<Stack> out = Codec.fromObjects(Natives.blockDrops(x, y, z, k.ints(), k.strs()));
        return out == null ? List.of() : out;
    }

    @Override
    public boolean breakNaturally(int x, int y, int z, Stack tool, boolean dropLoot) {
        Codec.Packed k = Codec.encodeStack(tool);
        return Natives.breakNaturally(x, y, z, k.ints(), k.strs(), dropLoot);
    }

    @Override
    public BlockProps blockProps(int state) {
        double[] d = Natives.blockProps(state);
        if (d == null) return null;
        int n = (int) d[6];
        List<double[]> boxes = new ArrayList<>(n);
        for (int i = 0; i < n; i++) boxes.add(java.util.Arrays.copyOfRange(d, 7 + i * 6, 13 + i * 6));
        return new BlockProps(d[0], d[1], (int) d[2], (int) d[3], (int) d[4], (int) d[5], boxes);
    }

    @Override public void setDefaultGameMode(int gameMode) { Natives.setDefaultGameMode(gameMode); }

    @Override
    public ServerSettings serverSettings() {
        int[] d = Natives.serverSettings();
        return new ServerSettings(d[0], d[1], d[2]);
    }

    @Override public int[] recipeData() { return Natives.recipeData(); }
    @Override public String[] recipeNames() { return Natives.recipeNames(); }
    @Override public int[] cookingData() { return Natives.cookingData(); }
    @Override public String[] cookingNames() { return Natives.cookingNames(); }
    @Override public boolean isPreferredTool(int state, int item) { return Natives.isPreferredTool(state, item); }
    @Override public String[] tagNames(int registry) { return Natives.tagNames(registry); }
    @Override public String[] tagMembers(int registry, String name) { return Natives.tagMembers(registry, name); }
    @Override public int matchCrafting(int[] items, int width, int height) { return Natives.matchCrafting(items, width, height); }

    @Override public boolean removeEntity(int id) { return Natives.removeEntity(id); }
    @Override public boolean teleportEntity(int id, Pos p) { return Natives.teleportEntity(id, p.x(), p.y(), p.z()); }
    @Override public boolean setEntityVelocity(int id, Vel v) { return Natives.setEntityVelocity(id, v.x(), v.y(), v.z()); }

    @Override
    public boolean setEntityItem(int id, Stack stack) {
        Codec.Packed k = Codec.encodeStack(stack);
        return Natives.setEntityItem(id, k.ints(), k.strs());
    }

    @Override
    public List<PlayerInfo> onlinePlayers() {
        List<PlayerInfo> out = new ArrayList<>();
        for (String id : Natives.onlinePlayerIds()) {
            PlayerInfo p = player(UUID.fromString(id));
            if (p != null) out.add(p);
        }
        return out;
    }

    @Override
    public PlayerInfo player(UUID id) {
        String name = Natives.playerName(u(id));
        if (name == null) return null;
        double[] d = Natives.playerState(u(id));
        return d == null ? null : Codec.decodePlayer(id, name, d);
    }

    @Override public boolean sendMessage(UUID p, String t) { return Natives.sendMessage(u(p), t); }
    @Override public void broadcastMessage(String t) { Natives.broadcastMessage(t); }
    @Override public boolean sendActionBar(UUID p, String t) { return Natives.sendActionBar(u(p), t); }

    @Override
    public boolean sendTitle(UUID p, String title, String sub, int in, int stay, int out) {
        return Natives.sendTitle(u(p), title, sub, in, stay, out);
    }

    @Override
    public boolean playSoundTo(UUID p, Pos pos, String sound, float volume, float pitch, int source, long seed) {
        return Natives.playSoundTo(u(p), pos.x(), pos.y(), pos.z(), sound, volume, pitch, source, seed);
    }

    @Override public boolean kick(UUID p, String reason) { return Natives.kick(u(p), reason); }

    @Override
    public boolean teleport(UUID p, Pos pos, Rot rot) {
        return Natives.teleport(u(p), pos.x(), pos.y(), pos.z(), rot.yaw(), rot.pitch());
    }

    @Override public boolean setVelocity(UUID p, Vel v) { return Natives.setVelocity(u(p), v.x(), v.y(), v.z()); }
    @Override public boolean setGameMode(UUID p, int m) { return Natives.setGameMode(u(p), m); }
    @Override public boolean setHealth(UUID p, float h) { return Natives.setHealth(u(p), h); }
    @Override public boolean damage(UUID p, float a) { return Natives.damage(u(p), a); }
    @Override public boolean setFood(UUID p, int f, float s) { return Natives.setFood(u(p), f, s); }
    @Override public int[] experience(UUID p) { return Natives.experience(u(p)); }
    @Override public boolean setExperience(UUID p, int level, float progress, int total) { return Natives.setExperience(u(p), level, progress, total); }
    @Override public boolean giveExperience(UUID p, int amount) { return Natives.giveExperience(u(p), amount); }
    @Override public boolean giveExperienceLevels(UUID p, int amount) { return Natives.giveExperienceLevels(u(p), amount); }
    @Override public boolean setPlayerListName(UUID p, String n) { return Natives.setPlayerListName(u(p), n); }

    @Override
    public boolean setPlayerListHeaderFooter(UUID p, String h, String f) {
        return Natives.setPlayerListHeaderFooter(u(p), h, f);
    }

    @Override
    public boolean setSidebar(UUID p, Sidebar s) {
        if (s == null) return Natives.setSidebar(u(p), null, new String[0], new int[0]);
        return Natives.setSidebar(u(p), s.title(), Codec.sidebarTexts(s), Codec.sidebarScores(s));
    }

    @Override
    public List<Stack> inventory(UUID p) {
        return Codec.fromObjects(Natives.inventory(u(p)));
    }

    @Override
    public SlotRead slot(UUID p, SlotRef s) {
        Object[] o = Natives.slot(u(p), s.kind(), s.index());
        return o == null ? new SlotRead(false, null) : new SlotRead(true, stackOf(o));
    }

    @Override
    public boolean setSlot(UUID p, SlotRef s, Stack item) {
        Codec.Packed k = Codec.encodeStack(item);
        return Natives.setSlot(u(p), s.kind(), s.index(), k.ints(), k.strs());
    }

    @Override
    public int giveItem(UUID p, Stack stack) {
        Codec.Packed k = Codec.encodeStack(stack);
        return Natives.giveItem(u(p), k.ints(), k.strs());
    }

    @Override public boolean setHeldSlot(UUID p, int slot) { return Natives.setHeldSlot(u(p), slot); }

    @Override public long createContainer(int rows, String title) { return Natives.createContainer(rows, title); }
    @Override public boolean removeContainer(long c) { return Natives.removeContainer(c); }
    @Override public long blockContainer(int x, int y, int z) { return Natives.blockContainer(x, y, z); }
    @Override public List<Stack> containerItems(long c) { return Codec.fromObjects(Natives.containerItems(c)); }

    @Override public List<Stack> enderItems(UUID p) { return Codec.fromObjects(Natives.enderItems(u(p))); }

    @Override
    public boolean setEnderSlot(UUID p, int slot, Stack item) {
        Codec.Packed k = Codec.encodeStack(item);
        return Natives.setEnderSlot(u(p), slot, k.ints(), k.strs());
    }

    @Override
    public List<String[]> gameRules() {
        String[] lines = ext("rules");
        List<String[]> out = new java.util.ArrayList<>();
        if (lines != null) for (String l : lines) out.add(l.split("\t", -1));
        return out;
    }

    @Override
    public int vehicleOf(int rider) {
        String[] r = ext("vehicle", Integer.toString(rider));
        return r == null || r.length == 0 ? -1 : Integer.parseInt(r[0]);
    }

    @Override
    public List<Integer> ridersOf(int vehicle) {
        String[] r = ext("riders", Integer.toString(vehicle));
        List<Integer> out = new java.util.ArrayList<>();
        if (r != null) for (String s : r) out.add(Integer.parseInt(s));
        return out;
    }

    @Override public boolean mount(int rider, int vehicle) { return ext("mount", Integer.toString(rider), Integer.toString(vehicle)) != null; }

    @Override public boolean dismount(int rider) { return ext("dismount", Integer.toString(rider)) != null; }

    @Override public boolean setGameRule(String name, String value) { return ext("set_rule", name, value) != null; }

    @Override
    public boolean setContainerSlot(long c, int slot, Stack item) {
        Codec.Packed k = Codec.encodeStack(item);
        return Natives.setContainerSlot(c, slot, k.ints(), k.strs());
    }

    @Override
    public List<UUID> containerViewers(long c) {
        String[] ids = Natives.containerViewers(c);
        List<UUID> out = new ArrayList<>();
        if (ids != null) for (String s : ids) out.add(UUID.fromString(s));
        return out;
    }

    @Override public boolean openContainer(UUID p, long c) { return Natives.openContainer(u(p), c); }
    @Override public boolean openCraftingTable(UUID p) { return Natives.openCraftingTable(u(p)); }
    @Override public boolean closeContainer(UUID p) { return Natives.closeContainer(u(p)); }
    @Override public long openContainerOf(UUID p) { return Natives.openContainerOf(u(p)); }
    @Override public int[] enchantmentOffers(long id) { return Natives.enchantmentOffers(id); }
    @Override public boolean setEnchantmentOffers(long id, int[] values) { return Natives.setEnchantmentOffers(id, values); }
    @Override public int[] anvilState(long id) { return Natives.anvilState(id); }
    @Override public String anvilRename(long id) { return Natives.anvilRename(id); }
    @Override public boolean setAnvilState(long id, int[] values) { return Natives.setAnvilState(id, values); }

    // ---- entities of every kind, player status, effects (Natives.extCall) ----
    @Override public String[] call(String op, String... args) { return ext(op, args); }

    @Override public String[] callItems(String op, List<Stack> stacks, String... args) {
        Codec.Packed k = Codec.encodeStacks(stacks);
        return Natives.extCallItems(op, args, k.ints(), k.strs());
    }

    @Override public StackAnswer callStacks(String op, List<Stack> stacks, String... args) {
        Codec.Packed k = Codec.encodeStacks(stacks);
        Object[] o = Natives.extCallStacks(op, args, k.ints(), k.strs());
        return o == null ? null : new StackAnswer(Codec.decodeStacks((int[]) o[0], (String[]) o[1]), (String[]) o[2]);
    }

    private static String[] ext(String op, String... args) {
        return Natives.extCall(op, args);
    }

    private static String id(UUID player, int entityId) {
        return player == null ? "" : player.toString();
    }

    @Override
    public List<WorldEntityInfo> worldEntities() {
        String[] lines = ext("entities");
        List<WorldEntityInfo> out = new ArrayList<>();
        if (lines != null) for (String l : lines) out.add(WorldEntityInfo.parse(l));
        return out;
    }

    @Override
    public WorldEntityInfo worldEntity(int entityId) {
        String[] r = ext("entity", Integer.toString(entityId));
        return r == null || r.length == 0 ? null : WorldEntityInfo.parse(r[0]);
    }

    @Override
    public int spawnMob(String type, Pos p) {
        String[] r = ext("spawn_mob", type, Double.toString(p.x()), Double.toString(p.y()), Double.toString(p.z()));
        return r == null || r.length == 0 ? -1 : Integer.parseInt(r[0]);
    }

    @Override
    public double mobAttribute(int id, String attribute) {
        String[] r = ext("mob_attribute", Integer.toString(id), attribute);
        return r == null || r.length == 0 ? Double.NaN : Double.parseDouble(r[0]);
    }

    @Override public boolean setMobAttribute(int id, String attribute, double value) {
        return ext("set_mob_attribute", Integer.toString(id), attribute, Double.toString(value)) != null;
    }

    @Override
    public int playerStatistic(UUID player, String type, String key) {
        String[] r = ext("player_statistic", player.toString(), type, key);
        return r == null || r.length == 0 ? -1 : Integer.parseInt(r[0]);
    }

    @Override
    public boolean setPlayerStatistic(UUID player, String type, String key, int value) {
        return ext("set_player_statistic", player.toString(), type, key, Integer.toString(value)) != null;
    }

    @Override
    public double playerAttribute(UUID player, String attribute) {
        String[] r = ext("player_attribute", player.toString(), attribute);
        return r == null || r.length == 0 ? Double.NaN : Double.parseDouble(r[0]);
    }

    @Override
    public double playerAttributeBase(UUID player, String attribute) {
        String[] r = ext("player_attribute_base", player.toString(), attribute);
        return r == null || r.length == 0 ? Double.NaN : Double.parseDouble(r[0]);
    }

    @Override
    public boolean setPlayerAttributeBase(UUID player, String attribute, double value) {
        return ext("set_player_attribute_base", player.toString(), attribute, Double.toString(value)) != null;
    }

    @Override
    public List<AttrMod> playerAttributeModifiers(UUID player, String attribute) {
        String[] r = ext("player_attribute_modifiers", player.toString(), attribute);
        List<AttrMod> out = new java.util.ArrayList<>();
        for (int i = 0; r != null && i + 2 < r.length; i += 3) out.add(new AttrMod(r[i], Double.parseDouble(r[i + 1]), Integer.parseInt(r[i + 2])));
        return out;
    }

    @Override
    public boolean addPlayerAttributeModifier(UUID player, String attribute, AttrMod m) {
        return ext("add_player_attribute_modifier", player.toString(), attribute, m.id(), Double.toString(m.amount()), Integer.toString(m.op())) != null;
    }

    @Override
    public boolean removePlayerAttributeModifier(UUID player, String attribute, String id) {
        return ext("remove_player_attribute_modifier", player.toString(), attribute, id) != null;
    }

    @Override
    public int[] hungerRates(UUID player) {
        String[] r = ext("hunger_rates", player.toString());
        if (r == null || r.length < 3) return null;
        return new int[] {Integer.parseInt(r[0]), Integer.parseInt(r[1]), Integer.parseInt(r[2])};
    }

    @Override
    public boolean setHungerRate(UUID player, int which, int ticks) {
        return ext("set_hunger_rate", player.toString(), Integer.toString(which), Integer.toString(ticks)) != null;
    }

    @Override
    public boolean placeFeature(int x, int y, int z, String feature, long seed) {
        return ext("place_feature", Integer.toString(x), Integer.toString(y), Integer.toString(z), feature, Long.toString(seed)) != null;
    }

    @Override public boolean setBiome(int x, int y, int z, String biomeKey) {
        return ext("set_biome", Integer.toString(x), Integer.toString(y), Integer.toString(z), biomeKey) != null;
    }

    @Override
    public int spawnFallingBlock(double x, double y, double z, int state) {
        String[] r = ext("spawn_falling_block", Double.toString(x), Double.toString(y), Double.toString(z), Integer.toString(state));
        return r == null || r.length == 0 ? -1 : Integer.parseInt(r[0]);
    }

    @Override
    public int spawnArrow(double x, double y, double z, double dx, double dy, double dz, float speed, float spread, boolean spectral) {
        String[] r = ext("spawn_arrow", Double.toString(x), Double.toString(y), Double.toString(z), Double.toString(dx),
                Double.toString(dy), Double.toString(dz), Float.toString(speed), Float.toString(spread), spectral ? "1" : "0");
        return r == null || r.length == 0 ? -1 : Integer.parseInt(r[0]);
    }

    @Override public boolean damageMob(int id, float amount) { return ext("damage_mob", Integer.toString(id), Float.toString(amount)) != null; }

    @Override
    public int strikeLightning(Pos p) {
        String[] r = ext("lightning", Double.toString(p.x()), Double.toString(p.y()), Double.toString(p.z()));
        return r == null || r.length == 0 ? -1 : Integer.parseInt(r[0]);
    }

    @Override
    public boolean createExplosion(Pos p, float power, boolean fire, boolean breakBlocks) {
        return ext("explode", Double.toString(p.x()), Double.toString(p.y()), Double.toString(p.z()), Float.toString(power),
                fire ? "1" : "0", breakBlocks ? "1" : "0") != null;
    }

    @Override
    public PlayerStatus playerStatus(UUID player) {
        String[] r = ext("status", u(player));
        if (r == null || r.length < 7) return null;
        return new PlayerStatus(Integer.parseInt(r[0]), Double.parseDouble(r[1]), Integer.parseInt(r[2]), Float.parseFloat(r[3]),
                Float.parseFloat(r[4]), Float.parseFloat(r[5]), Integer.parseInt(r[6]));
    }

    @Override
    public boolean setPlayerStatus(UUID player, String key, double value) {
        return ext("set_status", u(player), key, Double.toString(value)) != null;
    }

    @Override
    public List<EffectDto> effects(UUID player, int entityId) {
        String[] r = ext("effects", id(player, entityId), Integer.toString(entityId));
        if (r == null) return null;
        List<EffectDto> out = new ArrayList<>();
        for (String l : r) {
            String[] f = l.split(",");
            out.add(new EffectDto(Integer.parseInt(f[0]), Integer.parseInt(f[1]), Integer.parseInt(f[2]), f[3].equals("1"),
                    f[4].equals("1"), f[5].equals("1")));
        }
        return out;
    }

    @Override
    public boolean addEffect(UUID player, int entityId, EffectDto e) {
        int flags = (e.ambient() ? 1 : 0) | (e.particles() ? 2 : 0) | (e.icon() ? 4 : 0);
        return ext("add_effect", id(player, entityId), Integer.toString(entityId), Integer.toString(e.effect()),
                Integer.toString(e.amplifier()), Integer.toString(e.duration()), Integer.toString(flags)) != null;
    }

    @Override
    public boolean removeEffect(UUID player, int entityId, int effect) {
        return ext("remove_effect", id(player, entityId), Integer.toString(entityId), Integer.toString(effect)) != null;
    }

    @Override
    public boolean sendBlockChange(UUID player, int x, int y, int z, int state) {
        return ext("block_change", u(player), Integer.toString(x), Integer.toString(y), Integer.toString(z), Integer.toString(state)) != null;
    }

    @Override
    public boolean transfer(UUID player, String host, int port) {
        return ext("transfer", u(player), host, Integer.toString(port)) != null;
    }

    @Override
    public boolean bossBar(UUID player, UUID bar, String op, String... args) {
        String[] a = new String[3 + args.length];
        a[0] = u(player);
        a[1] = bar.toString();
        a[2] = op;
        System.arraycopy(args, 0, a, 3, args.length);
        return ext("bossbar", a) != null;
    }

    @Override
    public boolean stopSound(UUID player, String category, String sound) {
        return ext("stop_sound", u(player), category == null ? "" : category, sound == null ? "" : sound) != null;
    }

    @Override
    public boolean openSignEditor(UUID player, int x, int y, int z, boolean front) {
        return ext("open_sign", u(player), Integer.toString(x), Integer.toString(y), Integer.toString(z), front ? "1" : "0") != null;
    }

    @Override
    public boolean blockDamage(UUID player, int x, int y, int z, int stage, int breaker) {
        return ext("block_damage", u(player), Integer.toString(x), Integer.toString(y), Integer.toString(z),
                Integer.toString(stage), Integer.toString(breaker)) != null;
    }

    @Override
    public boolean openBook(UUID player, boolean offHand) {
        return ext("open_book", u(player), offHand ? "1" : "0") != null;
    }

    @Override
    public boolean signChange(UUID player, int x, int y, int z, int dyeColor, boolean glowing, String[] lines) {
        return ext("sign_change", u(player), Integer.toString(x), Integer.toString(y), Integer.toString(z),
                Integer.toString(dyeColor), glowing ? "1" : "0", lines[0], lines[1], lines[2], lines[3]) != null;
    }

    @Override
    public boolean animate(int entityId, int kind) {
        return ext("animate", Integer.toString(entityId), Integer.toString(kind)) != null;
    }

    @Override
    public boolean sendEquipment(UUID player, int entityId, int slot, Stack item) {
        Codec.Packed k = Codec.encodeStack(item);
        return Natives.sendEquipment(u(player), entityId, slot, k.ints(), k.strs());
    }

    @Override
    public List<String> recipes(UUID player) {
        String[] r = ext("recipes", u(player));
        return r == null ? null : List.of(r);
    }

    @Override
    public int changeRecipes(UUID player, List<String> names, boolean unlock) {
        String[] a = new String[2 + names.size()];
        a[0] = u(player);
        a[1] = unlock ? "1" : "0";
        for (int i = 0; i < names.size(); i++) a[2 + i] = names.get(i);
        String[] r = ext("recipe_change", a);
        return r == null || r.length == 0 ? -1 : Integer.parseInt(r[0]);
    }

    @Override
    public List<int[]> loadedChunks() {
        String[] r = ext("chunks");
        List<int[]> out = new ArrayList<>();
        if (r != null) {
            for (String l : r) {
                String[] f = l.split(",");
                out.add(new int[] {Integer.parseInt(f[0]), Integer.parseInt(f[1])});
            }
        }
        return out;
    }

    @Override
    public List<String> advancementIds() {
        String[] r = ext("adv_ids");
        return r == null ? List.of() : List.of(r);
    }

    @Override
    public AdvInfo advancementInfo(String id) {
        String[] r = ext("adv_info", id);
        if (r == null || r.length < 12) return null;
        List<String> criteria = r[11].isEmpty() ? List.of() : List.of(r[11].split(","));
        List<List<String>> groups = new ArrayList<>();
        for (int i = 12; i < r.length; i++) groups.add(r[i].isEmpty() ? List.of() : List.of(r[i].split(",")));
        AdvDisplay display = "1".equals(r[1]) ? new AdvDisplay(r[2], r[3], r[4], r[5], "1".equals(r[6]), "1".equals(r[7]),
                "1".equals(r[8]), Float.parseFloat(r[9]), Float.parseFloat(r[10])) : null;
        return new AdvInfo(r[0].isEmpty() ? null : r[0], criteria, groups, display);
    }

    @Override
    public java.util.Map<String, Long> advancementProgress(UUID player, String id) {
        String[] r = ext("adv_progress", u(player), id);
        if (r == null) return null;
        java.util.Map<String, Long> out = new java.util.TreeMap<>();
        for (String l : r) {
            int eq = l.lastIndexOf('=');
            out.put(l.substring(0, eq), Long.parseLong(l.substring(eq + 1)));
        }
        return out;
    }

    @Override
    public int changeCriterion(UUID player, String id, String criterion, boolean award) {
        String[] r = ext("adv_change", u(player), id, criterion, award ? "1" : "0");
        return r == null || r.length == 0 ? -1 : Integer.parseInt(r[0]);
    }
}
