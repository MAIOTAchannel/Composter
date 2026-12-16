package dev.composter.bridge;

import java.awt.Color;
import java.awt.Image;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HexFormat;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;

import org.bukkit.Bukkit;
import org.bukkit.World;
import org.bukkit.entity.Player;
import org.bukkit.map.MapCanvas;
import org.bukkit.map.MapCursor;
import org.bukkit.map.MapCursorCollection;
import org.bukkit.map.MapFont;
import org.bukkit.map.MapPalette;
import org.bukkit.map.MapRenderer;
import org.bukkit.map.MapView;

/**
 * Bukkit's maps over the core's map data: a {@link MapView} reads and writes the core's map ({@code map_get},
 * {@code map_set}); its renderers draw into a {@link MapCanvas} whose changes are pushed into the core
 * ({@code map_paint}, {@code map_icons}), which sends them to the players holding the map as map data packets (Java
 * {@code MapItemData}, Bedrock {@code ClientboundMapItemData}). The core's own terrain drawing is the renderer every
 * new view starts with; removing it makes the map the plugin's.
 *
 * <p>Differences from CraftBukkit: a renderer is run once per tick for every player holding the map in a hand (not
 * for item frames); contextual renderers draw into the view's one buffer, so two players holding the same map see
 * each other's contextual drawing.
 */
final class McsMaps {
    static final int SIZE = 128;

    private final McsServer server;
    private final Map<Integer, McsMapView> views = new ConcurrentHashMap<>();
    /** The core's own terrain drawing, standing in as the first renderer of every view. */
    final MapRenderer vanilla = new MapRenderer(false) {
        @Override
        public void render(MapView map, MapCanvas canvas, Player player) {}
    };
    /** Views whose renderers are not just {@link #vanilla}: the ones the tick has to run. */
    private final java.util.Set<Integer> custom = ConcurrentHashMap.newKeySet();

    McsMaps(McsServer server) {
        this.server = server;
    }

    McsServer server() {
        return server;
    }

    private CoreBackend core() {
        return server.core();
    }

    /** {@code Server.createMap}: a new map around the world's spawn. */
    MapView create(World world) {
        if (!(world instanceof McsWorld w)) throw new IllegalArgumentException("Unknown world");
        org.bukkit.Location spawn = w.getSpawnLocation();
        String[] r = core().call("map_create", w.dimensionKey(), Integer.toString(spawn.getBlockX()), Integer.toString(spawn.getBlockZ()), "3", "0", "0");
        if (r == null || r.length == 0) throw new IllegalStateException("The core could not create a map");
        return view(Integer.parseInt(r[0]));
    }

    /** The view of map {@code id}, or null when no such map exists. */
    MapView get(int id) {
        if (id < 0) return null;
        McsMapView v = views.get(id);
        if (v != null) return v;
        if (core().call("map_exists", Integer.toString(id)) == null) return null;
        return view(id);
    }

    private McsMapView view(int id) {
        McsMapView existing = views.get(id);
        if (existing != null) return existing;
        McsMapView created = new McsMapView(this, id);
        existing = views.putIfAbsent(id, created);
        if (existing != null) return existing;
        // The first view of a map (made by the core, loaded, or by createMap): MapInitializeEvent, as CraftBukkit
        // fires it when a map's data is created or loaded.
        Events.call(new org.bukkit.event.server.MapInitializeEvent(created));
        return created;
    }

    void customChanged(int id, boolean isCustom) {
        if (isCustom) custom.add(id);
        else custom.remove(id);
    }

    /** One tick: renders the maps plugins draw for the players holding them. */
    void tick() {
        if (custom.isEmpty()) return;
        String[] held = core().call("maps_held");
        if (held == null) return;
        for (String line : held) {
            int at = line.indexOf(';');
            if (at < 0) continue;
            int id = Integer.parseInt(line.substring(at + 1));
            if (!custom.contains(id)) continue;
            Player player = Bukkit.getPlayer(UUID.fromString(line.substring(0, at)));
            McsMapView v = views.get(id);
            if (player != null && v != null) v.render(player);
        }
    }

    /** {@code Player.sendMap}: renders the map for the player and sends all of it. */
    void send(Player player, MapView map) {
        if (!(map instanceof McsMapView v)) throw new IllegalArgumentException("Unknown map view");
        v.render(player);
        core().call("map_send", player.getUniqueId().toString(), Integer.toString(v.getId()));
    }

    // ---- the view ----

    static final class McsMapView implements MapView {
        private final McsMaps maps;
        private final int id;
        private final List<MapRenderer> renderers = new CopyOnWriteArrayList<>();
        private final McsMapCanvas canvas;
        /** What the core was last given. */
        private byte[] pushed = new byte[SIZE * SIZE];
        private String pushedCursors = "";

        McsMapView(McsMaps maps, int id) {
            this.maps = maps;
            this.id = id;
            this.canvas = new McsMapCanvas(this);
            renderers.add(maps.vanilla);
        }

        private String[] info() {
            String[] r = maps.core().call("map_get", Integer.toString(id));
            if (r == null || r.length < 8) throw new IllegalStateException("Map " + id + " no longer exists");
            return r;
        }

        private void set(String key, String value) {
            if (maps.core().call("map_set", Integer.toString(id), key, value) == null) throw new IllegalStateException("Map " + id + " no longer exists");
        }

        @Override public int getId() { return id; }

        @Override public boolean isVirtual() { return !renderers.contains(maps.vanilla); }

        @Override public Scale getScale() { return Scale.valueOf((byte) Integer.parseInt(info()[3])); }

        @Override public void setScale(Scale scale) {
            set("scale", Integer.toString(java.util.Objects.requireNonNull(scale, "scale").ordinal()));
        }

        @Override public int getCenterX() { return Integer.parseInt(info()[1]); }

        @Override public int getCenterZ() { return Integer.parseInt(info()[2]); }

        @Override public void setCenterX(int x) { set("centre_x", Integer.toString(x)); }

        @Override public void setCenterZ(int z) { set("centre_z", Integer.toString(z)); }

        @Override public World getWorld() {
            String key = info()[0];
            for (World w : Bukkit.getWorlds()) if (w instanceof McsWorld m && m.dimensionKey().equals(key)) return w;
            return null;
        }

        @Override public void setWorld(World world) {
            if (!(world instanceof McsWorld w)) throw new IllegalArgumentException("Unknown world");
            set("dimension", w.dimensionKey());
        }

        @Override public List<MapRenderer> getRenderers() { return new ArrayList<>(renderers); }

        @Override public void addRenderer(MapRenderer renderer) {
            if (renderer == null || renderers.contains(renderer)) return;
            renderers.add(renderer);
            renderer.initialize(this);
            renderersChanged();
        }

        @Override public boolean removeRenderer(MapRenderer renderer) {
            if (renderer == null || !renderers.remove(renderer)) return false;
            renderersChanged();
            return true;
        }

        private void renderersChanged() {
            boolean plugin = renderers.stream().anyMatch(r -> r != maps.vanilla);
            set("custom", renderers.contains(maps.vanilla) ? "0" : "1");
            maps.customChanged(id, plugin);
        }

        @Override public boolean isTrackingPosition() { return info()[5].equals("1"); }

        @Override public void setTrackingPosition(boolean value) { set("tracking", value ? "1" : "0"); }

        @Override public boolean isUnlimitedTracking() { return info()[6].equals("1"); }

        @Override public void setUnlimitedTracking(boolean value) { set("unlimited", value ? "1" : "0"); }

        @Override public boolean isLocked() { return info()[4].equals("1"); }

        @Override public void setLocked(boolean value) { set("locked", value ? "1" : "0"); }

        byte[] basePixels() {
            String[] r = maps.core().call("map_pixels", Integer.toString(id));
            return r == null || r.length == 0 ? new byte[SIZE * SIZE] : HexFormat.of().parseHex(r[0]);
        }

        /** Runs the renderers for {@code player} and gives the core what changed. */
        void render(Player player) {
            byte[] base = basePixels();
            canvas.begin(base);
            for (MapRenderer renderer : renderers) {
                if (renderer == maps.vanilla) continue;
                renderer.render(this, canvas, player);
            }
            push(base);
        }

        private void push(byte[] base) {
            byte[] now = canvas.pixels();
            int x0 = SIZE, y0 = SIZE, x1 = -1, y1 = -1;
            for (int y = 0; y < SIZE; y++) {
                for (int x = 0; x < SIZE; x++) {
                    int i = y * SIZE + x;
                    if (now[i] != base[i]) {
                        x0 = Math.min(x0, x);
                        y0 = Math.min(y0, y);
                        x1 = Math.max(x1, x);
                        y1 = Math.max(y1, y);
                    }
                }
            }
            if (x1 >= 0) {
                int w = x1 - x0 + 1;
                int h = y1 - y0 + 1;
                byte[] rect = new byte[w * h];
                for (int y = 0; y < h; y++) System.arraycopy(now, (y0 + y) * SIZE + x0, rect, y * w, w);
                maps.core().call("map_paint", Integer.toString(id), Integer.toString(x0), Integer.toString(y0), Integer.toString(w), Integer.toString(h), HexFormat.of().formatHex(rect));
            }
            pushed = now.clone();
            List<String> lines = new ArrayList<>();
            lines.add(Integer.toString(id));
            MapCursorCollection cursors = canvas.getCursors();
            for (int i = 0; i < cursors.size(); i++) {
                MapCursor c = cursors.getCursor(i);
                if (!c.isVisible()) continue;
                lines.add(c.getType().getKey().getKey() + ";" + c.getX() + ";" + c.getY() + ";" + (c.getDirection() & 15) + ";" + (c.getCaption() == null ? "" : c.getCaption().replace(';', ',')));
            }
            String joined = String.join("\n", lines);
            if (!joined.equals(pushedCursors)) {
                pushedCursors = joined;
                maps.core().call("map_icons", lines.toArray(String[]::new));
            }
        }
    }

    // ---- the canvas ----

    static final class McsMapCanvas implements MapCanvas {
        private final McsMapView view;
        private byte[] base = new byte[SIZE * SIZE];
        private byte[] buffer = new byte[SIZE * SIZE];
        private MapCursorCollection cursors = new MapCursorCollection();

        McsMapCanvas(McsMapView view) {
            this.view = view;
        }

        void begin(byte[] base) {
            this.base = base;
            this.buffer = base.clone();
        }

        byte[] pixels() {
            return buffer;
        }

        @Override public MapView getMapView() { return view; }

        @Override public MapCursorCollection getCursors() { return cursors; }

        @Override public void setCursors(MapCursorCollection cursors) { this.cursors = java.util.Objects.requireNonNull(cursors, "cursors"); }

        @SuppressWarnings("deprecation")
        @Override public void setPixelColor(int x, int y, Color color) {
            setPixel(x, y, color == null ? (byte) 0 : MapPalette.matchColor(color));
        }

        @SuppressWarnings("deprecation")
        @Override public Color getPixelColor(int x, int y) {
            return MapPalette.getColor(getPixel(x, y));
        }

        @SuppressWarnings("deprecation")
        @Override public Color getBasePixelColor(int x, int y) {
            return MapPalette.getColor(getBasePixel(x, y));
        }

        @Override public void setPixel(int x, int y, byte color) {
            if (x < 0 || y < 0 || x >= SIZE || y >= SIZE) return;
            buffer[y * SIZE + x] = color;
        }

        @Override public byte getPixel(int x, int y) {
            if (x < 0 || y < 0 || x >= SIZE || y >= SIZE) return 0;
            return buffer[y * SIZE + x];
        }

        @Override public byte getBasePixel(int x, int y) {
            if (x < 0 || y < 0 || x >= SIZE || y >= SIZE) return 0;
            return base[y * SIZE + x];
        }

        @SuppressWarnings("deprecation")
        @Override public void drawImage(int x, int y, Image image) {
            byte[] bytes = MapPalette.imageToBytes(image);
            int width = image.getWidth(null);
            int height = image.getHeight(null);
            for (int x2 = 0; x2 < width; ++x2) {
                for (int y2 = 0; y2 < height; ++y2) setPixel(x + x2, y + y2, bytes[y2 * width + x2]);
            }
        }

        @SuppressWarnings("deprecation")
        @Override public void drawText(int x, int y, MapFont font, String text) {
            int xStart = x;
            byte color = MapPalette.DARK_GRAY;
            if (!font.isValid(text)) throw new IllegalArgumentException("text contains invalid characters");
            for (int i = 0; i < text.length(); ++i) {
                char ch = text.charAt(i);
                if (ch == '\n') {
                    x = xStart;
                    y += font.getHeight() + 1;
                    continue;
                } else if (ch == '\u00A7') {
                    int j = text.indexOf(';', i);
                    if (j >= 0) {
                        try {
                            color = Byte.parseByte(text.substring(i + 1, j));
                            i = j;
                            continue;
                        } catch (NumberFormatException ignored) {
                            // falls through to the error below
                        }
                    }
                    throw new IllegalArgumentException("Text contains unterminated color string");
                }
                MapFont.CharacterSprite sprite = font.getChar(ch);
                for (int r = 0; r < font.getHeight(); ++r) {
                    for (int c = 0; c < sprite.getWidth(); ++c) {
                        if (sprite.get(r, c)) setPixel(x + c, y + r, color);
                    }
                }
                x += sprite.getWidth() + 1;
            }
        }
    }
}