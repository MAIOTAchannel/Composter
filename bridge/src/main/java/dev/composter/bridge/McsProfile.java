package dev.composter.bridge;

import java.util.LinkedHashMap;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.CompletableFuture;

import org.bukkit.profile.PlayerProfile;
import org.bukkit.profile.PlayerSkinPatch;
import org.bukkit.profile.PlayerTextures;

/** A player profile: uuid, (possibly unknown) name and the textures and skin patch a plugin gave it (the core's own skins are not exposed). */
final class McsProfile implements PlayerProfile {
    private final UUID uuid;
    private final String name;
    private final Textures textures = new Textures();
    private final Patch patch = new Patch();

    McsProfile(UUID uuid, String name) {
        this.uuid = uuid;
        this.name = name;
    }

    @Override public UUID getUniqueId() { return uuid; }
    @Override public String getName() { return name; }
    @Override public boolean isComplete() { return uuid != null && name != null; }
    @Override
    public PlayerProfile clone() {
        McsProfile copy = new McsProfile(uuid, name);
        copy.setTextures(textures);
        copy.setSkinPatch(patch);
        return copy;
    }

    @Override public PlayerTextures getTextures() { return textures; }

    /** The Base64 JSON of the {@code textures} property (skin, model, cape) that a head item or a client carries; null without textures. */
    String texturesProperty() {
        return texturesProperty(textures);
    }

    static String texturesProperty(PlayerTextures t) {
        if (t == null || t.isEmpty()) return null;
        StringBuilder json = new StringBuilder("{\"textures\":{");
        if (t.getSkin() != null) {
            json.append("\"SKIN\":{\"url\":\"").append(t.getSkin()).append('"');
            if (t.getSkinModel() == PlayerTextures.SkinModel.SLIM) json.append(",\"metadata\":{\"model\":\"slim\"}");
            json.append('}');
        }
        if (t.getCape() != null) {
            if (t.getSkin() != null) json.append(',');
            json.append("\"CAPE\":{\"url\":\"").append(t.getCape()).append("\"}");
        }
        json.append("}}");
        return java.util.Base64.getEncoder().encodeToString(json.toString().getBytes(java.nio.charset.StandardCharsets.UTF_8));
    }

    /** Reads the skin, model and cape out of the Base64 JSON of a {@code textures} property (anything unreadable is ignored). */
    void readTexturesProperty(String base64) {
        try {
            String json = new String(java.util.Base64.getDecoder().decode(base64), java.nio.charset.StandardCharsets.UTF_8);
            java.util.regex.Matcher skin = java.util.regex.Pattern.compile("\"SKIN\"\\s*:\\s*\\{\\s*\"url\"\\s*:\\s*\"([^\"]+)\"([^}]*)").matcher(json);
            if (skin.find()) {
                textures.skin = new java.net.URI(skin.group(1)).toURL();
                textures.model = skin.group(2).contains("slim") ? PlayerTextures.SkinModel.SLIM : PlayerTextures.SkinModel.CLASSIC;
            }
            java.util.regex.Matcher cape = java.util.regex.Pattern.compile("\"CAPE\"\\s*:\\s*\\{\\s*\"url\"\\s*:\\s*\"([^\"]+)\"").matcher(json);
            if (cape.find()) textures.cape = new java.net.URI(cape.group(1)).toURL();
        } catch (java.net.URISyntaxException | java.net.MalformedURLException | IllegalArgumentException e) {
            // an unreadable property leaves the textures as they were
        }
    }

    @Override
    public void setTextures(PlayerTextures textures) {
        if (textures == this.textures) return; // the usual getTextures() / edit / setTextures() round trip
        this.textures.clear();
        if (textures == null) return;
        this.textures.skin = textures.getSkin();
        this.textures.model = textures.getSkinModel();
        this.textures.cape = textures.getCape();
        this.textures.timestamp = textures.getTimestamp();
        this.textures.signed = textures.isSigned();
    }

    @Override public PlayerSkinPatch getSkinPatch() { return patch; }

    @Override
    public void setSkinPatch(PlayerSkinPatch patch) {
        this.patch.clear();
        if (patch == null) return;
        this.patch.texture = patch.getTexturePatch();
        this.patch.cape = patch.getCapeTexturePatch();
        this.patch.elytra = patch.getElytraTexturePatch();
        this.patch.model = patch.getModelPatch();
    }

    /** The skin, cape and model of a profile (CraftBukkit's {@code CraftPlayerTextures}, minus the signature check). */
    private static final class Textures implements PlayerTextures {
        java.net.URL skin;
        SkinModel model = SkinModel.CLASSIC;
        java.net.URL cape;
        long timestamp;
        boolean signed;

        @Override public boolean isEmpty() { return skin == null && cape == null; }

        @Override
        public void clear() {
            skin = null;
            model = SkinModel.CLASSIC;
            cape = null;
            timestamp = 0;
            signed = false;
        }

        @Override public java.net.URL getSkin() { return skin; }
        @Override public void setSkin(java.net.URL skin) { setSkin(skin, SkinModel.CLASSIC); }

        @Override
        public void setSkin(java.net.URL skin, SkinModel model) {
            this.skin = skin;
            this.model = skin == null || model == null ? SkinModel.CLASSIC : model;
            changed();
        }

        @Override public SkinModel getSkinModel() { return model; }
        @Override public java.net.URL getCape() { return cape; }

        @Override
        public void setCape(java.net.URL cape) {
            this.cape = cape;
            changed();
        }

        private void changed() {
            timestamp = System.currentTimeMillis();
            signed = false;
        }

        @Override public long getTimestamp() { return timestamp; }
        @Override public boolean isSigned() { return signed; }
    }

    /** The overrides of a profile's textures (a plain value holder, as in CraftBukkit). */
    private static final class Patch implements PlayerSkinPatch {
        org.bukkit.NamespacedKey texture;
        org.bukkit.NamespacedKey cape;
        org.bukkit.NamespacedKey elytra;
        PlayerTextures.SkinModel model;

        void clear() {
            texture = null;
            cape = null;
            elytra = null;
            model = null;
        }

        @Override public org.bukkit.NamespacedKey getTexturePatch() { return texture; }
        @Override public void setTexturePatch(org.bukkit.NamespacedKey key) { texture = key; }
        @Override public org.bukkit.NamespacedKey getCapeTexturePatch() { return cape; }
        @Override public void setCapeTexturePatch(org.bukkit.NamespacedKey key) { cape = key; }
        @Override public org.bukkit.NamespacedKey getElytraTexturePatch() { return elytra; }
        @Override public void setElytraTexturePatch(org.bukkit.NamespacedKey key) { elytra = key; }
        @Override public PlayerTextures.SkinModel getModelPatch() { return model; }
        @Override public void setModelPatch(PlayerTextures.SkinModel model) { this.model = model; }
        @Override public boolean isEmpty() { return texture == null && cape == null && elytra == null && model == null; }

        @Override
        public Map<String, Object> serialize() {
            Map<String, Object> m = new LinkedHashMap<>();
            if (texture != null) m.put("texture", texture.toString());
            if (cape != null) m.put("cape", cape.toString());
            if (elytra != null) m.put("elytra", elytra.toString());
            if (model != null) m.put("model", model.name());
            return m;
        }
    }

    @Override
    public CompletableFuture<PlayerProfile> update() {
        return CompletableFuture.completedFuture(this);
    }

    @Override
    public Map<String, Object> serialize() {
        Map<String, Object> m = new LinkedHashMap<>();
        if (uuid != null) m.put("uniqueId", uuid.toString());
        if (name != null) m.put("name", name);
        return m;
    }

    @Override
    public boolean equals(Object o) {
        return o instanceof McsProfile p && java.util.Objects.equals(p.uuid, uuid) && java.util.Objects.equals(p.name, name);
    }

    @Override
    public int hashCode() {
        return java.util.Objects.hash(uuid, name);
    }

    @Override
    public String toString() {
        return "McsProfile{" + uuid + "," + name + "}";
    }
}
