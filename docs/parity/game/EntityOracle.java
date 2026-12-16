import java.io.*;
import java.nio.file.*;
import java.util.*;
import com.mojang.authlib.GameProfile;
import com.mojang.brigadier.tree.CommandNode;
import net.minecraft.commands.CommandSourceStack;
import io.netty.channel.embedded.EmbeddedChannel;
import net.minecraft.SharedConstants;
import net.minecraft.commands.arguments.blocks.BlockStateParser;
import net.minecraft.core.*;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.ResourceKey;
import net.minecraft.network.protocol.game.ServerboundPlaceRecipePacket;
import net.minecraft.world.item.crafting.display.RecipeDisplayEntry;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.Connection;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.network.protocol.game.ServerboundAcceptTeleportationPacket;
import net.minecraft.network.protocol.game.ServerboundClientTickEndPacket;
import net.minecraft.network.protocol.game.ServerboundMovePlayerPacket;
import net.minecraft.resources.Identifier;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.*;
import net.minecraft.server.network.CommonListenerCookie;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.Container;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.item.FallingBlockEntity;
import net.minecraft.world.entity.item.ItemEntity;
import net.minecraft.world.entity.item.PrimedTnt;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.item.*;
import net.minecraft.world.level.*;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.levelgen.structure.BoundingBox;
import net.minecraft.world.level.storage.LevelStorageSource;
import net.minecraft.world.phys.*;

/**
 * Entity oracle of the 26.3 game logic (the entity counterpart of TickOracle): builds each scenario of
 * `entity-scenarios.tsv` with the real commands, entity loading (`/summon` with NBT, so no finalizeSpawn
 * randomness) and player actions, runs ServerLevel.tick plus the player's own tick one game tick at a time and
 * prints, at every recorded tick, the blocks of the scenario box, every entity near it and the audit player's
 * survival state. Usage: `@world scenarios.tsv out.tsv`. One output row per observed quantity:
 * `id rep tick key value` (see ENTITY-ORACLE.md for the keys).
 */
public class EntityOracle {
    static final BlockPos ORIGIN = new BlockPos(0, 100, 0);
    static final int MARGIN = 8;
    static ServerLevel level;
    static ServerPlayer player;
    static MinecraftServer srv;
    static PrintWriter out;

    static void command(String line) {
        var src = srv.createCommandSourceStack().withSuppressedOutput().withPosition(Vec3.atCenterOf(ORIGIN));
        srv.getCommands().performPrefixedCommand(src, line);
    }

    static String commandFeedback(String line) {
        var messages = new ArrayList<String>();
        var sink = new net.minecraft.commands.CommandSource() {
            public void sendSystemMessage(net.minecraft.network.chat.Component message) {
                messages.add(message.getString());
            }
            public boolean acceptsSuccess() { return true; }
            public boolean acceptsFailure() { return true; }
            public boolean shouldInformAdmins() { return false; }
        };
        var src = srv.createCommandSourceStack().withSource(sink).withPosition(Vec3.atCenterOf(ORIGIN));
        srv.getCommands().performPrefixedCommand(src, line);
        return String.join("\\n", messages);
    }

    static double[] relD(String xyz) {
        var p = xyz.split(",");
        return new double[]{ORIGIN.getX() + Double.parseDouble(p[0].trim()), ORIGIN.getY() + Double.parseDouble(p[1].trim()),
            ORIGIN.getZ() + Double.parseDouble(p[2].trim())};
    }

    static BlockPos rel(String xyz) {
        var p = xyz.split(",");
        return ORIGIN.offset(Integer.parseInt(p[0].trim()), Integer.parseInt(p[1].trim()), Integer.parseInt(p[2].trim()));
    }

    static String num(double v) { return v == Math.rint(v) ? Long.toString((long) v) : Double.toString(v); }

    /** Replaces `{x,y,z}` (offsets from the origin) by absolute coordinates. */
    static String coords(String text) {
        var sb = new StringBuilder();
        int i = 0;
        while (true) {
            int a = text.indexOf('{', i);
            int b = a < 0 ? -1 : text.indexOf('}', a);
            if (a < 0 || b < 0) {
                sb.append(text.substring(i));
                return sb.toString();
            }
            if (!text.substring(a + 1, b).matches("[-0-9.]+,[-0-9.]+,[-0-9.]+")) {
                sb.append(text, i, a + 1);
                i = a + 1;
                continue;
            }
            var d = relD(text.substring(a + 1, b));
            sb.append(text, i, a).append(num(d[0])).append(' ').append(num(d[1])).append(' ').append(num(d[2]));
            i = b + 1;
        }
    }

    static String abs(BlockPos p) { return p.getX() + " " + p.getY() + " " + p.getZ(); }

    static String f(double v) { return String.format(Locale.ROOT, "%.3f", v); }

    static String show(ItemStack s) {
        return BuiltInRegistries.ITEM.getKey(s.getItem()).getPath() + "*" + s.getCount();
    }

    static void emit(String id, int rep, int tick, String key, String value) {
        out.printf("%s\t%d\t%d\t%s\t%s%n", id, rep, tick, key, value);
    }

    static AABB area(int w, int h, int d) {
        return new AABB(ORIGIN.getX() - MARGIN, ORIGIN.getY() - MARGIN, ORIGIN.getZ() - MARGIN,
            ORIGIN.getX() + w + MARGIN, ORIGIN.getY() + h + MARGIN, ORIGIN.getZ() + d + MARGIN);
    }

    static String type(Entity e) { return BuiltInRegistries.ENTITY_TYPE.getKey(e.getType()).getPath(); }

    /** The entities of the scenario area in the order both oracles use: type, then x, z, y. */
    static List<Entity> entities(int w, int h, int d) {
        var list = new ArrayList<Entity>(level.getEntities((Entity) null, area(w, h, d), e -> e != player && e.isAlive()));
        list.sort(Comparator.comparing(EntityOracle::type).thenComparingDouble(Entity::getX)
            .thenComparingDouble(Entity::getZ).thenComparingDouble(Entity::getY));
        return list;
    }

    static void record(String id, int rep, int tick, int w, int h, int d, String observe) {
        if (observe.contains("blocks")) {
            for (int y = 0; y < h; y++) for (int z = 0; z < d; z++) for (int x = 0; x < w; x++) {
                var pos = ORIGIN.offset(x, y, z);
                var state = level.getBlockState(pos);
                if (state.isAir()) continue;
                var cell = BlockStateParser.serialize(state).replace("minecraft:", "");
                if (level.getBlockEntity(pos) instanceof Container c) {
                    var items = new StringJoiner(",");
                    for (int i = 0; i < c.getContainerSize(); i++) if (!c.getItem(i).isEmpty()) items.add(i + ":" + show(c.getItem(i)));
                    if (items.length() > 0) cell += "{" + items + "}";
                }
                emit(id, rep, tick, "b:" + x + "," + y + "," + z, cell);
            }
        }
        if (observe.contains("entities")) {
            var seen = new HashMap<String, Integer>();
            for (var e : entities(w, h, d)) {
                var t = type(e);
                int n = seen.merge(t, 1, Integer::sum) - 1;
                String hp = "-", extra = "-";
                if (e instanceof LivingEntity l) hp = f(l.getHealth());
                if (e instanceof ItemEntity it) extra = show(it.getItem());
                if (e instanceof PrimedTnt tnt) extra = "fuse" + tnt.getFuse();
                if (e instanceof net.minecraft.world.entity.decoration.ItemFrame fr && !fr.getItem().isEmpty()) extra = show(fr.getItem());
                if (e instanceof net.minecraft.world.entity.ExperienceOrb orb) extra = "value" + orb.getValue();
                if (e instanceof FallingBlockEntity fb) extra = BlockStateParser.serialize(fb.getBlockState()).replace("minecraft:", "");
                var v = e.getDeltaMovement();
                emit(id, rep, tick, "e:" + t + "#" + n,
                    "pos=" + f(e.getX() - ORIGIN.getX()) + "," + f(e.getY() - ORIGIN.getY()) + "," + f(e.getZ() - ORIGIN.getZ())
                        + ";vel=" + f(v.x) + "," + f(v.y) + "," + f(v.z) + ";hp=" + hp + ";ground=" + e.onGround()
                        + ";fire=" + (e.getRemainingFireTicks() > 0) + ";extra=" + extra);
            }
            for (var entry : new TreeMap<>(seen).entrySet()) emit(id, rep, tick, "n:" + entry.getKey(), Integer.toString(entry.getValue()));
        }
        if (observe.contains("player")) {
            emit(id, rep, tick, "p:pos", f(player.getX() - ORIGIN.getX()) + "," + f(player.getY() - ORIGIN.getY()) + "," + f(player.getZ() - ORIGIN.getZ()));
            emit(id, rep, tick, "p:health", f(player.getHealth()));
            emit(id, rep, tick, "p:food", Integer.toString(player.getFoodData().getFoodLevel()));
            emit(id, rep, tick, "p:saturation", f(player.getFoodData().getSaturationLevel()));
            emit(id, rep, tick, "p:air", Integer.toString(player.getAirSupply()));
            try {
                var ex = net.minecraft.world.food.FoodData.class.getDeclaredField("exhaustionLevel");
                ex.setAccessible(true);
                emit(id, rep, tick, "p:exhaustion", f(ex.getFloat(player.getFoodData())));
            } catch (ReflectiveOperationException err) { throw new RuntimeException(err); }
            emit(id, rep, tick, "p:fire", Boolean.toString(player.getRemainingFireTicks() > 0));
            emit(id, rep, tick, "p:xp", Integer.toString(player.totalExperience));
            var effects = new TreeSet<String>();
            for (var inst : player.getActiveEffects())
                effects.add(inst.getEffect().unwrapKey().orElseThrow().identifier().getPath() + ":" + inst.getDuration() + ":" + inst.getAmplifier());
            emit(id, rep, tick, "p:effects", effects.isEmpty() ? "-" : String.join(",", effects));
            var hand = player.getMainHandItem();
            emit(id, rep, tick, "p:hand", hand.isEmpty() ? "-" : show(hand));
        }
        if (observe.contains("clock")) {
            var clock = level.dimensionTypeRegistration().value().defaultClock().orElseThrow();
            emit(id, rep, tick, "cmd:clock", Long.toString(srv.clockManager().getInstance(clock).totalTicks()));
        }
        if (observe.contains("score")) {
            var board = srv.getScoreboard();
            var objective = board.getObjective("points");
            var score = objective == null ? null : board.getPlayerScoreInfo(
                net.minecraft.world.scores.ScoreHolder.forNameOnly("Steve"), objective);
            emit(id, rep, tick, "cmd:score", score == null ? "-" : Integer.toString(score.value()));
        }
        if (observe.startsWith("book:")) {
            var key = ResourceKey.create(Registries.RECIPE, Identifier.withDefaultNamespace(observe.substring(5)));
            emit(id, rep, tick, "book:known", Boolean.toString(player.getRecipeBook().contains(key)));
            for (int n = 0; n <= 4; n++) {
                var item = player.inventoryMenu.getSlot(n).getItem();
                emit(id, rep, tick, "book:slot" + n, item.isEmpty() ? "-" : show(item));
            }
            for (int n = 0; n < 36; n++) {
                var item = player.getInventory().getItem(n);
                emit(id, rep, tick, "book:inv" + n, item.isEmpty() ? "-" : show(item));
            }
        }
        if (observe.contains("world")) {
            emit(id, rep, tick, "w:raining", Boolean.toString(level.isRaining()));
            emit(id, rep, tick, "w:thundering", Boolean.toString(level.isThundering()));
            emit(id, rep, tick, "w:rain", f(level.getRainLevel(1.0F)));
            emit(id, rep, tick, "w:thunder", f(level.getThunderLevel(1.0F)));
        }
    }

    static void reset(int w, int h, int d) {
        var lo = ORIGIN.offset(-MARGIN, -MARGIN, -MARGIN);
        var hi = ORIGIN.offset(w + MARGIN, h + MARGIN, d + MARGIN);
        for (var pos : BlockPos.betweenClosed(lo, hi)) {
            if (!level.getBlockState(pos).isAir()) {
                level.removeBlockEntity(pos);
                level.setBlock(pos, Blocks.AIR.defaultBlockState(), 2 | 16 | 32 | 64);
            }
        }
        var box = BoundingBox.fromCorners(lo, hi);
        level.getBlockTicks().clearArea(box);
        level.getFluidTicks().clearArea(box);
        var all = new ArrayList<Entity>(); for (var e : level.getAllEntities()) if (e != null && e != player) all.add(e); for (var e : all) e.discard();
        player.getInventory().clearContent();
        player.removeAllEffects();
        player.setHealth(player.getMaxHealth());
        player.getFoodData().setFoodLevel(20);
        player.getFoodData().setSaturation(5.0F);
        try {
            for (var name : new String[]{"exhaustionLevel", "tickTimer"}) {
                var field = net.minecraft.world.food.FoodData.class.getDeclaredField(name);
                field.setAccessible(true);
                if (field.getType() == float.class) field.setFloat(player.getFoodData(), 0); else field.setInt(player.getFoodData(), 0);
            }
        } catch (ReflectiveOperationException err) { throw new RuntimeException(err); }
        player.setAirSupply(player.getMaxAirSupply());
        player.clearFire();
        player.setExperiencePoints(0);
        player.setExperienceLevels(0);
        player.totalExperience = 0;
        player.resetFallDistance();
        player.setInvulnerableTime(0);
        player.setGameMode(GameType.CREATIVE);
        away();
    }

    static void away() { player.snapTo(ORIGIN.getX() - 3.5, ORIGIN.getY(), ORIGIN.getZ() - 3.5, 0, 0); }

    // Acknowledge the pending join/position correction before placing the next audit player.
    static void acceptTeleport() throws ReflectiveOperationException {
        var listener = player.connection;
        var pending = listener.getClass().getDeclaredField("awaitingPositionFromClient");
        pending.setAccessible(true);
        if (pending.get(listener) instanceof Vec3 at) {
            var id = listener.getClass().getDeclaredField("awaitingTeleport");
            id.setAccessible(true);
            listener.handleAcceptTeleportPacket(new ServerboundAcceptTeleportationPacket(
                id.getInt(listener), at.x, at.y, at.z, player.getYRot(), player.getXRot()));
        }
    }

    // Async chunk loads can enter entity ticking before their block/entity ticks
    // are ready. A single probe far from the origin is not a readiness barrier.
    static boolean scenarioChunksReady() {
        // All scheduled block/fluid probes are in the origin chunk. Only
        // entities (long minecart/throw trajectories) extend into the next one.
        return level.isPositionEntityTicking(ORIGIN)
                && level.isPositionEntityTicking(ORIGIN.offset(20, 0, 0))
                && level.isPositionTickingWithEntitiesLoaded(net.minecraft.world.level.ChunkPos.pack(ORIGIN));
    }

    static void tick() {
        srv.clockManager().tick();
        level.tick(() -> true);
        while (level.getChunkSource().pollTask()) {}
        if (!player.isRemoved()) {
            // A real player's movement comes from its client: keep the audit player where the scenario put it.
            var at = player.position();
            player.doTick();
            player.setPos(at);
            player.setDeltaMovement(Vec3.ZERO);
            player.resetFallDistance();
        }
    }

    static void use(BlockPos pos, Direction dir, ItemStack hand) {
        player.setItemInHand(InteractionHand.MAIN_HAND, hand);
        player.snapTo(pos.getX() + 0.5, pos.getY() + 2, pos.getZ() + 0.5, 0, 0);
        var hit = new BlockHitResult(Vec3.atCenterOf(pos).add(Vec3.atLowerCornerOf(dir.getUnitVec3i()).scale(0.5)), dir, pos, false);
        player.gameMode.useItemOn(player, level, hand, InteractionHand.MAIN_HAND, hit);
        player.setItemInHand(InteractionHand.MAIN_HAND, ItemStack.EMPTY);
        away();
    }

    static ItemStack stack(String spec) {
        var p = spec.split("\\*");
        var item = BuiltInRegistries.ITEM.getValue(Identifier.parse("minecraft:" + p[0]));
        return new ItemStack(item, p.length > 1 ? Integer.parseInt(p[1]) : 1);
    }

    /** `spawn@x,y,z=type{k=v,...}` as `/summon type x y z {nbt}` (always with NBT: no finalizeSpawn). */
    static void spawn(String spec) {
        var eq = spec.indexOf('=');
        var at = relD(spec.substring(0, eq));
        var rest = spec.substring(eq + 1);
        var brace = rest.indexOf('{');
        var type = brace < 0 ? rest : rest.substring(0, brace);
        var nbt = new StringJoiner(",", "{", "}");
        nbt.add("Rotation:[0f,0f]");
        double[] vel = {0, 0, 0};
        boolean motion = false;
        if (brace >= 0) {
            for (var kv : rest.substring(brace + 1, rest.length() - 1).split(",")) {
                var p = kv.split("=", 2);
                var v = p.length > 1 ? p[1] : "";
                switch (p[0]) {
                    case "vx" -> { vel[0] = Double.parseDouble(v); motion = true; }
                    case "vy" -> { vel[1] = Double.parseDouble(v); motion = true; }
                    case "vz" -> { vel[2] = Double.parseDouble(v); motion = true; }
                    case "noai" -> nbt.add("NoAI:1b");
                    case "fuse" -> nbt.add("fuse:" + v + "s");
                    case "hp" -> nbt.add("Health:" + v + "f");
                    case "baby" -> nbt.add(type.contains("zombie") ? "IsBaby:1b" : "Age:-24000");
                    case "pickup" -> nbt.add("PickupDelay:" + v + "s");
                    case "item" -> { var s = v.split("\\*"); nbt.add("Item:{id:\"minecraft:" + s[0] + "\",count:" + (s.length > 1 ? s[1] : "1") + "}"); }
                    case "value" -> nbt.add("Value:" + v + "s");
                    case "block" -> nbt.add("BlockState:\"minecraft:" + v + "\"");
                    case "yaw" -> { /* rotation below */ }
                    default -> throw new IllegalArgumentException("spawn key " + p[0]);
                }
            }
        }
        if (motion) nbt.add("Motion:[" + vel[0] + "d," + vel[1] + "d," + vel[2] + "d]");
        command("summon minecraft:" + type + " " + num(at[0]) + " " + num(at[1]) + " " + num(at[2]) + " " + nbt);
    }

    static Entity target(String spec, int w, int h, int d) {
        var p = spec.split("#");
        int n = p.length > 1 ? Integer.parseInt(p[1]) : 0;
        for (var e : entities(w, h, d)) if (type(e).equals(p[0]) && n-- == 0) return e;
        throw new IllegalStateException("no entity " + spec);
    }

    // The JSON generator loses sibling registration order, which is visible
    // in /help. For reproducing commands/help-order.tsv set COMPOSTER_COMMAND_ORDER_OUT
    // when running this oracle. Output contains paths and names, never messages.
    private static void recordCommandOrder(Path target) throws IOException {
        try (var out = Files.newBufferedWriter(target)) {
            var root = srv.getCommands().getDispatcher().getRoot();
            record Branch(String path, CommandNode<CommandSourceStack> node) {}
            var queue = new ArrayDeque<Branch>();
            queue.add(new Branch("",root));
            while (!queue.isEmpty()) {
                var branch = queue.removeFirst();
                var children = branch.node().getChildren();
                var order = children.stream().map(CommandNode::getName).toList();
                // composter_data's parser sorts literals before argument names.
                var sorted = children.stream().sorted(Comparator
                    .comparing((CommandNode<CommandSourceStack> n) -> n instanceof com.mojang.brigadier.tree.ArgumentCommandNode)
                    .thenComparing(CommandNode::getName)).map(CommandNode::getName).toList();
                if (!order.equals(sorted))
                    out.write(branch.path() + "\t" + String.join(" ",order) + "\n");
                for (var child : children) {
                    if (!child.getChildren().isEmpty()) {
                        String path = (branch.path() + " " + child.getName()).trim();
                        queue.add(new Branch(path,child));
                    }
                }
            }
        }
    }

    public static void main(String[] args) {
        try {
            runOracle(args);
        } catch (Throwable failure) {
            // The GameTest server has worker threads: propagate failures rather
            // than leaving the process alive while its main thread has exited.
            failure.printStackTrace(System.err);
            System.exit(1);
        }
        System.exit(0);
    }

    private static boolean isScenario(String line) {
        return !line.isEmpty() && !line.startsWith("id\t") && !line.startsWith("#");
    }

    private static void runOracle(String[] args) throws Exception {
        // VersionCommand renders java.util.Date in the JVM's time zone. Match
        // the dedicated core's UTC convention independent of the test host.
        java.util.TimeZone.setDefault(java.util.TimeZone.getTimeZone("UTC"));
        SharedConstants.tryDetectVersion(); Bootstrap.bootStrap();
        try (var access = LevelStorageSource.createDefault(Path.of(args[0])).createAccess("world");
             var writer = new PrintWriter(Files.newBufferedWriter(Path.of(args[2])))) {
            out = writer;
            var test = GameTestServer.create(Thread.currentThread(), access, ServerPacksSource.createPackRepository(access), Optional.empty(), false, 1);
            srv = test;
            var init = GameTestServer.class.getDeclaredMethod("initServer"); init.setAccessible(true); init.invoke(test);
            String orderPath = System.getenv("COMPOSTER_COMMAND_ORDER_OUT");
            if (orderPath != null) recordCommandOrder(Path.of(orderPath));
            var cases = Files.readAllLines(Path.of(args[1]));
            out.println("id\trep\ttick\tkey\tvalue");
            // Release builds request the command tree only. No player or ticking chunks are needed.
            if (orderPath != null && cases.stream().noneMatch(EntityOracle::isScenario)) {
                srv.halt(false);
                return;
            }
            level = srv.overworld();
            var cookie = CommonListenerCookie.createInitial(new GameProfile(new UUID(0, 42), "Audit"), false);
            player = new ServerPlayer(srv, level, cookie.gameProfile(), cookie.clientInformation());
            var conn = new Connection(PacketFlow.SERVERBOUND);
            var channel = new EmbeddedChannel(conn);
            srv.getPlayerList().placeNewPlayer(conn, player, cookie);
            player.setGameMode(GameType.CREATIVE);
            // No join protection: the client counts as loaded (a real one says so within a few ticks), so the
            // player can be hurt at once (ServerPlayer.isInvulnerableTo).
            var loaded = net.minecraft.server.network.ServerGamePacketListenerImpl.class.getDeclaredField("clientLoadedTimeoutTimer");
            loaded.setAccessible(true);
            loaded.setInt(player.connection, 0);
            away();
            for (int cx = -2; cx <= 3; cx++) for (int cz = -2; cz <= 3; cz++) level.setChunkForced(cx, cz, true);
            // A forced ticket alone can report entity range before the chunk has
            // actually been requested from storage. Load the measured area first.
            for (int x = 0; x <= 1; x++) for (int z = 0; z <= 1; z++) level.getChunk(x, z);
            for (int i = 0; i < 4000 && !scenarioChunksReady(); i++) {
                while (level.getChunkSource().pollTask()) {}
                level.tick(() -> true);
            }
            if (!scenarioChunksReady()) {
                for (int x = 0; x <= 1; x++) for (int z = 0; z <= 1; z++) {
                    var pos = ORIGIN.offset(16*x, 0, 16*z);
                    var key = net.minecraft.world.level.ChunkPos.pack(pos);
                    System.err.printf("%s: entity=%s loaded=%s ticking=%s%n", pos,
                            level.isPositionEntityTicking(pos), level.areEntitiesLoaded(key), level.isPositionTickingWithEntitiesLoaded(key));
                }
                throw new IllegalStateException("scenario chunks never became ticking");
            }
            var only = System.getenv("COMPOSTER_ENTITY_ONLY");
            for (var line : cases) {
                if (!isScenario(line)) continue;
                var col = line.split("\t", -1);
                // id family reps size observe tolerance steps
                if (only != null && !Arrays.asList(only.split(",")).contains(col[0])) continue;
                int reps = Integer.parseInt(col[2]);
                var size = col[3].split(",");
                int w = Integer.parseInt(size[0]), h = Integer.parseInt(size[1]), d = Integer.parseInt(size[2]);
                for (int rep = 0; rep < reps; rep++) {
                    for (String rule : new String[]{"random_tick_speed 0", "advance_time false", "advance_weather false",
                            "fire_spread_radius_around_player 0", "spawn_mobs false", "spawn_monsters false", "mob_griefing false",
                            "fall_damage true", "drowning_damage true", "fire_damage true", "natural_health_regeneration true",
                            "keep_inventory false", "mob_drops true", "block_drops true"})
                        command("gamerule " + rule);
                    command("time set 6000");
                    command("weather clear");
                    command("difficulty normal");
                    for (var obj : new ArrayList<>(srv.getScoreboard().getObjectives())) srv.getScoreboard().removeObjective(obj);
                    reset(w, h, d);
                    for (int i = 0; i < 3; i++) tick();
                    while (level.getGameTime() % 20 != 0) tick();
                    reset(w, h, d);
                    if (col[4].startsWith("book:")) {
                        player.closeContainer();
                        for (int n = 1; n <= 4; n++) player.inventoryMenu.getSlot(n).set(ItemStack.EMPTY);
                        player.getInventory().clearContent();
                    }
                    int t = 0;
                    for (var step : col[6].split(";")) {
                        step = step.trim();
                        if (step.isEmpty()) continue;
                        if (step.startsWith("t*") || step.startsWith("w*")) {
                            int n = Integer.parseInt(step.substring(2));
                            for (int i = 0; i < n; i++) {
                                tick();
                                t++;
                                if (step.charAt(0) == 't') record(col[0], rep, t, w, h, d, col[4]);
                            }
                        } else if (step.equals("?")) {
                            record(col[0], rep, t, w, h, d, col[4]);
                        } else if (step.startsWith("!")) {
                            emit(col[0], rep, t, "cmd:feedback", commandFeedback(coords(step.substring(1))));
                        } else if (step.startsWith("/")) {
                            command(coords(step.substring(1)));
                        } else if (step.startsWith("spawn@")) {
                            spawn(step.substring(6));
                        } else if (step.startsWith("player@")) {
                            var p = step.substring(7).split(",");
                            var at = relD(p[0] + "," + p[1] + "," + p[2]);
                            float yaw = p.length > 3 ? Float.parseFloat(p[3]) : 0, pitch = p.length > 4 ? Float.parseFloat(p[4]) : 0;
                            if (col[6].contains("move@")) acceptTeleport();
                            player.snapTo(at[0], at[1], at[2], yaw, pitch);
                            player.setYHeadRot(yaw);
                        } else if (step.startsWith("move@")) {
                            var p = step.substring(5).split(",");
                            var at = relD(p[0] + "," + p[1] + "," + p[2]);
                            boolean grounded = switch (p[3]) {
                                case "ground" -> true;
                                case "air" -> false;
                                default -> throw new IllegalArgumentException(step);
                            };
                            player.connection.handleMovePlayer(new ServerboundMovePlayerPacket.Pos(
                                at[0], at[1], at[2], grounded, false));
                            player.connection.handleClientTickEnd(ServerboundClientTickEndPacket.INSTANCE);
                        } else if (step.startsWith("book=")) {
                            String[] params = step.substring(5).split(",");
                            var key = ResourceKey.create(Registries.RECIPE, Identifier.withDefaultNamespace(params[0]));
                            var entries = new ArrayList<RecipeDisplayEntry>();
                            srv.getRecipeManager().listDisplaysForRecipe(key, entries::add);
                            player.connection.handlePlaceRecipe(new ServerboundPlaceRecipePacket(
                                player.inventoryMenu.containerId, entries.getFirst().id(), params[1].equals("max")));
                        } else if (step.startsWith("mode=")) {
                            player.setGameMode(GameType.byName(step.substring(5)));
                        } else if (step.startsWith("hold=")) {
                            var spec = step.substring(5);
                            player.setItemInHand(InteractionHand.MAIN_HAND, spec.equals("-") ? ItemStack.EMPTY : stack(spec));
                        } else if (step.startsWith("attack=")) {
                            player.attack(target(step.substring(7), w, h, d));
                        } else if (step.startsWith("interact=")) {
                            player.interactOn(target(step.substring(9), w, h, d), InteractionHand.MAIN_HAND, Vec3.ZERO);
                        } else if (step.equals("useitem")) {
                            player.gameMode.useItem(player, level, player.getMainHandItem(), InteractionHand.MAIN_HAND);
                        } else if (step.startsWith("use@")) {
                            use(rel(step.substring(4)), Direction.UP, ItemStack.EMPTY);
                        } else if (step.startsWith("place@")) {
                            var eq = step.indexOf('=');
                            var at = step.substring(6, eq).split("\\^");
                            use(rel(at[0]), Direction.byName(at[1]), stack(step.substring(eq + 1)));
                        } else if (step.contains("#")) {
                            var hash = step.indexOf('#'); var eq = step.indexOf('=');
                            var spec = step.substring(eq + 1).split("\\*");
                            command("item replace block " + abs(rel(step.substring(0, hash))) + " container." + step.substring(hash + 1, eq)
                                + " with minecraft:" + spec[0] + " " + spec[1]);
                        } else if (step.contains("..")) {
                            var eq = step.indexOf('=');
                            var corners = step.substring(0, eq).split("\\.\\.");
                            command("fill " + abs(rel(corners[0])) + " " + abs(rel(corners[1])) + " minecraft:" + step.substring(eq + 1));
                        } else if (step.contains("=")) {
                            var eq = step.indexOf('=');
                            command("setblock " + abs(rel(step.substring(0, eq))) + " minecraft:" + step.substring(eq + 1));
                        } else {
                            throw new IllegalArgumentException("step " + step);
                        }
                    }
                    Object msg; while ((msg = channel.readOutbound()) != null) io.netty.util.ReferenceCountUtil.release(msg);
                }
            }
            out.flush();
            srv.halt(false);
        }
    }
}
