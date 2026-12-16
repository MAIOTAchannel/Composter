package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.Sound;
import org.bukkit.damage.DamageType;
import org.bukkit.entity.EntityType;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.ItemMeta;
import org.bukkit.inventory.meta.components.BlocksAttacksComponent;
import org.bukkit.inventory.meta.components.EquippableComponent;
import org.bukkit.inventory.meta.components.FoodComponent;
import org.bukkit.inventory.meta.components.KineticWeaponComponent;
import org.bukkit.inventory.meta.components.SwingAnimationComponent;
import org.bukkit.inventory.meta.components.ToolComponent;
import org.bukkit.inventory.meta.components.UseCooldownComponent;
import org.bukkit.inventory.meta.components.consumable.ConsumableComponent;
import org.bukkit.inventory.meta.components.consumable.effects.ConsumableApplyEffects;
import org.bukkit.inventory.meta.components.consumable.effects.ConsumableEffect;
import org.bukkit.inventory.meta.tags.ItemTagType;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;
import org.junit.jupiter.api.Test;

/** The NBT-backed item components of {@code ItemMeta}: set/get round trips, the vanilla NBT form and the core trip. */
@SuppressWarnings("deprecation")
class ItemComponentsTest extends Env {
    private static NamespacedKey key(String name) {
        return new NamespacedKey("test", name);
    }

    private static ItemStack roundTrip(ItemStack in) {
        Dto.Stack dto = Items.toDto(in);
        Codec.Packed p = Codec.encodeStack(dto);
        return Items.fromDto(Codec.decodeStack(p.ints(), p.strs()));
    }

    private static ItemMeta meta() {
        return new ItemStack(Material.STONE).getItemMeta();
    }

    /** The meta through the core: stored on a stack, packed and unpacked. */
    private static ItemMeta viaCore(ItemMeta m) {
        ItemStack s = new ItemStack(Material.STONE);
        s.setItemMeta(m);
        return roundTrip(s).getItemMeta();
    }

    /** The raw NBT of one stored component, as the core would receive it. */
    private static Object raw(ItemMeta m, String component) {
        String hex = ((McsItemMeta) m).componentsHex();
        assertNotNull(hex, "no components stored");
        return Nbt.read(Nbt.fromHex(hex)).get(component);
    }

    private static Map<String, Object> nbt(Object... kv) {
        Map<String, Object> out = new LinkedHashMap<>();
        for (int i = 0; i < kv.length; i += 2) out.put((String) kv[i], kv[i + 1]);
        return out;
    }

    private static void assertNbt(Object expected, Object actual) {
        assertTrue(Nbt.same(expected, actual), "expected " + ItemComponents.snbt(expected) + " but was " + (actual == null ? "null" : ItemComponents.snbt(actual)));
    }

    private static Sound sound(String key) {
        return Registry.SOUNDS.get(NamespacedKey.fromString(key));
    }

    @Test
    void food() {
        ItemMeta m = meta();
        assertFalse(m.hasFood());
        FoodComponent f = m.getFood();
        assertEquals(0, f.getNutrition());
        f.setNutrition(4);
        f.setSaturation(2.4f);
        f.setCanAlwaysEat(true);
        assertFalse(m.hasFood(), "a component applies only through setFood");
        m.setFood(f);
        assertTrue(m.hasFood());
        assertNbt(nbt("nutrition", 4, "saturation", 2.4f, "can_always_eat", (byte) 1), raw(m, "minecraft:food"));

        ItemMeta back = viaCore(m);
        assertTrue(back.hasFood());
        assertEquals(4, back.getFood().getNutrition());
        assertEquals(2.4f, back.getFood().getSaturation());
        assertTrue(back.getFood().canAlwaysEat());

        f.setCanAlwaysEat(false); // codec default: left out
        m.setFood(f);
        assertNbt(nbt("nutrition", 4, "saturation", 2.4f), raw(m, "minecraft:food"));
        assertThrows(IllegalArgumentException.class, () -> f.setNutrition(-1));
        m.setFood(null);
        assertFalse(m.hasFood());
    }

    @Test
    void useCooldownEnchantableTradeCostAndAttackCharge() {
        ItemMeta m = meta();
        UseCooldownComponent c = m.getUseCooldown();
        c.setCooldownSeconds(2.5f);
        c.setCooldownGroup(key("grp"));
        m.setUseCooldown(c);
        assertTrue(m.hasUseCooldown());
        assertNbt(nbt("seconds", 2.5f, "cooldown_group", "test:grp"), raw(m, "minecraft:use_cooldown"));
        assertThrows(IllegalArgumentException.class, () -> c.setCooldownSeconds(0));

        assertFalse(m.hasEnchantable());
        assertThrows(IllegalStateException.class, m::getEnchantable);
        m.setEnchantable(15);
        assertTrue(m.hasEnchantable());
        assertEquals(15, m.getEnchantable());
        assertNbt(nbt("value", 15), raw(m, "minecraft:enchantable"));
        assertThrows(IllegalArgumentException.class, () -> m.setEnchantable(0));

        assertFalse(m.hasAdditionalTradeCost());
        m.setAdditionalTradeCost(3);
        assertTrue(m.hasAdditionalTradeCost());
        assertEquals(3, m.getAdditionalTradeCost());
        assertNbt(3, raw(m, "minecraft:additional_trade_cost"));

        assertFalse(m.hasMinimumAttackCharge());
        m.setMinimumAttackCharge(0.75f);
        assertTrue(m.hasMinimumAttackCharge());
        assertEquals(0.75f, m.getMinimumAttackCharge());
        assertNbt(0.75f, raw(m, "minecraft:minimum_attack_charge"));
        assertThrows(IllegalArgumentException.class, () -> m.setMinimumAttackCharge(1.5f));

        ItemMeta back = viaCore(m);
        assertEquals(2.5f, back.getUseCooldown().getCooldownSeconds());
        assertEquals(key("grp"), back.getUseCooldown().getCooldownGroup());
        assertEquals(15, back.getEnchantable());
        assertEquals(3, back.getAdditionalTradeCost());
        assertEquals(0.75f, back.getMinimumAttackCharge());

        m.setUseCooldown(null);
        m.setEnchantable(null);
        m.setAdditionalTradeCost(null);
        m.setMinimumAttackCharge(null);
        assertFalse(m.hasUseCooldown() || m.hasEnchantable() || m.hasAdditionalTradeCost() || m.hasMinimumAttackCharge());
    }

    @Test
    void breakSoundJukeboxAndDamageType() {
        ItemMeta m = meta();
        assertFalse(m.hasBreakSound());
        assertThrows(IllegalStateException.class, m::getBreakSound);
        m.setBreakSound(Sound.ENTITY_ARROW_HIT);
        assertTrue(m.hasBreakSound());
        assertEquals(Sound.ENTITY_ARROW_HIT, m.getBreakSound());
        assertNbt("minecraft:entity.arrow.hit", raw(m, "minecraft:break_sound"));

        assertFalse(m.hasJukeboxPlayable());
        var j = m.getJukeboxPlayable();
        j.setSongKey(NamespacedKey.minecraft("cat"));
        m.setJukeboxPlayable(j);
        assertTrue(m.hasJukeboxPlayable());
        assertEquals(NamespacedKey.minecraft("cat"), m.getJukeboxPlayable().getSongKey());
        assertNbt("minecraft:cat", raw(m, "minecraft:jukebox_playable"));

        assertFalse(m.hasDamageType());
        assertThrows(IllegalStateException.class, m::getDamageTypeKey);
        m.setDamageTypeKey(NamespacedKey.minecraft("magic"));
        assertTrue(m.hasDamageType());
        assertEquals(NamespacedKey.minecraft("magic"), m.getDamageTypeKey());
        assertEquals(NamespacedKey.minecraft("magic"), m.getDamageType().getKey());
        assertNbt("minecraft:magic", raw(m, "minecraft:damage_type"));
        m.setDamageType(DamageType.GENERIC);
        assertEquals(NamespacedKey.minecraft("generic"), m.getDamageTypeKey());

        ItemMeta back = viaCore(m);
        assertEquals(Sound.ENTITY_ARROW_HIT, back.getBreakSound());
        assertEquals(NamespacedKey.minecraft("cat"), back.getJukeboxPlayable().getSongKey());
        assertEquals(NamespacedKey.minecraft("generic"), back.getDamageTypeKey());

        m.setBreakSound(null);
        m.setJukeboxPlayable(null);
        m.setDamageType(null);
        assertFalse(m.hasBreakSound() || m.hasJukeboxPlayable() || m.hasDamageType());
    }

    @Test
    void damageResistant() {
        ItemMeta m = meta();
        assertFalse(m.hasDamageResistant());
        assertNull(m.getDamageResistant());
        m.setFireResistant(true);
        assertTrue(m.hasDamageResistant());
        assertTrue(m.isFireResistant());
        assertEquals(NamespacedKey.minecraft("is_fire"), m.getDamageResistant().getKey());
        assertNbt(nbt("types", "#minecraft:is_fire"), raw(m, "minecraft:damage_resistant"));

        m.setDamageResistant(List.of(DamageType.GENERIC, DamageType.MAGIC));
        assertTrue(m.hasDamageResistant());
        assertFalse(m.isFireResistant());
        assertNull(m.getDamageResistant());
        assertEquals(List.of(DamageType.GENERIC, DamageType.MAGIC), new ArrayList<>(m.getDamageResistances()));
        assertNbt(nbt("types", List.of("minecraft:generic", "minecraft:magic")), raw(m, "minecraft:damage_resistant"));
        ItemMeta back = viaCore(m);
        assertEquals(2, back.getDamageResistances().size());

        m.setDamageResistant(List.of(DamageType.GENERIC));
        assertNbt(nbt("types", "minecraft:generic"), raw(m, "minecraft:damage_resistant"));
        m.setDamageResistant((org.bukkit.Tag<DamageType>) null);
        assertFalse(m.hasDamageResistant());
    }

    @Test
    void tool() {
        ItemMeta m = meta();
        assertFalse(m.hasTool());
        ToolComponent t = m.getTool();
        assertEquals(1f, t.getDefaultMiningSpeed());
        assertEquals(1, t.getDamagePerBlock());
        assertTrue(t.canDestroyBlocksInCreative());
        assertTrue(t.getRules().isEmpty());
        t.setDefaultMiningSpeed(2f);
        t.setDamagePerBlock(3);
        t.setCanDestroyBlocksInCreative(false);
        ToolComponent.ToolRule r = t.addRule(Material.STONE, 8f, true);
        t.addRule(List.of(Material.DIRT, Material.SAND), null, false);
        assertEquals(2, t.getRules().size());
        assertEquals(List.of(Material.STONE), new ArrayList<>(r.getBlocks()));
        assertEquals(8f, r.getSpeed());
        assertTrue(r.isCorrectForDrops());
        m.setTool(t);
        assertTrue(m.hasTool());

        List<Object> rules = new ArrayList<>();
        rules.add(nbt("blocks", "minecraft:stone", "speed", 8f, "correct_for_drops", (byte) 1));
        rules.add(nbt("blocks", List.of("minecraft:dirt", "minecraft:sand"), "correct_for_drops", (byte) 0));
        assertNbt(nbt("rules", rules, "default_mining_speed", 2f, "damage_per_block", 3, "can_destroy_blocks_in_creative", (byte) 0),
                raw(m, "minecraft:tool"));

        ToolComponent back = viaCore(m).getTool();
        assertEquals(2f, back.getDefaultMiningSpeed());
        assertEquals(3, back.getDamagePerBlock());
        assertFalse(back.canDestroyBlocksInCreative());
        assertEquals(2, back.getRules().size());
        assertEquals(List.of(Material.DIRT, Material.SAND), new ArrayList<>(back.getRules().get(1).getBlocks()));
        assertNull(back.getRules().get(1).getSpeed());
        assertFalse(back.getRules().get(1).isCorrectForDrops());

        // a rule edit applies through setTool; removeRule drops it
        back.getRules().get(0).setSpeed(12f);
        assertEquals(8f, m.getTool().getRules().get(0).getSpeed(), "the stored tool is unchanged until setTool");
        assertTrue(t.removeRule(r));
        assertEquals(1, t.getRules().size());
        assertFalse(t.removeRule(r));
        assertThrows(IllegalArgumentException.class, () -> t.addRule(Material.STONE, 0f, null));
        t.setRules(back.getRules());
        assertEquals(2, t.getRules().size());

        ToolComponent tagged = meta().getTool();
        tagged.addRule(new McsTag<Material>(NamespacedKey.minecraft("mineable/pickaxe"), java.util.Set.of()), 4f, true);
        ItemMeta mt = meta();
        mt.setTool(tagged);
        Map<String, Object> rule = ItemComponents.cast(((List<?>) ((Map<?, ?>) raw(mt, "minecraft:tool")).get("rules")).get(0));
        assertEquals("#minecraft:mineable/pickaxe", rule.get("blocks"));
    }

    @Test
    void equippable() {
        ItemMeta m = meta();
        assertFalse(m.hasEquippable());
        EquippableComponent e = m.getEquippable();
        assertEquals(EquipmentSlot.HEAD, e.getSlot());
        assertEquals(Sound.ITEM_ARMOR_EQUIP_GENERIC, e.getEquipSound());
        assertTrue(e.isDispensable());
        assertTrue(e.isSwappable());
        assertTrue(e.isDamageOnHurt());
        assertFalse(e.isEquipOnInteract());
        e.setSlot(EquipmentSlot.CHEST);
        e.setModel(key("armor"));
        e.setCameraOverlay(key("overlay"));
        e.setAllowedEntities(List.of(EntityType.HORSE, EntityType.DONKEY));
        e.setSwappable(false);
        e.setEquipOnInteract(true);
        e.setCanBeSheared(true);
        e.setEquipSound(Sound.ENTITY_ARROW_HIT);
        m.setEquippable(e);
        assertTrue(m.hasEquippable());
        assertNbt(nbt("slot", "chest", "equip_sound", "minecraft:entity.arrow.hit", "asset_id", "test:armor",
                "camera_overlay", "test:overlay", "allowed_entities", List.of("minecraft:horse", "minecraft:donkey"),
                "swappable", (byte) 0, "equip_on_interact", (byte) 1, "can_be_sheared", (byte) 1), raw(m, "minecraft:equippable"));

        EquippableComponent back = viaCore(m).getEquippable();
        assertEquals(EquipmentSlot.CHEST, back.getSlot());
        assertEquals(key("armor"), back.getModel());
        assertEquals(key("overlay"), back.getCameraOverlay());
        assertEquals(List.of(EntityType.HORSE, EntityType.DONKEY), new ArrayList<>(back.getAllowedEntities()));
        assertFalse(back.isSwappable());
        assertTrue(back.isEquipOnInteract());
        assertEquals(Sound.ENTITY_ARROW_HIT, back.getEquipSound());
        assertEquals(Sound.ITEM_SHEARS_SNIP, back.getShearingSound());

        // defaults are left out again
        e.setEquipSound(Sound.ITEM_ARMOR_EQUIP_GENERIC);
        e.setAllowedEntities((java.util.Collection<EntityType>) null);
        e.setModel(null);
        e.setCameraOverlay(null);
        e.setSwappable(true);
        e.setEquipOnInteract(false);
        e.setCanBeSheared(false);
        m.setEquippable(e);
        assertNbt(nbt("slot", "chest"), raw(m, "minecraft:equippable"));
        assertNull(m.getEquippable().getAllowedEntities());

        e.setAllowedEntities(EntityType.ZOMBIE);
        m.setEquippable(e);
        assertEquals("minecraft:zombie", ((Map<?, ?>) raw(m, "minecraft:equippable")).get("allowed_entities"));
    }

    @Test
    void consumable() {
        ItemMeta m = meta();
        assertFalse(m.hasConsumable());
        ConsumableComponent c = m.getConsumable();
        assertEquals(1.6f, c.getConsumeSeconds());
        assertEquals(ConsumableComponent.Animation.EAT, c.getAnimation());
        assertEquals(Sound.ENTITY_GENERIC_EAT, c.getSound());
        assertTrue(c.hasConsumeParticles());
        assertTrue(c.getEffects().isEmpty());

        c.setConsumeSeconds(3f);
        c.setAnimation(ConsumableComponent.Animation.DRINK);
        c.setSound(Sound.ENTITY_GENERIC_DRINK);
        c.setConsumeParticles(false);
        ItemComponents.ApplyEffects apply = new ItemComponents.ApplyEffects(new LinkedHashMap<>());
        apply.addEffect(new PotionEffect(PotionEffectType.SPEED, 200, 1, false, true, true));
        apply.setProbability(0.5f);
        ConsumableEffect added = c.addEffect(apply);
        assertInstanceOf(ConsumableApplyEffects.class, added);
        ItemComponents.RemoveEffects remove = new ItemComponents.RemoveEffects(new LinkedHashMap<>());
        remove.addEffectType(PotionEffectType.POISON);
        c.addEffect(remove);
        c.addEffect(new ItemComponents.ClearEffects(new LinkedHashMap<>()));
        ItemComponents.Teleport tp = new ItemComponents.Teleport(new LinkedHashMap<>());
        tp.setDiameter(8f);
        c.addEffect(tp);
        ItemComponents.PlaySound ps = new ItemComponents.PlaySound(new LinkedHashMap<>());
        ps.setSound(Sound.ENTITY_ARROW_HIT);
        c.addEffect(ps);
        m.setConsumable(c);
        assertTrue(m.hasConsumable());

        Map<String, Object> effect = nbt("id", "minecraft:speed", "amplifier", 1, "duration", 200, "show_icon", (byte) 1);
        List<Object> effects = new ArrayList<>();
        effects.add(nbt("type", "minecraft:apply_effects", "effects", new ArrayList<Object>(List.of(effect)), "probability", 0.5f));
        effects.add(nbt("type", "minecraft:remove_effects", "effects", "minecraft:poison"));
        effects.add(nbt("type", "minecraft:clear_all_effects"));
        effects.add(nbt("type", "minecraft:teleport_randomly", "diameter", 8f));
        effects.add(nbt("type", "minecraft:play_sound", "sound", "minecraft:entity.arrow.hit"));
        assertNbt(nbt("consume_seconds", 3f, "animation", "drink", "sound", "minecraft:entity.generic.drink",
                "has_consume_particles", (byte) 0, "on_consume_effects", effects), raw(m, "minecraft:consumable"));

        ConsumableComponent back = viaCore(m).getConsumable();
        assertEquals(3f, back.getConsumeSeconds());
        assertEquals(ConsumableComponent.Animation.DRINK, back.getAnimation());
        assertEquals(Sound.ENTITY_GENERIC_DRINK, back.getSound());
        assertFalse(back.hasConsumeParticles());
        assertEquals(5, back.getEffects().size());
        ConsumableApplyEffects bApply = (ConsumableApplyEffects) back.getEffects().get(0);
        assertEquals(0.5f, bApply.getProbability());
        PotionEffect pe = bApply.getEffects().get(0);
        assertEquals(PotionEffectType.SPEED, pe.getType());
        assertEquals(200, pe.getDuration());
        assertEquals(1, pe.getAmplifier());
        assertEquals(List.of(PotionEffectType.POISON),
                ((org.bukkit.inventory.meta.components.consumable.effects.ConsumableRemoveEffect) back.getEffects().get(1)).getEffectTypes());

        back.setEffects(List.of());
        assertTrue(back.getEffects().isEmpty());
        assertNull(((Map<?, ?>) nbtOf(back)).get("on_consume_effects"));
    }

    private static Object nbtOf(Object component) {
        return ((ItemComponents.Base) component).m;
    }

    @Test
    void useRemainder() {
        ItemMeta m = meta();
        assertFalse(m.hasUseRemainder());
        assertNull(m.getUseRemainder());
        ItemStack bowl = new ItemStack(Material.BOWL, 2);
        ItemMeta bm = bowl.getItemMeta();
        bm.setDisplayName("Soup bowl");
        bowl.setItemMeta(bm);
        m.setUseRemainder(bowl);
        assertTrue(m.hasUseRemainder());
        assertNbt(nbt("id", "minecraft:bowl", "count", 2, "components", nbt("minecraft:custom_name", "Soup bowl")), raw(m, "minecraft:use_remainder"));
        ItemStack back = viaCore(m).getUseRemainder();
        assertEquals(Material.BOWL, back.getType());
        assertEquals(2, back.getAmount());
        assertEquals("Soup bowl", back.getItemMeta().getDisplayName());

        m.setUseRemainder(new ItemStack(Material.BUCKET));
        assertNbt(nbt("id", "minecraft:bucket"), raw(m, "minecraft:use_remainder"));
        assertThrows(IllegalArgumentException.class, () -> m.setUseRemainder(new ItemStack(Material.AIR)));
        m.setUseRemainder(null);
        assertFalse(m.hasUseRemainder());
    }

    @Test
    void weaponFamily() {
        ItemMeta m = meta();
        var w = m.getWeapon();
        assertEquals(1, w.getItemDamagePerAttack());
        w.setItemDamagePerAttack(2);
        w.setDisableBlockingForSeconds(5f);
        m.setWeapon(w);
        assertTrue(m.hasWeapon());
        assertNbt(nbt("item_damage_per_attack", 2, "disable_blocking_for_seconds", 5f), raw(m, "minecraft:weapon"));

        var r = m.getAttackRange();
        assertEquals(3f, r.getMaxReach());
        r.setMinReach(1f);
        r.setMaxReach(4f);
        r.setMobFactor(0.5f);
        m.setAttackRange(r);
        assertTrue(m.hasAttackRange());
        assertNbt(nbt("min_reach", 1f, "max_reach", 4f, "mob_factor", 0.5f), raw(m, "minecraft:attack_range"));
        assertThrows(IllegalArgumentException.class, () -> r.setHitboxMargin(2f));

        var sw = m.getSwingAnimation();
        assertEquals(SwingAnimationComponent.Type.WHACK, sw.getType());
        assertEquals(6, sw.getDuration());
        sw.setType(SwingAnimationComponent.Type.STAB);
        sw.setDuration(10);
        m.setSwingAnimation(sw);
        assertTrue(m.hasSwingAnimation());
        assertNbt(nbt("type", "stab", "duration", 10), raw(m, "minecraft:swing_animation"));

        var ue = m.getUseEffects();
        assertFalse(ue.canSprint());
        assertEquals(0.2f, ue.getSpeedMultiplier());
        ue.setCanSprint(true);
        ue.setSpeedMultiplier(0.8f);
        m.setUseEffects(ue);
        assertTrue(m.hasUseEffects());
        assertNbt(nbt("can_sprint", (byte) 1, "speed_multiplier", 0.8f), raw(m, "minecraft:use_effects"));

        var pw = m.getPiercingWeapon();
        assertTrue(pw.isDealsKnockback());
        pw.setDealsKnockback(false);
        pw.setDismounts(true);
        pw.setSound(Sound.ENTITY_ARROW_HIT);
        m.setPiercingWeapon(pw);
        assertTrue(m.hasPiercingWeapon());
        assertNbt(nbt("deals_knockback", (byte) 0, "dismounts", (byte) 1, "sound", "minecraft:entity.arrow.hit"), raw(m, "minecraft:piercing_weapon"));

        var kw = m.getKineticWeapon();
        assertEquals(10, kw.getContactCooldownTicks());
        assertNull(kw.getDamageConditions());
        kw.setDelayTicks(4);
        kw.setDamageMultipler(2f);
        kw.setHitSound(Sound.ENTITY_ARROW_HIT);
        KineticWeaponComponent.Condition cond = new ItemComponents.KCondition(new LinkedHashMap<>());
        cond.setMaxDurationTicks(20);
        cond.setMinSpeed(1.5f);
        kw.setDamageConditions(cond);
        m.setKineticWeapon(kw);
        assertTrue(m.hasKineticWeapon());
        assertNbt(nbt("delay_ticks", 4, "damage_conditions", nbt("max_duration_ticks", 20, "min_speed", 1.5f), "damage_multiplier", 2f,
                "hit_sound", "minecraft:entity.arrow.hit"), raw(m, "minecraft:kinetic_weapon"));

        ItemMeta back = viaCore(m);
        assertEquals(2, back.getWeapon().getItemDamagePerAttack());
        assertEquals(4f, back.getAttackRange().getMaxReach());
        assertEquals(SwingAnimationComponent.Type.STAB, back.getSwingAnimation().getType());
        assertTrue(back.getUseEffects().canSprint());
        assertTrue(back.getPiercingWeapon().isDismounts());
        assertEquals(Sound.ENTITY_ARROW_HIT, back.getPiercingWeapon().getSound());
        assertEquals(20, back.getKineticWeapon().getDamageConditions().getMaxDurationTicks());
        assertEquals(1.5f, back.getKineticWeapon().getDamageConditions().getMinSpeed());
        assertNull(back.getKineticWeapon().getKnockbackConditions());

        m.setWeapon(null);
        m.setAttackRange(null);
        m.setSwingAnimation(null);
        m.setUseEffects(null);
        m.setPiercingWeapon(null);
        m.setKineticWeapon(null);
        assertFalse(m.hasWeapon() || m.hasAttackRange() || m.hasSwingAnimation() || m.hasUseEffects() || m.hasPiercingWeapon() || m.hasKineticWeapon());
    }

    @Test
    void blocksAttacks() {
        ItemMeta m = meta();
        assertFalse(m.hasBlocksAttacks());
        BlocksAttacksComponent b = m.getBlocksAttacks();
        assertEquals(0f, b.getBlockDelaySeconds());
        assertEquals(1f, b.getDisableCooldownScale());
        assertEquals(1, b.getDamageReductions().size(), "the codec default reduction");
        assertEquals(90f, b.getDamageReductions().get(0).getHorizontalBlockingAngle());
        assertEquals(1f, b.getItemDamageThreshold());
        b.setBlockDelaySeconds(0.25f);
        b.setDamageReductions(List.of());
        BlocksAttacksComponent.DamageReduction red = b.addDamageReduction(DamageType.GENERIC, 1f, 0.5f, 60f);
        assertEquals(60f, red.getHorizontalBlockingAngle());
        b.setItemDamageThreshold(2f);
        b.setItemDamageBase(3f);
        b.setBlockSound(Sound.ENTITY_ARROW_HIT);
        b.setBypassedBy(List.of(DamageType.MAGIC));
        m.setBlocksAttacks(b);
        assertTrue(m.hasBlocksAttacks());

        List<Object> reds = new ArrayList<>();
        reds.add(nbt("base", 1f, "factor", 0.5f, "horizontal_blocking_angle", 60f, "type", "minecraft:generic"));
        assertNbt(nbt("block_delay_seconds", 0.25f, "damage_reductions", reds, "item_damage", nbt("threshold", 2f, "base", 3f, "factor", 1f),
                "block_sound", "minecraft:entity.arrow.hit", "bypassed_by", "minecraft:magic"), raw(m, "minecraft:blocks_attacks"));

        BlocksAttacksComponent back = viaCore(m).getBlocksAttacks();
        assertEquals(0.25f, back.getBlockDelaySeconds());
        assertEquals(1, back.getDamageReductions().size());
        assertEquals(List.of(DamageType.GENERIC), new ArrayList<>(back.getDamageReductions().get(0).getTypes()));
        assertEquals(0.5f, back.getDamageReductions().get(0).getFactor());
        assertEquals(2f, back.getItemDamageThreshold());
        assertEquals(Sound.ENTITY_ARROW_HIT, back.getBlockSound());
        assertEquals(List.of(DamageType.MAGIC), new ArrayList<>(back.getBypassedBys()));
        assertTrue(back.removeDamageReduction(back.getDamageReductions().get(0)));
        assertTrue(back.getDamageReductions().isEmpty());
    }

    @Test
    void localizedNameAndLegacyTags() {
        ItemMeta m = meta();
        assertFalse(m.hasLocalizedName());
        assertEquals("", m.getLocalizedName());
        m.setLocalizedName("loc.name");
        assertTrue(m.hasLocalizedName());
        assertEquals("loc.name", viaCore(m).getLocalizedName());
        m.setLocalizedName(null);
        assertFalse(m.hasLocalizedName());
        assertTrue(((McsItemMeta) m).isEmpty());

        var tags = m.getCustomTagContainer();
        assertTrue(tags.isEmpty());
        tags.setCustomTag(key("n"), ItemTagType.INTEGER, 5);
        tags.setCustomTag(key("s"), ItemTagType.STRING, "x");
        assertTrue(tags.hasCustomTag(key("n"), ItemTagType.INTEGER));
        assertFalse(tags.hasCustomTag(key("n"), ItemTagType.STRING));
        assertEquals(5, tags.getCustomTag(key("n"), ItemTagType.INTEGER));
        assertEquals(5, m.getPersistentDataContainer().get(key("n"), org.bukkit.persistence.PersistentDataType.INTEGER));
        assertEquals("x", viaCore(m).getCustomTagContainer().getCustomTag(key("s"), ItemTagType.STRING));
        var nested = tags.getAdapterContext().newTagContainer();
        nested.setCustomTag(key("deep"), ItemTagType.LONG, 9L);
        tags.setCustomTag(key("c"), ItemTagType.TAG_CONTAINER, nested);
        assertEquals(9L, tags.getCustomTag(key("c"), ItemTagType.TAG_CONTAINER).getCustomTag(key("deep"), ItemTagType.LONG));
        tags.removeCustomTag(key("n"));
        assertFalse(tags.hasCustomTag(key("n"), ItemTagType.INTEGER));
    }

    @Test
    void stringForms() {
        ItemMeta m = meta();
        assertEquals("{}", m.getAsString());
        assertEquals("[]", m.getAsComponentString());
        FoodComponent f = m.getFood();
        f.setNutrition(4);
        f.setSaturation(2.5f);
        f.setCanAlwaysEat(true);
        m.setFood(f);
        m.setDisplayName("It's x");
        m.setRarity(org.bukkit.inventory.ItemRarity.EPIC);
        m.setItemModel(key("model"));
        assertEquals("[custom_name=\"It's x\",food={can_always_eat:1b,nutrition:4,saturation:2.5f},item_model=\"test:model\",rarity=\"epic\"]",
                m.getAsComponentString());
        assertEquals("{\"minecraft:custom_name\":\"It's x\",\"minecraft:food\":{can_always_eat:1b,nutrition:4,saturation:2.5f},"
                + "\"minecraft:item_model\":\"test:model\",\"minecraft:rarity\":\"epic\"}", m.getAsString());
        m.setDisplayName("say \"hi\"");
        assertEquals("'say \"hi\"'", ItemComponents.snbt(m.getDisplayName()));
        m.setDisplayName(null);
        m.setEnchantmentGlintOverride(true);
        m.setHideTooltip(true);
        assertEquals("[enchantment_glint_override=1b,food={can_always_eat:1b,nutrition:4,saturation:2.5f},item_model=\"test:model\","
                + "rarity=\"epic\",tooltip_display={hide_tooltip:1b}]", m.getAsComponentString());
    }

    @Test
    void componentsDoNotDisturbTheOtherState() {
        ItemMeta m = meta();
        m.setDisplayName("n");
        m.getPersistentDataContainer().set(key("p"), org.bukkit.persistence.PersistentDataType.INTEGER, 1);
        FoodComponent f = m.getFood();
        f.setNutrition(2);
        m.setFood(f);
        m.setMaxStackSize(16);
        ItemMeta copy = m.clone();
        assertEquals(m, copy);
        f.setNutrition(3);
        copy.setFood(f);
        assertNotEquals(m, copy);
        assertEquals(2, m.getFood().getNutrition());
        ItemMeta back = viaCore(m);
        assertEquals("n", back.getDisplayName());
        assertEquals(16, back.getMaxStackSize());
        assertEquals(1, back.getPersistentDataContainer().get(key("p"), org.bukkit.persistence.PersistentDataType.INTEGER));
        assertEquals(2, back.getFood().getNutrition());
    }
}
