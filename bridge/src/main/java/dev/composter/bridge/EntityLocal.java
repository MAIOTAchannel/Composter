package dev.composter.bridge;

import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.Map;
import java.util.Set;
import java.util.UUID;

import org.bukkit.event.entity.EntityDamageEvent;
import org.bukkit.permissions.PermissibleBase;
import org.bukkit.permissions.ServerOperator;

/**
 * The Bukkit-side state of one entity that the core does not model (custom name, glowing, scoreboard tags, the
 * plugins' persistent data ...). Kept per entity uuid by {@link McsServer#localOf} for as long as the entity exists,
 * so every {@code McsItem} view of the same entity shows the same values. Not persisted (dropped items are not).
 */
final class EntityLocal {
    String customName;
    boolean customNameVisible;
    boolean glowing;
    boolean invulnerable;
    boolean silent;
    boolean persistent = true;
    boolean visualFire;
    boolean noAi;
    // ---- player-only state the core has no notion of (kept for the run of the server) ----
    float flySpeed = 0.1f;
    float walkSpeed = 0.2f;
    boolean allowFlight;
    boolean flying;
    org.bukkit.Location compassTarget;
    final Map<String, Long> cooldowns = new LinkedHashMap<>();
    String locale = "en_us";
    boolean healthScaled;
    double healthScale = 20.0;
    boolean sleepingIgnored;
    boolean collidable = true;
    boolean canPickupItems = true;
    int playerListOrder;
    int enchantmentSeed;
    int arrowsInBody;
    int arrowCooldown;
    int expCooldown;
    long playerTimeOffset;
    boolean playerTimeRelative = true;
    boolean playerTimeFixed;
    org.bukkit.WeatherType playerWeather;
    double lastDamage;
    org.bukkit.Location lastDeath;
    final Set<UUID> hiddenPlayers = new LinkedHashSet<>();
    final Set<UUID> hiddenEntities = new LinkedHashSet<>();
    Set<String> pluginChannels = new LinkedHashSet<>();
    /** The client's main hand is the left one (client information). */
    boolean leftHanded;
    long joinTick = -1;
    boolean gravity = true;
    boolean visibleByDefault = true;
    int fireTicks;
    int freezeTicks;
    int portalCooldown;
    float fallDistance;
    EntityDamageEvent lastDamageCause;
    final Set<String> tags = new LinkedHashSet<>();
    /** The gliding, swimming and riptide flags of a mob a plugin set. */
    boolean gliding;
    boolean swimming;
    boolean riptiding;
    /** Brain memories a plugin stored (`LivingEntity.setMemory`), by memory key. */
    final Map<org.bukkit.NamespacedKey, Object> memories = new LinkedHashMap<>();
    /** The equipment a plugin gave a mob (the core's mobs carry none) and its drop chances. */
    final Map<org.bukkit.inventory.EquipmentSlot, org.bukkit.inventory.ItemStack> equipment = new java.util.EnumMap<>(org.bukkit.inventory.EquipmentSlot.class);
    final Map<org.bukkit.inventory.EquipmentSlot, Float> dropChances = new java.util.EnumMap<>(org.bukkit.inventory.EquipmentSlot.class);
    final Map<String, Object> pdc = new LinkedHashMap<>();
    /** The accessor state of the typed entity interfaces nothing in the core backs ({@link EntityBeans}). */
    final Map<String, Object> beans = new LinkedHashMap<>();
    private PermissibleBase permissions;

    void copyFrom(EntityLocal o) {
        customName = o.customName;
        synchronized (o.beans) {
            beans.clear();
            beans.putAll(o.beans);
        }
        customNameVisible = o.customNameVisible;
        glowing = o.glowing;
        invulnerable = o.invulnerable;
        silent = o.silent;
        persistent = o.persistent;
        visualFire = o.visualFire;
        visibleByDefault = o.visibleByDefault;
        fireTicks = o.fireTicks;
        freezeTicks = o.freezeTicks;
        portalCooldown = o.portalCooldown;
        fallDistance = o.fallDistance;
        tags.addAll(o.tags);
        pdc.putAll(Nbt.copyMap(o.pdc));
    }

    synchronized PermissibleBase permissions(ServerOperator holder) {
        if (permissions == null) permissions = new PermissibleBase(holder);
        return permissions;
    }
}
