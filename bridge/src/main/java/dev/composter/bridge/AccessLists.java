package dev.composter.bridge;

import java.io.File;
import java.io.IOException;
import java.net.InetAddress;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.text.ParseException;
import java.text.SimpleDateFormat;
import java.time.Duration;
import java.time.Instant;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Date;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.logging.Level;
import java.util.logging.Logger;

import org.bukkit.BanEntry;
import org.bukkit.BanList;
import org.bukkit.ban.IpBanList;
import org.bukkit.ban.ProfileBanList;
import org.bukkit.profile.PlayerProfile;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;

/**
 * Ban list, IP ban list, whitelist and the list of players the bridge has seen, kept in the server directory in the
 * files and formats vanilla uses:
 * <ul>
 * <li>{@code banned-players.json}: {@code [{"uuid","name","created","source","expires","reason"}]}</li>
 * <li>{@code banned-ips.json}: {@code [{"ip","created","source","expires","reason"}]}</li>
 * <li>{@code whitelist.json}: {@code [{"uuid","name"}]}</li>
 * <li>{@code usercache.json}: {@code [{"name","uuid","expiresOn"}]} (players that logged in; entries last one
 *     month after the last login, like vanilla's)</li>
 * <li>{@code composter-players.json}: {@code {"<uuid>": {"first": ms, "last": ms}}} (first / last login; bridge-only)</li>
 * </ul>
 * Dates are {@code yyyy-MM-dd HH:mm:ss Z}; {@code expires} is {@code forever} or a date. Enforcement happens at
 * login ({@link #loginDenial}). The core's login carries no IP address, so IP bans are stored but cannot be enforced.
 */
final class AccessLists {
    static final String DATE_FORMAT = "yyyy-MM-dd HH:mm:ss Z";
    static final String DEFAULT_REASON = "Banned by an operator.";
    static final String DEFAULT_SOURCE = "(Unknown)";
    private static final Gson GSON = new GsonBuilder().setPrettyPrinting().disableHtmlEscaping().create();

    private final File dir;
    private final Logger logger;
    private final File bannedPlayersFile;
    private final File bannedIpsFile;
    private final File whitelistFile;
    private final File usercacheFile;
    private final File playersFile;

    final ProfileBans profileBans = new ProfileBans();
    final IpBans ipBans = new IpBans();
    private final Map<UUID, String> whitelist = new LinkedHashMap<>();
    private final Map<UUID, String> usercache = new LinkedHashMap<>();
    private final Map<UUID, long[]> seen = new LinkedHashMap<>();
    private boolean whitelistEnabled = Boolean.getBoolean("mcs.whitelist");
    private boolean whitelistEnforced;

    AccessLists(File dir, Logger logger) {
        this.dir = dir;
        this.logger = logger;
        this.bannedPlayersFile = new File(dir, "banned-players.json");
        this.bannedIpsFile = new File(dir, "banned-ips.json");
        this.whitelistFile = new File(dir, "whitelist.json");
        this.usercacheFile = new File(dir, "usercache.json");
        this.playersFile = new File(dir, "composter-players.json").exists() || !new File(dir, "mcs-players.json").exists()
                ? new File(dir, "composter-players.json") : new File(dir, "mcs-players.json");
        reload();
    }

    File dir() {
        return dir;
    }

    // ---- files ----

    private static SimpleDateFormat fmt() {
        SimpleDateFormat f = new SimpleDateFormat(DATE_FORMAT, Locale.ROOT);
        f.setLenient(false);
        return f;
    }

    static String formatDate(Date d) {
        return fmt().format(d);
    }

    static Date parseDate(String s) {
        try {
            return fmt().parse(s);
        } catch (ParseException e) {
            return new Date();
        }
    }

    private JsonElement read(File f) {
        if (!f.isFile()) return null;
        try {
            return JsonParser.parseString(Files.readString(f.toPath(), StandardCharsets.UTF_8));
        } catch (IOException | RuntimeException e) {
            logger.log(Level.WARNING, "Could not read " + f.getName() + "; treating it as empty", e);
            return null;
        }
    }

    private void write(File f, JsonElement json) {
        try {
            if (f.getParentFile() != null) Files.createDirectories(f.getParentFile().toPath());
            Files.writeString(f.toPath(), GSON.toJson(json), StandardCharsets.UTF_8);
        } catch (IOException e) {
            logger.log(Level.SEVERE, "Could not write " + f.getName(), e);
        }
    }

    /** Re-reads every file (also used by {@code reloadWhitelist}). */
    synchronized void reload() {
        profileBans.entries.clear();
        ipBans.entries.clear();
        whitelist.clear();
        usercache.clear();
        seen.clear();
        JsonElement j = read(bannedPlayersFile);
        if (j != null && j.isJsonArray()) {
            for (JsonElement e : j.getAsJsonArray()) {
                JsonObject o = e.getAsJsonObject();
                try {
                    UUID id = UUID.fromString(o.get("uuid").getAsString());
                    profileBans.entries.put(id.toString(), new Entry<PlayerProfile>(profileBans, new McsProfile(id, str(o, "name", null)), id.toString(),
                            o));
                } catch (RuntimeException ex) {
                    logger.warning("Ignoring a malformed entry in banned-players.json: " + e);
                }
            }
        }
        j = read(bannedIpsFile);
        if (j != null && j.isJsonArray()) {
            for (JsonElement e : j.getAsJsonArray()) {
                JsonObject o = e.getAsJsonObject();
                try {
                    String ip = o.get("ip").getAsString();
                    ipBans.entries.put(ip, new Entry<InetAddress>(ipBans, null, ip, o));
                } catch (RuntimeException ex) {
                    logger.warning("Ignoring a malformed entry in banned-ips.json: " + e);
                }
            }
        }
        j = read(whitelistFile);
        if (j != null && j.isJsonArray()) {
            for (JsonElement e : j.getAsJsonArray()) {
                try {
                    JsonObject o = e.getAsJsonObject();
                    whitelist.put(UUID.fromString(o.get("uuid").getAsString()), str(o, "name", ""));
                } catch (RuntimeException ex) {
                    logger.warning("Ignoring a malformed entry in whitelist.json: " + e);
                }
            }
        }
        j = read(usercacheFile);
        if (j != null && j.isJsonArray()) {
            for (JsonElement e : j.getAsJsonArray()) {
                try {
                    JsonObject o = e.getAsJsonObject();
                    usercache.put(UUID.fromString(o.get("uuid").getAsString()), o.get("name").getAsString());
                } catch (RuntimeException ex) {
                    logger.warning("Ignoring a malformed entry in usercache.json: " + e);
                }
            }
        }
        j = read(playersFile);
        if (j != null && j.isJsonObject()) {
            for (Map.Entry<String, JsonElement> e : j.getAsJsonObject().entrySet()) {
                try {
                    JsonObject o = e.getValue().getAsJsonObject();
                    seen.put(UUID.fromString(e.getKey()), new long[] {o.get("first").getAsLong(), o.get("last").getAsLong()});
                } catch (RuntimeException ex) {
                    logger.warning("Ignoring a malformed entry in composter-players.json: " + e);
                }
            }
        }
    }

    private static String str(JsonObject o, String key, String fallback) {
        JsonElement e = o.get(key);
        return e == null || e.isJsonNull() ? fallback : e.getAsString();
    }

    private synchronized void saveBans() {
        JsonArray a = new JsonArray();
        for (Entry<PlayerProfile> e : profileBans.entries.values()) a.add(e.toJson());
        write(bannedPlayersFile, a);
    }

    private synchronized void saveIpBans() {
        JsonArray a = new JsonArray();
        for (Entry<InetAddress> e : ipBans.entries.values()) a.add(e.toJson());
        write(bannedIpsFile, a);
    }

    private synchronized void saveWhitelist() {
        JsonArray a = new JsonArray();
        for (Map.Entry<UUID, String> e : whitelist.entrySet()) {
            JsonObject o = new JsonObject();
            o.addProperty("uuid", e.getKey().toString());
            o.addProperty("name", e.getValue());
            a.add(o);
        }
        write(whitelistFile, a);
    }

    private synchronized void saveUsers() {
        JsonArray a = new JsonArray();
        for (Map.Entry<UUID, String> e : usercache.entrySet()) {
            JsonObject o = new JsonObject();
            o.addProperty("name", e.getValue());
            o.addProperty("uuid", e.getKey().toString());
            o.addProperty("expiresOn", formatDate(Date.from(Instant.now().plus(Duration.ofDays(30)))));
            a.add(o);
        }
        write(usercacheFile, a);
        JsonObject s = new JsonObject();
        for (Map.Entry<UUID, long[]> e : seen.entrySet()) {
            JsonObject o = new JsonObject();
            o.addProperty("first", e.getValue()[0]);
            o.addProperty("last", e.getValue()[1]);
            s.add(e.getKey().toString(), o);
        }
        write(playersFile, s);
    }

    // ---- players seen ----

    /** Records a login (the player is about to join). */
    synchronized void remember(UUID id, String name) {
        long now = System.currentTimeMillis();
        usercache.put(id, name);
        long[] t = seen.get(id);
        seen.put(id, new long[] {t == null ? now : t[0], now});
        saveUsers();
    }

    synchronized boolean hasPlayed(UUID id) { return seen.containsKey(id); }
    synchronized long firstPlayed(UUID id) { long[] t = seen.get(id); return t == null ? 0 : t[0]; }
    synchronized long lastPlayed(UUID id) { long[] t = seen.get(id); return t == null ? 0 : t[1]; }
    synchronized String nameOf(UUID id) { return usercache.get(id); }

    synchronized UUID uuidOf(String name) {
        for (Map.Entry<UUID, String> e : usercache.entrySet()) if (e.getValue().equalsIgnoreCase(name)) return e.getKey();
        return null;
    }

    synchronized Set<UUID> knownPlayers() {
        return new LinkedHashSet<>(usercache.keySet());
    }

    // ---- whitelist ----

    boolean whitelistEnabled() { return whitelistEnabled; }
    void whitelistEnabled(boolean v) { whitelistEnabled = v; }
    boolean whitelistEnforced() { return whitelistEnforced; }
    void whitelistEnforced(boolean v) { whitelistEnforced = v; }
    synchronized boolean isWhitelisted(UUID id) { return !whitelistEnabled || whitelist.containsKey(id); }
    synchronized boolean onWhitelist(UUID id) { return whitelist.containsKey(id); }

    synchronized void setWhitelisted(UUID id, String name, boolean on) {
        if (on) whitelist.put(id, name == null ? "" : name);
        else whitelist.remove(id);
        saveWhitelist();
    }

    synchronized Map<UUID, String> whitelisted() {
        return new LinkedHashMap<>(whitelist);
    }

    // ---- bans ----

    synchronized boolean isBanned(UUID id) {
        return profileBans.isBanned(id.toString());
    }

    ProfileBanList profileBans() {
        return profileBans;
    }

    IpBanList ipBans() {
        return ipBans;
    }

    /** What the login event must start with: null to allow, otherwise the refusal text. */
    synchronized String loginDenial(UUID id, String name) {
        Entry<PlayerProfile> ban = profileBans.entries.get(id.toString());
        if (ban != null && !ban.expired()) {
            StringBuilder sb = new StringBuilder("You are banned from this server!\nReason: ").append(ban.getReason());
            if (ban.getExpiration() != null) sb.append("\nYour ban will be removed on ").append(formatDate(ban.getExpiration()));
            return sb.toString();
        }
        if (whitelistEnabled && !whitelist.containsKey(id)) return "You are not white-listed on this server!";
        return null;
    }

    /** One ban of either list. */
    final class Entry<T> implements BanEntry<T> {
        private final BanListBase<T> list;
        private final T target;
        private final String key;
        private Date created;
        private String source;
        private Date expires;
        private String reason;

        Entry(BanListBase<T> list, T target, String key, JsonObject o) {
            this.list = list;
            this.target = target;
            this.key = key;
            this.created = parseDate(str(o, "created", formatDate(new Date())));
            this.source = str(o, "source", DEFAULT_SOURCE);
            String ex = str(o, "expires", "forever");
            this.expires = ex.equalsIgnoreCase("forever") ? null : parseDate(ex);
            this.reason = str(o, "reason", DEFAULT_REASON);
        }

        Entry(BanListBase<T> list, T target, String key, String reason, Date expires, String source) {
            this.list = list;
            this.target = target;
            this.key = key;
            this.created = new Date();
            this.source = source == null ? DEFAULT_SOURCE : source;
            this.expires = expires;
            this.reason = reason == null ? DEFAULT_REASON : reason;
        }

        boolean expired() {
            return expires != null && expires.before(new Date());
        }

        JsonObject toJson() {
            JsonObject o = new JsonObject();
            if (target instanceof PlayerProfile p) {
                o.addProperty("uuid", p.getUniqueId().toString());
                o.addProperty("name", p.getName());
            } else {
                o.addProperty("ip", key);
            }
            o.addProperty("created", formatDate(created));
            o.addProperty("source", source);
            o.addProperty("expires", expires == null ? "forever" : formatDate(expires));
            o.addProperty("reason", reason);
            return o;
        }

        @Override
        public String getTarget() {
            return target instanceof PlayerProfile p && p.getName() != null ? p.getName() : key;
        }

        @Override public T getBanTarget() { return target; }
        @Override public Date getCreated() { return created; }
        @Override public void setCreated(Date d) { created = d; }
        @Override public String getSource() { return source; }
        @Override public void setSource(String s) { source = s; }
        @Override public Date getExpiration() { return expires; }
        @Override public void setExpiration(Date d) { expires = d; }
        @Override public String getReason() { return reason; }
        @Override public void setReason(String r) { reason = r; }

        @Override
        public void save() {
            list.entries.put(key, this);
            list.persist();
        }

        @Override
        public void remove() {
            list.entries.remove(key);
            list.persist();
        }
    }

    /** Shared logic of the two ban lists. */
    abstract class BanListBase<T> implements BanList<T> {
        final Map<String, Entry<T>> entries = new LinkedHashMap<>();

        abstract void persist();

        /** Maps a name / uuid / ip text to the key of the entries map. */
        abstract String keyOf(String target);

        abstract String keyOf(T target);

        abstract T targetOf(String target);

        private Entry<T> live(String key) {
            Entry<T> e = key == null ? null : entries.get(key);
            if (e != null && e.expired()) {
                entries.remove(key);
                persist();
                return null;
            }
            return e;
        }

        @Override public synchronized BanEntry<T> getBanEntry(String target) { return live(keyOf(target)); }
        @Override public synchronized BanEntry<T> getBanEntry(T target) { return live(keyOf(target)); }
        @Override public synchronized boolean isBanned(String target) { return live(keyOf(target)) != null; }
        @Override public synchronized boolean isBanned(T target) { return live(keyOf(target)) != null; }

        @Override
        public synchronized BanEntry<T> addBan(String target, String reason, Date expires, String source) {
            return addBan(targetOf(target), reason, expires, source);
        }

        @Override
        public synchronized BanEntry<T> addBan(T target, String reason, Date expires, String source) {
            String key = keyOf(target);
            if (key == null) throw new IllegalArgumentException("cannot ban " + target);
            Entry<T> e = new Entry<>(this, target, key, reason, expires, source);
            entries.put(key, e);
            persist();
            return e;
        }

        @Override
        public BanEntry<T> addBan(T target, String reason, Instant expires, String source) {
            return addBan(target, reason, expires == null ? null : Date.from(expires), source);
        }

        @Override
        public BanEntry<T> addBan(T target, String reason, Duration duration, String source) {
            return addBan(target, reason, duration == null ? null : Date.from(Instant.now().plus(duration)), source);
        }

        @Override
        @SuppressWarnings({"rawtypes", "unchecked"})
        public synchronized Set<BanEntry> getBanEntries() {
            entries.keySet().removeIf(k -> live(k) == null);
            return new LinkedHashSet<>((java.util.Collection) entries.values());
        }

        @Override
        public synchronized Set<BanEntry<T>> getEntries() {
            entries.keySet().removeIf(k -> live(k) == null);
            return new LinkedHashSet<>(entries.values());
        }

        @Override
        public synchronized void pardon(String target) {
            if (entries.remove(keyOf(target)) != null) persist();
        }

        @Override
        public synchronized void pardon(T target) {
            if (entries.remove(keyOf(target)) != null) persist();
        }
    }

    /** Bans of profiles (players); key = uuid text. */
    final class ProfileBans extends BanListBase<PlayerProfile> implements ProfileBanList {
        @Override void persist() { saveBans(); }

        @Override
        String keyOf(String target) {
            if (target == null) return null;
            try {
                return UUID.fromString(target).toString();
            } catch (IllegalArgumentException e) {
                UUID id = uuidOf(target);
                return id == null ? null : id.toString();
            }
        }

        @Override String keyOf(PlayerProfile p) { return p == null || p.getUniqueId() == null ? null : p.getUniqueId().toString(); }

        @Override
        PlayerProfile targetOf(String target) {
            try {
                return new McsProfile(UUID.fromString(target), nameOf(UUID.fromString(target)));
            } catch (IllegalArgumentException e) {
                UUID id = uuidOf(target);
                if (id == null) id = UUID.nameUUIDFromBytes(("OfflinePlayer:" + target).getBytes(StandardCharsets.UTF_8));
                return new McsProfile(id, target);
            }
        }

        @Override
        public BanEntry<PlayerProfile> addBan(PlayerProfile target, String reason, Date expires, String source) {
            return super.addBan(target, reason, expires, source);
        }
    }

    /** Bans of IP addresses; key = address text. */
    final class IpBans extends BanListBase<InetAddress> implements IpBanList {
        @Override void persist() {
            saveIpBans();
            mirrorToCore();
        }

        /** Hands the live list to the core, which refuses logins from banned addresses. */
        private void mirrorToCore() {
            if (!(org.bukkit.Bukkit.getServer() instanceof McsServer s)) return;
            List<String> args = new ArrayList<>();
            for (Entry<InetAddress> e : entries.values()) {
                if (e.expired()) continue;
                args.add(e.key);
                args.add(e.reason);
                args.add(e.source);
                args.add(e.expires == null ? "" : Long.toString(e.expires.getTime() / 1000));
            }
            s.core().call("ban_ip_sync", args.toArray(new String[0]));
        }
        @Override String keyOf(String target) { return target; }
        @Override String keyOf(InetAddress a) { return a == null ? null : a.getHostAddress(); }

        @Override
        InetAddress targetOf(String target) {
            try {
                return InetAddress.getByName(target);
            } catch (java.net.UnknownHostException e) {
                throw new IllegalArgumentException("not an IP address: " + target);
            }
        }

        @Override
        public synchronized BanEntry<InetAddress> addBan(String target, String reason, Date expires, String source) {
            // The address text is the key; no resolving needed.
            Entry<InetAddress> e = new Entry<>(this, null, target, reason, expires, source);
            entries.put(target, e);
            persist();
            return e;
        }
    }

    /** Names of the profile bans (for {@code getBannedPlayers}). */
    synchronized List<UUID> bannedIds() {
        List<UUID> out = new ArrayList<>();
        for (String k : new ArrayList<>(profileBans.entries.keySet())) {
            if (profileBans.getBanEntry(k) != null) out.add(UUID.fromString(k));
        }
        return Collections.unmodifiableList(out);
    }

    synchronized Set<String> bannedIps() {
        profileBans.getClass();
        ipBans.getBanEntries();
        return new LinkedHashSet<>(ipBans.entries.keySet());
    }
}
