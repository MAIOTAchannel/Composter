package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import org.bukkit.Bukkit;
import org.bukkit.Color;
import org.bukkit.FireworkEffect;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.*;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;
import org.bukkit.potion.PotionType;
import org.junit.jupiter.api.Test;

/** The component-backed item metas keep their data in the components and survive clone and the core round trip. */
class ItemMetaTypesTest extends Env {
    private static <T extends ItemMeta> T meta(Material m, Class<T> c) {
        return c.cast(new ItemStack(m).getItemMeta());
    }

    @Test
    void shulkerInventoryUsesDetachedCopiesAndRejectsUnsupportedChildren() {
        var box = meta(Material.BLUE_SHULKER_BOX, McsShulkerMeta.class);
        assertFalse(box.hasBlockState());
        var state = box.getBlockState();
        assertFalse(state.isPlaced());
        assertEquals(org.bukkit.DyeColor.BLUE, state.getColor());
        assertEquals(org.bukkit.event.inventory.InventoryType.SHULKER_BOX, state.getInventory().getType());
        assertEquals(27, state.getInventory().getSize());
        assertSame(state.getSnapshotInventory(), state.getInventory());
        state.setCustomName("market");
        state.getInventory().setItem(26, new ItemStack(Material.APPLE, 5));
        assertTrue(box.getBlockState().getInventory().isEmpty());
        box.setBlockState(state);
        assertTrue(box.hasBlockState());
        state.getInventory().clear();
        var copy = box.clone().getBlockState();
        assertEquals("market", copy.getCustomName());
        assertEquals(5, copy.getInventory().getItem(26).getAmount());
        copy.getInventory().setItem(0, new ItemStack(Material.RED_SHULKER_BOX));
        assertThrows(IllegalArgumentException.class, () -> box.setBlockState(copy));
        assertThrows(IllegalArgumentException.class, () -> box.setBlockState(Material.RED_SHULKER_BOX.createBlockData().createBlockState()));
        assertThrows(IllegalArgumentException.class, () -> box.setBlockState(null));
        assertFalse(new ItemStack(Material.STONE).setItemMeta(box));
        assertEquals(5, box.getBlockState().getInventory().getItem(26).getAmount());
        var white = new ItemStack(Material.WHITE_SHULKER_BOX);
        assertTrue(white.setItemMeta(box));
        var recolored = ((McsShulkerMeta) white.getItemMeta()).getBlockState();
        assertEquals(org.bukkit.DyeColor.WHITE, recolored.getColor());
        assertEquals(5, recolored.getInventory().getItem(26).getAmount());
        box.components.put("minecraft:container", java.util.List.of(java.util.Map.of("slot", 29)));
        assertThrows(IllegalStateException.class, box::getBlockState);
        assertThrows(IllegalStateException.class, () -> box.setBlockState(state));
        assertEquals(java.util.List.of(java.util.Map.of("slot", 29)), box.components.get("minecraft:container"));
    }

    @Test
    void spawnEggComponentsCarryBoundedSnapshotsAndRejectIncompatibleUpdates() {
        var factory = Bukkit.getEntityFactory();
        var empty = meta(Material.PIG_SPAWN_EGG, SpawnEggMeta.class);
        assertNull(empty.getSpawnedEntity());
        assertThrows(UnsupportedOperationException.class, empty::getSpawnedType);
        assertThrows(UnsupportedOperationException.class, () -> empty.setSpawnedType(org.bukkit.entity.EntityType.PIG));
        var pig = factory.createEntitySnapshot("{id:'minecraft:pig',CustomName:'Pip',Health:5f,Age:-121,"
                + "AgeLocked:1b,Motion:[0.1d,0d,-0.3d],Pos:[7d,65d,8d]}");
        empty.setSpawnedEntity(pig);
        var copy = empty.clone();
        var raw = (java.util.Map<?, ?>) sent(Material.PIG_SPAWN_EGG, copy).get("minecraft:entity_data");
        assertEquals("minecraft:pig", raw.get("id"));
        assertFalse(raw.containsKey("Pos"));
        assertEquals("Pip", raw.get("CustomName"));
        assertEquals(-121, raw.get("Age"));
        assertEquals(5.0f, raw.get("Health"));
        assertEquals(java.util.List.of(0.1d, 0d, -0.3d), raw.get("Motion"));
        var wrong = factory.createEntitySnapshot("{id:'minecraft:cow'}");
        assertThrows(IllegalArgumentException.class, () -> copy.setSpawnedEntity(wrong));
        assertThrows(IllegalArgumentException.class, () -> copy.setSpawnedEntity(null));
        assertThrows(IllegalArgumentException.class, () -> copy.setSpawnedEntity(
                factory.createEntitySnapshot("{id:'minecraft:pig',Motion:[20d,0d,0d]}")));
        assertThrows(IllegalArgumentException.class, () -> copy.setSpawnedEntity(
                factory.createEntitySnapshot("{id:'minecraft:pig',NoAI:1b}")));
        assertFalse(new ItemStack(Material.COW_SPAWN_EGG).setItemMeta(copy));
        assertTrue(copy.getSpawnedEntity().getAsString().contains("CustomName:'Pip'"));
        copy.setSpawnedEntity(factory.createEntitySnapshot("{id:'minecraft:pig'}"));
        assertFalse(copy.getSpawnedEntity().getAsString().contains("CustomName"));
        assertTrue(empty.getSpawnedEntity().getAsString().contains("CustomName:'Pip'"));
    }

    @Test
    void shieldBaseColorAndPatternsAreIndependentOfBannerItems() {
        var shield = meta(Material.SHIELD, ShieldMeta.class);
        assertNull(shield.getBaseColor());
        shield.setBaseColor(org.bukkit.DyeColor.LIGHT_BLUE);
        assertEquals("light_blue", sent(Material.SHIELD, shield).get("minecraft:base_color"));
        shield.setBaseColor(null);
        assertNull(shield.getBaseColor());
        var stripe = new org.bukkit.block.banner.Pattern(org.bukkit.DyeColor.RED, org.bukkit.block.banner.PatternType.STRIPE_BOTTOM);
        shield.addPattern(stripe);
        shield.setBaseColor(org.bukkit.DyeColor.PURPLE);
        var copy = (ShieldMeta) shield.clone();
        copy.setBaseColor(null);
        assertEquals(org.bukkit.DyeColor.WHITE, copy.getBaseColor());
        assertEquals("white", sent(Material.SHIELD, copy).get("minecraft:base_color"));
        assertEquals(stripe, copy.getPattern(0));
        assertEquals(org.bukkit.DyeColor.PURPLE, shield.getBaseColor());
        assertFalse(meta(Material.WHITE_BANNER, BannerMeta.class) instanceof ShieldMeta);
    }

    @Test
    void typedBucketVariantsUseNamed26_3ComponentsAndPreserveLegacyData() {
        var axolotl = meta(Material.AXOLOTL_BUCKET, AxolotlBucketMeta.class);
        assertFalse(axolotl.hasVariant());
        assertThrows(IllegalStateException.class, axolotl::getVariant);
        assertThrows(IllegalArgumentException.class, () -> axolotl.setVariant(null));
        for (var variant : org.bukkit.entity.Axolotl.Variant.values()) {
            axolotl.setVariant(variant);
            assertEquals(variant, axolotl.clone().getVariant());
        }

        var fish = meta(Material.TROPICAL_FISH_BUCKET, ComponentMetas.FishBucket.class);
        assertFalse(fish.hasVariant());
        assertThrows(IllegalStateException.class, fish::getPattern);
        assertThrows(IllegalArgumentException.class, () -> fish.setBodyColor(null));
        assertFalse(fish.hasVariant());
        fish.setBodyColor(org.bukkit.DyeColor.RED);
        assertEquals(org.bukkit.entity.TropicalFish.Pattern.KOB, fish.getPattern());
        assertEquals(org.bukkit.DyeColor.WHITE, fish.getPatternColor());

        var legacy = java.util.Map.of("BucketVariantTag", 0x0b030501, "Health", 1.5f);
        fish.components.clear();
        fish.components.put("minecraft:bucket_entity_data", legacy);
        assertEquals(org.bukkit.DyeColor.LIGHT_BLUE, fish.getBodyColor());
        fish.setBodyColor(org.bukkit.DyeColor.ORANGE);
        assertEquals("orange", fish.components.get("minecraft:tropical_fish/base_color"));
        assertEquals("clayfish", fish.components.get("minecraft:tropical_fish/pattern"));
        assertEquals("blue", fish.components.get("minecraft:tropical_fish/pattern_color"));
        assertEquals(legacy, fish.components.get("minecraft:bucket_entity_data"));
        for (var pattern : org.bukkit.entity.TropicalFish.Pattern.values()) {
            fish.setPattern(pattern);
            assertEquals(pattern, fish.clone().getPattern());
            assertEquals(org.bukkit.DyeColor.BLUE, fish.getPatternColor());
        }
    }

    @Test
    void bundleTemplatesAreDetachedOrderedAndAtomic() {
        var apple = org.bukkit.inventory.ItemType.APPLE.createItemStack(2, m -> m.setDisplayName("pair"));
        var stack = org.bukkit.inventory.ItemType.BLUE_BUNDLE.createItemStack(m -> {
            m.setItems(java.util.List.of(apple));
            m.addItem(new ItemStack(Material.EGG, 3));
        });
        apple.setAmount(9);
        BundleMeta meta = (BundleMeta) Items.fromDto(Items.toDto(stack)).getItemMeta();
        var read = meta.getItems();
        assertTrue(meta.hasItems());
        assertEquals(java.util.List.of(Material.APPLE, Material.EGG), read.stream().map(ItemStack::getType).toList());
        assertEquals("pair", read.getFirst().getItemMeta().getDisplayName());
        assertEquals(2, read.getFirst().getAmount());
        assertThrows(UnsupportedOperationException.class, read::clear);
        read.getFirst().setAmount(1);
        assertEquals(2, meta.getItems().getFirst().getAmount());
        assertThrows(IllegalArgumentException.class, () -> meta.addItem(new ItemStack(Material.STONE, 51)));
        assertThrows(IllegalArgumentException.class, () -> meta.setItems(java.util.List.of(apple, new ItemStack(Material.AIR))));
        assertThrows(IllegalArgumentException.class, () -> meta.addItem(new ItemStack(Material.BUNDLE)));
        assertEquals(2, meta.getItems().size());
        meta.addItem(new ItemStack(Material.STONE, 50));
        var copy = (BundleMeta) meta.clone();
        copy.setItems(null);
        assertFalse(copy.hasItems());
        assertEquals(3, meta.getItems().size());
    }

    @Test
    void addingItemsPreservesExistingRawTemplatesOrRejectsTheEdit() {
        var meta = meta(Material.BUNDLE, McsBundleMeta.class);
        var original = java.util.Map.of("id", "minecraft:apple");
        meta.components.put(McsBundleMeta.CONTENTS, java.util.List.of(original));
        assertEquals(1, meta.getItems().getFirst().getAmount());
        meta.addItem(new ItemStack(Material.EGG));
        assertEquals(original, ((java.util.List<?>) meta.components.get(McsBundleMeta.CONTENTS)).getFirst());
        var foreign = java.util.List.of(java.util.Map.of("id", "minecraft:apple", "future", "tag"));
        meta.components.put(McsBundleMeta.CONTENTS, foreign);
        assertThrows(IllegalStateException.class, meta::getItems);
        assertThrows(IllegalStateException.class, () -> meta.setItems(null));
        assertThrows(IllegalStateException.class, () -> meta.addItem(new ItemStack(Material.EGG)));
        assertEquals(foreign, meta.components.get(McsBundleMeta.CONTENTS));
    }

    @Test
    void nonPlayerSkullSoundAndWolfArmorDyeUseTheirTypedComponents() {
        NamespacedKey sound = NamespacedKey.minecraft("block.note_block.bell");
        for (var m : java.util.List.of(Material.SKELETON_SKULL, Material.WITHER_SKELETON_SKULL,
                Material.ZOMBIE_HEAD, Material.CREEPER_HEAD, Material.DRAGON_HEAD, Material.PIGLIN_HEAD)) {
            assertSame(SkullMeta.class, m.asItemType().getItemMetaClass());
            var stack = m.asItemType().typed(SkullMeta.class).createItemStack(meta -> meta.setNoteBlockSound(sound));
            SkullMeta read = (SkullMeta) Items.fromDto(Items.toDto(stack)).getItemMeta();
            assertEquals(sound, read.getNoteBlockSound());
            assertFalse(read.hasOwner());
            read.setNoteBlockSound(null);
            assertNull(read.getNoteBlockSound());
            assertEquals(sound, ((SkullMeta) stack.getItemMeta()).getNoteBlockSound());
        }
        var armor = org.bukkit.inventory.ItemType.WOLF_ARMOR.createItemStack(meta -> meta.setColor(Color.AQUA));
        var dye = (ColorableArmorMeta) Items.fromDto(Items.toDto(armor)).getItemMeta();
        assertEquals(Color.AQUA, dye.getColor());
        dye.setColor(null);
        assertEquals(Bukkit.getItemFactory().getDefaultLeatherColor(), dye.getColor());
        assertEquals(Color.AQUA, ((ColorableArmorMeta) armor.getItemMeta()).getColor());
    }

    @Test
    void fireworkMeta() {
        FireworkMeta m = meta(Material.FIREWORK_ROCKET, FireworkMeta.class);
        m.setPower(2);
        m.addEffect(FireworkEffect.builder().with(FireworkEffect.Type.STAR).withColor(Color.RED).withFade(Color.BLUE).trail(true).build());
        FireworkMeta c = m.clone();
        assertEquals(2, c.getPower());
        assertEquals(1, c.getEffectsSize());
        assertEquals(FireworkEffect.Type.STAR, c.getEffects().get(0).getType());
        assertEquals(Color.RED, c.getEffects().get(0).getColors().get(0));
        assertTrue(c.getEffects().get(0).hasTrail());
        c.clearEffects();
        assertFalse(c.hasEffects());
        assertEquals(m, m.clone());
        assertNotEquals(m, c);
        ItemStack s = new ItemStack(Material.FIREWORK_ROCKET);
        s.setItemMeta(m);
        assertEquals(2, ((FireworkMeta) s.getItemMeta()).getPower());
    }

    @Test
    void fireworkEffectMeta() {
        FireworkEffectMeta m = meta(Material.FIREWORK_STAR, FireworkEffectMeta.class);
        assertFalse(m.hasEffect());
        m.setEffect(FireworkEffect.builder().withColor(Color.GREEN).flicker(true).build());
        assertTrue(m.clone().hasEffect());
        assertTrue(m.getEffect().hasFlicker());
    }

    @Test
    void potionMeta() {
        PotionMeta m = meta(Material.POTION, PotionMeta.class);
        m.setBasePotionType(PotionType.HEALING);
        assertEquals(PotionType.HEALING, m.getBasePotionType());
        assertTrue(m.addCustomEffect(new PotionEffect(PotionEffectType.SPEED, 200, 1), true));
        assertTrue(m.hasCustomEffect(PotionEffectType.SPEED));
        assertFalse(m.addCustomEffect(new PotionEffect(PotionEffectType.SPEED, 200, 1), true));
        m.setColor(Color.AQUA);
        PotionMeta c = m.clone();
        assertEquals(Color.AQUA, c.getColor());
        assertEquals(200, c.getCustomEffects().get(0).getDuration());
        assertTrue(c.removeCustomEffect(PotionEffectType.SPEED));
        assertFalse(c.hasCustomEffects());
        assertTrue(m.hasCustomEffects());
    }

    @Test
    void storedEnchantsAndRepairCostSurviveTheCoreDto() {
        ItemStack stack = new ItemStack(Material.ENCHANTED_BOOK);
        EnchantmentStorageMeta book = (EnchantmentStorageMeta) stack.getItemMeta();
        Enchantment fortune = Enchantment.FORTUNE;
        assertFalse(book.hasStoredEnchants());
        assertFalse(book.addStoredEnchant(fortune, 4, false));
        assertTrue(book.addStoredEnchant(fortune, 3, false));
        assertFalse(book.addStoredEnchant(fortune, 3, false));
        assertTrue(book.hasStoredEnchant(fortune));
        assertFalse(book.hasEnchant(fortune));
        assertTrue(book.hasConflictingStoredEnchant(Enchantment.SILK_TOUCH));
        assertFalse(book.hasConflictingStoredEnchant(Enchantment.MENDING));
        assertTrue(Enchantment.MENDING.isTreasure());
        assertTrue(Enchantment.SILK_TOUCH.canEnchantItem(new ItemStack(Material.DIAMOND_PICKAXE)));
        assertFalse(Enchantment.SILK_TOUCH.canEnchantItem(new ItemStack(Material.APPLE)));
        assertThrows(UnsupportedOperationException.class, () -> book.getStoredEnchants().clear());
        ((Repairable) book).setRepairCost(7);
        stack.setItemMeta(book);
        EnchantmentStorageMeta copy = (EnchantmentStorageMeta) Items.fromDto(Items.toDto(stack)).getItemMeta();
        assertEquals(7, ((Repairable) copy).getRepairCost());
        assertEquals(3, copy.getStoredEnchantLevel(fortune));
        assertTrue(copy.removeStoredEnchant(fortune));
        assertFalse(copy.hasStoredEnchants());
        assertTrue(book.hasStoredEnchants());
        ((Repairable) copy).setRepairCost(0);
        assertFalse(((Repairable) copy).hasRepairCost());
    }

    @Test
    void goatHornAndSuspiciousStewRetainVanillaComponents() {
        var dream = org.bukkit.Registry.INSTRUMENT.get(NamespacedKey.minecraft("dream_goat_horn"));
        assertNotNull(dream);
        ItemStack horn = new ItemStack(Material.GOAT_HORN);
        MusicInstrumentMeta instrument = (MusicInstrumentMeta) horn.getItemMeta();
        instrument.setInstrument(dream);
        horn.setItemMeta(instrument);
        MusicInstrumentMeta result = (MusicInstrumentMeta) Items.fromDto(Items.toDto(horn)).getItemMeta();
        assertEquals(dream, result.getInstrument());
        result.setInstrument(null);
        assertNull(result.getInstrument());
        assertEquals(dream, instrument.clone().getInstrument());

        ItemStack item = new ItemStack(Material.SUSPICIOUS_STEW);
        SuspiciousStewMeta stew = (SuspiciousStewMeta) item.getItemMeta();
        var night = new PotionEffect(PotionEffectType.NIGHT_VISION, 100, 0);
        var longer = new PotionEffect(PotionEffectType.NIGHT_VISION, 220, 0);
        assertTrue(stew.addCustomEffect(night, false));
        assertFalse(stew.addCustomEffect(longer, false));
        assertTrue(stew.addCustomEffect(longer, true));
        assertFalse(stew.addCustomEffect(longer, true));
        assertTrue(stew.addCustomEffect(new PotionEffect(PotionEffectType.SPEED, 10, 3), false));
        assertThrows(UnsupportedOperationException.class, () -> stew.getCustomEffects().clear());
        item.setItemMeta(stew);
        SuspiciousStewMeta copy = (SuspiciousStewMeta) Items.fromDto(Items.toDto(item)).getItemMeta();
        assertEquals(220, copy.getCustomEffects().getFirst().getDuration());
        assertEquals(0, copy.getCustomEffects().getLast().getAmplifier());
        assertTrue(copy.removeCustomEffect(PotionEffectType.SPEED));
        assertFalse(copy.removeCustomEffect(PotionEffectType.SPEED));
        assertTrue(copy.clearCustomEffects());
        assertFalse(copy.clearCustomEffects());
        assertEquals(2, stew.clone().getCustomEffects().size());
    }

    @Test
    void knowledgeBookKeepsOrderedRecipeKeysAndOminousBottleChecksBounds() {
        ItemStack stack = new ItemStack(Material.KNOWLEDGE_BOOK);
        KnowledgeBookMeta book = (KnowledgeBookMeta) stack.getItemMeta();
        assertFalse(book.hasRecipes());
        var keys = java.util.List.of(NamespacedKey.minecraft("stick"), NamespacedKey.minecraft("oak_planks"));
        book.addRecipe(keys.getFirst(), keys.getLast());
        stack.setItemMeta(book);
        KnowledgeBookMeta copy = (KnowledgeBookMeta) Items.fromDto(Items.toDto(stack)).getItemMeta();
        assertEquals(keys, copy.getRecipes());
        copy.setRecipes(null);
        assertFalse(copy.hasRecipes());
        assertTrue(book.hasRecipes());
        OminousBottleMeta bottle = meta(Material.OMINOUS_BOTTLE, OminousBottleMeta.class);
        assertFalse(bottle.hasAmplifier());
        assertThrows(IllegalArgumentException.class, () -> bottle.setAmplifier(5));
        bottle.setAmplifier(4);
        assertEquals(4, bottle.clone().getAmplifier());
    }

    @Test
    void compassRetainsIndependentTargetAndTrackingThroughTheCoreDto() {
        ItemStack stack = new ItemStack(Material.COMPASS);
        CompassMeta meta = (CompassMeta) stack.getItemMeta();
        assertFalse(meta.hasLodestone());
        assertFalse(meta.isLodestoneTracked());
        assertNull(meta.getLodestone());
        assertThrows(IllegalArgumentException.class, () -> meta.setLodestone(new org.bukkit.Location(null, 1, 2, 3)));
        org.bukkit.World world = Bukkit.getWorlds().getFirst();
        org.bukkit.Location target = new org.bukkit.Location(world, -0.5, 72.9, 5.25);
        meta.setLodestone(target);
        assertTrue(meta.hasLodestone());
        assertTrue(meta.isLodestoneTracked());
        target.setX(3);
        assertEquals(new org.bukkit.Location(world, -1, 72, 5), meta.getLodestone());
        meta.setLodestoneTracked(false);
        assertTrue(stack.setItemMeta(meta));
        CompassMeta loaded = (CompassMeta) Items.fromDto(Items.toDto(stack)).getItemMeta();
        assertEquals(meta, loaded);
        assertFalse(loaded.isLodestoneTracked());
        assertEquals(meta.getLodestone(), loaded.getLodestone());
        CompassMeta copy = loaded.clone();
        copy.setLodestone(null);
        assertFalse(copy.hasLodestone());
        assertTrue(loaded.hasLodestone());
        copy.setLodestoneTracked(true);
        assertTrue(copy.isLodestoneTracked());
        assertFalse(copy.hasLodestone());
    }

    @Test
    void mapZeroIsARealMapAndClearingItsViewRemovesTheId() {
        MapMeta map = meta(Material.FILLED_MAP, MapMeta.class);
        assertThrows(IllegalStateException.class, map::getMapId);
        map.setMapId(0);
        assertTrue(map.hasMapId());
        assertEquals(0, map.clone().getMapId());
        map.setScaling(true);
        assertEquals(1, ((McsItemMeta) map).components.get("minecraft:map_post_processing"));
        map.setScaling(false);
        assertFalse(map.isScaling());
        map.setMapView(null);
        assertFalse(map.hasMapId());
    }

    @Test
    void leatherAndMapAndSkull() {
        LeatherArmorMeta l = meta(Material.LEATHER_HELMET, LeatherArmorMeta.class);
        assertEquals(Color.fromRGB(0xA06540), l.getColor());
        l.setColor(Color.ORANGE);
        assertEquals(Color.ORANGE, l.clone().getColor());
        MapMeta mm = meta(Material.FILLED_MAP, MapMeta.class);
        mm.setMapId(7);
        mm.setScaling(true);
        mm.setColor(Color.WHITE);
        mm.setLocationName("Spawn");
        assertEquals(7, mm.clone().getMapId());
        assertTrue(mm.clone().isScaling());
        assertEquals("Spawn", mm.getLocationName());
        SkullMeta sk = meta(Material.PLAYER_HEAD, SkullMeta.class);
        assertTrue(sk.setOwner("Steve"));
        assertEquals("Steve", sk.clone().getOwner());
        assertFalse(sk.setOwner("a-name-that-is-much-too-long"));
    }

    @Test
    void plainMetaIsConvertedForTheMaterial() {
        ItemMeta plain = new McsItemMeta();
        plain.setDisplayName("x");
        ItemStack s = new ItemStack(Material.POTION);
        s.setItemMeta(plain);
        assertInstanceOf(PotionMeta.class, s.getItemMeta());
        assertEquals("x", s.getItemMeta().getDisplayName());
    }

    /** The components the core would be sent for a stack carrying {@code meta}. */
    private static java.util.Map<String, Object> sent(Material m, ItemMeta meta) {
        ItemStack s = new ItemStack(m);
        s.setItemMeta(meta);
        String hex = Items.toDto(s).components();
        assertNotNull(hex, "the meta travels to the core as components");
        return Nbt.read(Nbt.fromHex(hex));
    }

    @Test
    void bannerMetaKeepsItsPatternsInTheComponentTheCoreReceives() {
        BannerMeta m = meta(Material.WHITE_BANNER, BannerMeta.class);
        assertEquals(0, m.numberOfPatterns());
        var stripe = new org.bukkit.block.banner.Pattern(org.bukkit.DyeColor.RED, org.bukkit.block.banner.PatternType.STRIPE_BOTTOM);
        var creeper = new org.bukkit.block.banner.Pattern(org.bukkit.DyeColor.BLACK, org.bukkit.block.banner.PatternType.CREEPER);
        m.addPattern(stripe);
        m.addPattern(creeper);
        assertEquals(2, ((BannerMeta) m.clone()).numberOfPatterns());
        assertEquals(stripe, m.getPattern(0));
        var component = (java.util.List<?>) sent(Material.WHITE_BANNER, m).get("minecraft:banner_patterns");
        assertEquals(2, component.size());
        assertEquals(java.util.Map.of("pattern", "minecraft:stripe_bottom", "color", "red"), component.get(0));
        // Back from the core's stack.
        ItemStack s = new ItemStack(Material.WHITE_BANNER);
        s.setItemMeta(m);
        BannerMeta back = (BannerMeta) Items.fromDto(Items.toDto(s)).getItemMeta();
        assertEquals(java.util.List.of(stripe, creeper), back.getPatterns());
        m.setPattern(0, creeper);
        assertEquals(creeper, m.removePattern(0));
        assertEquals(java.util.List.of(creeper), m.getPatterns());
        m.setPatterns(java.util.List.of());
        assertNull(sent0(Material.WHITE_BANNER, m), "no patterns, no component");
        assertThrows(IndexOutOfBoundsException.class, () -> m.getPattern(0));
    }

    private static String sent0(Material m, ItemMeta meta) {
        ItemStack s = new ItemStack(m);
        s.setItemMeta(meta);
        return Items.toDto(s).components();
    }

    @Test
    void armorMetaKeepsTheTrimInTheComponentTheCoreReceives() {
        for (Material type : new Material[] {Material.IRON_CHESTPLATE, Material.LEATHER_BOOTS, Material.TURTLE_HELMET}) {
            ArmorMeta m = meta(type, ArmorMeta.class);
            assertFalse(m.hasTrim());
            assertNull(m.getTrim());
            var trim = new org.bukkit.inventory.meta.trim.ArmorTrim(org.bukkit.inventory.meta.trim.TrimMaterial.QUARTZ,
                    org.bukkit.inventory.meta.trim.TrimPattern.COAST);
            m.setTrim(trim);
            assertTrue(((ArmorMeta) m.clone()).hasTrim());
            assertEquals(trim, m.getTrim());
            assertEquals(java.util.Map.of("material", "minecraft:quartz", "pattern", "minecraft:coast"), sent(type, m).get("minecraft:trim"));
            ItemStack s = new ItemStack(type);
            s.setItemMeta(m);
            assertEquals(trim, ((ArmorMeta) Items.fromDto(Items.toDto(s)).getItemMeta()).getTrim());
            m.setTrim(null);
            assertFalse(m.hasTrim());
        }
    }

    @Test
    void skullMetaCarriesTheTexturesOfItsProfile() throws Exception {
        SkullMeta m = meta(Material.PLAYER_HEAD, SkullMeta.class);
        var profile = Bukkit.createPlayerProfile(java.util.UUID.fromString("00000000-0000-0000-0000-000000000042"), "Steve");
        var textures = profile.getTextures();
        textures.setSkin(new java.net.URI("https://textures.minecraft.net/texture/abc").toURL(), org.bukkit.profile.PlayerTextures.SkinModel.SLIM);
        textures.setCape(new java.net.URI("https://textures.minecraft.net/texture/cape1").toURL());
        profile.setTextures(textures);
        m.setOwnerProfile(profile);
        var component = (java.util.Map<?, ?>) sent(Material.PLAYER_HEAD, m).get("minecraft:profile");
        var property = (java.util.Map<?, ?>) ((java.util.List<?>) component.get("properties")).get(0);
        assertEquals("textures", property.get("name"));
        String json = new String(java.util.Base64.getDecoder().decode((String) property.get("value")));
        assertTrue(json.contains("https://textures.minecraft.net/texture/abc") && json.contains("slim") && json.contains("cape1"), json);
        ItemStack s = new ItemStack(Material.PLAYER_HEAD);
        s.setItemMeta(m);
        var back = ((SkullMeta) Items.fromDto(Items.toDto(s)).getItemMeta()).getOwnerProfile();
        assertEquals("Steve", back.getName());
        assertEquals("https://textures.minecraft.net/texture/abc", back.getTextures().getSkin().toString());
        assertEquals(org.bukkit.profile.PlayerTextures.SkinModel.SLIM, back.getTextures().getSkinModel());
        assertEquals("https://textures.minecraft.net/texture/cape1", back.getTextures().getCape().toString());
        // A profile without textures adds no property.
        m.setOwnerProfile(Bukkit.createPlayerProfile("Alex"));
        assertFalse(((java.util.Map<?, ?>) sent(Material.PLAYER_HEAD, m).get("minecraft:profile")).containsKey("properties"));
    }
}
