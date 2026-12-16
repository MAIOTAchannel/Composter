package dev.composter.testplugin;

import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

import org.bukkit.Bukkit;
import org.bukkit.DyeColor;
import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.CompassMeta;
import org.bukkit.inventory.meta.EnchantmentStorageMeta;
import org.bukkit.inventory.meta.KnowledgeBookMeta;
import org.bukkit.inventory.meta.Repairable;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.Allay;
import org.bukkit.entity.Animals;
import org.bukkit.event.HandlerList;
import org.bukkit.event.Listener;
import org.bukkit.event.entity.CreatureSpawnEvent;
import org.bukkit.entity.Creeper;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Pig;
import org.bukkit.entity.Slime;
import org.bukkit.entity.Villager;
import org.bukkit.entity.Wolf;

/** Species state of the typed entity interfaces (ageing, taming, creeper, pig saddle, villager, slime) on the native core. */
final class SpeciesProbe {
    private static void check(List<String> fails, String what, boolean ok) {
        if (!ok) fails.add(what);
    }

    // Drop and replace an entity stack to force both JNI directions instead of cloning a Java DTO.
    private static void itemComponents(World w, List<String> fails) {
        Location pos = new Location(w, 5, -60, 5);
        var block = pos.getBlock();
        var previous = block.getBlockData();
        try {
            var stairs = org.bukkit.block.BlockType.OAK_STAIRS.createBlockData(data -> {
                data.setFacing(org.bukkit.block.BlockFace.EAST);
                data.setWaterlogged(true);
            });
            block.setBlockData(stairs, false);
            var read = (org.bukkit.block.data.type.Stairs) block.getBlockData();
            check(fails, "typed oak stairs", read.getFacing() == org.bukkit.block.BlockFace.EAST && read.isWaterlogged());
        } finally {
            block.setBlockData(previous, false);
        }
        ItemStack compass = new ItemStack(Material.COMPASS);
        CompassMeta target = (CompassMeta) compass.getItemMeta();
        target.setLodestone(pos);
        target.setLodestoneTracked(false);
        compass.setItemMeta(target);
        var drop = w.dropItem(pos, compass);
        try {
            CompassMeta actual = (CompassMeta) drop.getItemStack().getItemMeta();
            check(fails, "lodestone", !actual.isLodestoneTracked() && pos.equals(actual.getLodestone()));

            var pig = Bukkit.getEntityFactory().createEntitySnapshot(
                    "{id:'minecraft:pig',Age:-121,AgeLocked:1b,Health:5f,CustomName:'Pip',Motion:[0.1d,0d,-0.3d]}");
            drop.setItemStack(org.bukkit.inventory.ItemType.PIG_SPAWN_EGG.createItemStack(
                    meta -> meta.setSpawnedEntity(pig)));
            var breeder = Bukkit.getPlayerExact("breeder");
            if (breeder != null) {
                breeder.getInventory().setItemInMainHand(drop.getItemStack().clone());
                var portable = org.bukkit.inventory.ItemType.BLUE_SHULKER_BOX.createItemStack(meta -> {
                    var box = (org.bukkit.block.ShulkerBox) meta.getBlockState();
                    box.setCustomName("market");
                    box.getInventory().setItem(26, org.bukkit.inventory.ItemType.APPLE.createItemStack(
                            3, item -> item.setDisplayName("orchard")));
                    meta.setBlockState(box);
                });
                breeder.getInventory().setItemInOffHand(portable);
                var meta = (org.bukkit.inventory.meta.BlockStateMeta) breeder.getInventory().getItemInOffHand().getItemMeta();
                var box = (org.bukkit.block.ShulkerBox) meta.getBlockState();
                check(fails, "typed shulker", !box.isPlaced() && box.getColor() == DyeColor.BLUE
                        && box.getInventory().getItem(26).getAmount() == 3);
            }
            var egg = (org.bukkit.inventory.meta.SpawnEggMeta) drop.getItemStack().getItemMeta();
            var template = (Pig) egg.getSpawnedEntity().createEntity(w);
            check(fails, "typed spawn egg", !template.isInWorld() && template.getAge() == -121 && template.getAgeLock()
                    && template.getHealth() == 5.0 && "Pip".equals(template.getCustomName())
                    && template.getVelocity().getZ() == -0.3);

            drop.setItemStack(org.bukkit.inventory.ItemType.SHIELD.createItemStack(meta -> {
                meta.addPattern(new org.bukkit.block.banner.Pattern(DyeColor.RED, org.bukkit.block.banner.PatternType.STRIPE_BOTTOM));
                meta.setBaseColor(DyeColor.BLUE);
                meta.setBaseColor(null);
            }));
            var design = (org.bukkit.inventory.meta.ShieldMeta) drop.getItemStack().getItemMeta();
            check(fails, "shield design", design.getBaseColor() == DyeColor.WHITE && design.numberOfPatterns() == 1
                    && design.getPattern(0).getColor() == DyeColor.RED);

            drop.setItemStack(org.bukkit.inventory.ItemType.AXOLOTL_BUCKET.createItemStack(
                    meta -> meta.setVariant(org.bukkit.entity.Axolotl.Variant.CYAN)));
            check(fails, "axolotl bucket", ((org.bukkit.inventory.meta.AxolotlBucketMeta)
                    drop.getItemStack().getItemMeta()).getVariant() == org.bukkit.entity.Axolotl.Variant.CYAN);
            drop.setItemStack(org.bukkit.inventory.ItemType.TROPICAL_FISH_BUCKET.createItemStack(meta -> {
                meta.setPattern(org.bukkit.entity.TropicalFish.Pattern.CLAYFISH);
                meta.setBodyColor(DyeColor.ORANGE);
                meta.setPatternColor(DyeColor.BLUE);
            }));
            var fish = (org.bukkit.inventory.meta.TropicalFishBucketMeta) drop.getItemStack().getItemMeta();
            check(fails, "fish bucket", fish.getBodyColor() == DyeColor.ORANGE && fish.getPatternColor() == DyeColor.BLUE
                    && fish.getPattern() == org.bukkit.entity.TropicalFish.Pattern.CLAYFISH);

            drop.setItemStack(org.bukkit.inventory.ItemType.BLUE_BUNDLE.createItemStack(meta -> {
                meta.addItem(org.bukkit.inventory.ItemType.APPLE.createItemStack(2, m -> m.setDisplayName("pair")));
                meta.addItem(new ItemStack(Material.EGG, 3));
            }));
            var contents = ((org.bukkit.inventory.meta.BundleMeta) drop.getItemStack().getItemMeta()).getItems();
            check(fails, "typed bundle", contents.size() == 2 && contents.getFirst().getAmount() == 2
                    && contents.getFirst().getItemMeta().getDisplayName().equals("pair")
                    && contents.getLast().getType() == Material.EGG && contents.getLast().getAmount() == 3);

            var bell = NamespacedKey.minecraft("block.note_block.bell");
            drop.setItemStack(org.bukkit.inventory.ItemType.PIGLIN_HEAD.createItemStack(
                    meta -> meta.setNoteBlockSound(bell)));
            check(fails, "typed head sound", bell.equals(((org.bukkit.inventory.meta.SkullMeta)
                    drop.getItemStack().getItemMeta()).getNoteBlockSound()));
            drop.setItemStack(org.bukkit.inventory.ItemType.WOLF_ARMOR.createItemStack(
                    meta -> meta.setColor(org.bukkit.Color.AQUA)));
            check(fails, "typed wolf armor", org.bukkit.Color.AQUA.equals(((org.bukkit.inventory.meta.ColorableArmorMeta)
                    drop.getItemStack().getItemMeta()).getColor()));

            var potion = org.bukkit.inventory.ItemType.POTION.createItemStack(
                    meta -> meta.setBasePotionType(org.bukkit.potion.PotionType.SWIFTNESS));
            drop.setItemStack(potion);
            check(fails, "typed potion", ((org.bukkit.inventory.meta.PotionMeta)
                    drop.getItemStack().getItemMeta()).getBasePotionType() == org.bukkit.potion.PotionType.SWIFTNESS);

            ItemStack book = new ItemStack(Material.ENCHANTED_BOOK);
            EnchantmentStorageMeta stored = (EnchantmentStorageMeta) book.getItemMeta();
            stored.addStoredEnchant(Enchantment.FORTUNE, 3, false);
            ((Repairable) stored).setRepairCost(7);
            book.setItemMeta(stored);
            drop.setItemStack(book);
            EnchantmentStorageMeta read = (EnchantmentStorageMeta) drop.getItemStack().getItemMeta();
            check(fails, "enchanted book", read.getStoredEnchantLevel(Enchantment.FORTUNE) == 3
                    && read.hasConflictingStoredEnchant(Enchantment.SILK_TOUCH)
                    && ((Repairable) read).getRepairCost() == 7);

            ItemStack recipes = new ItemStack(Material.KNOWLEDGE_BOOK);
            KnowledgeBookMeta knowledge = (KnowledgeBookMeta) recipes.getItemMeta();
            knowledge.addRecipe(NamespacedKey.minecraft("stick"));
            recipes.setItemMeta(knowledge);
            drop.setItemStack(recipes);
            check(fails, "knowledge book", ((KnowledgeBookMeta) drop.getItemStack().getItemMeta())
                    .getRecipes().equals(knowledge.getRecipes()));

            ItemStack horn = new ItemStack(Material.GOAT_HORN);
            var instrument = (org.bukkit.inventory.meta.MusicInstrumentMeta) horn.getItemMeta();
            var dream = org.bukkit.Registry.INSTRUMENT.get(NamespacedKey.minecraft("dream_goat_horn"));
            instrument.setInstrument(dream);
            horn.setItemMeta(instrument);
            drop.setItemStack(horn);
            check(fails, "goat horn", dream != null && dream.equals(
                    ((org.bukkit.inventory.meta.MusicInstrumentMeta) drop.getItemStack().getItemMeta()).getInstrument()));

            ItemStack bowl = new ItemStack(Material.SUSPICIOUS_STEW);
            var stew = (org.bukkit.inventory.meta.SuspiciousStewMeta) bowl.getItemMeta();
            stew.addCustomEffect(new org.bukkit.potion.PotionEffect(org.bukkit.potion.PotionEffectType.NIGHT_VISION, 100, 0), true);
            bowl.setItemMeta(stew);
            drop.setItemStack(bowl);
            var readStew = (org.bukkit.inventory.meta.SuspiciousStewMeta) drop.getItemStack().getItemMeta();
            check(fails, "stew", readStew.hasCustomEffect(org.bukkit.potion.PotionEffectType.NIGHT_VISION)
                    && readStew.getCustomEffects().getFirst().getDuration() == 100);
        } finally {
            drop.remove();
        }
    }

    private static void allay(World world, CommandSender sender, TestPlugin plugin, List<String> fails) {
        var parent = (Allay) world.spawnEntity(new Location(world, 7.5, -59, 8.5), EntityType.ALLAY);
        parent.setRemoveWhenFarAway(false);
        check(fails, "initial allay", !parent.isDancing() && parent.canDuplicate());
        parent.setCanDuplicate(false);
        check(fails, "manual allay flag", !parent.canDuplicate() && parent.getDuplicationCooldown() == 0);
        parent.setDuplicationCooldown(0);
        check(fails, "cooldown enables", parent.canDuplicate());
        parent.resetDuplicationCooldown();
        check(fails, "reset cooldown", !parent.canDuplicate() && parent.getDuplicationCooldown() == 6000);
        var box = new Location(world, 7, -60, 9);
        var old = box.getBlock().getBlockData();
        try {
            box.getBlock().setType(Material.JUKEBOX, false);
            parent.startDancing(box);
            check(fails, "jukebox", parent.isDancing() && box.equals(parent.getJukebox()));
            try {
                parent.startDancing(new Location(world, 7, -56, 9));
                fails.add("invalid jukebox");
            } catch (IllegalArgumentException expected) {
                check(fails, "unmodified jukebox", box.equals(parent.getJukebox()));
            }
            parent.startDancing();
            check(fails, "forced dance", parent.isDancing() && parent.getJukebox() == null);
            parent.stopDancing();
            check(fails, "stopped", !parent.isDancing() && parent.getJukebox() == null);
        } finally {
            box.getBlock().setBlockData(old, false);
        }

        parent.setDuplicationCooldown(0);
        List<UUID> seen = new ArrayList<>();
        Listener listener = new Listener() {};
        Bukkit.getPluginManager().registerEvent(CreatureSpawnEvent.class, listener,
                org.bukkit.event.EventPriority.NORMAL, (self, raw) -> {
                    CreatureSpawnEvent event = (CreatureSpawnEvent) raw;
                    if (event.getSpawnReason() != CreatureSpawnEvent.SpawnReason.DUPLICATION) return;
                    Allay child = (Allay) event.getEntity();
                    seen.add(child.getUniqueId());
                    check(fails, "pre-spawn state", child.getDuplicationCooldown() == 6000 && !child.canDuplicate());
                    if (seen.size() == 1) event.setCancelled(true);
                }, plugin);
        try {
            check(fails, "cancelled duplicate", parent.duplicateAllay() == null && seen.size() == 1
                    && Bukkit.getEntity(seen.getFirst()) == null && parent.canDuplicate());
            Allay child = parent.duplicateAllay();
            check(fails, "duplicated", child != null && seen.size() == 2 && child.getUniqueId().equals(seen.getLast())
                    && !child.canDuplicate() && child.getDuplicationCooldown() == 6000
                    && !parent.canDuplicate() && parent.getDuplicationCooldown() == 6000);
        } finally {
            HandlerList.unregisterAll(listener);
        }
        parent.setDuplicationCooldown(-4294967303L);
        Allay fresh = (Allay) Bukkit.getEntity(parent.getUniqueId());
        check(fails, "live allay", fresh != null && !fresh.canDuplicate()
                && fresh.getDuplicationCooldown() == -4294967303L);
        carried(parent, 1, fails);
        sender.sendMessage("specprobe allay " + parent.getUniqueId());
    }

    private static void carried(org.bukkit.entity.Entity entity, int size, List<String> fails) {
        var inventory = ((org.bukkit.inventory.InventoryHolder) entity).getInventory();
        check(fails, "carrier shape", inventory.getSize() == size && entity.equals(inventory.getHolder()));
        inventory.setStorageContents(new ItemStack[] { new ItemStack(Material.PAPER, 3) });
        var again = ((org.bukkit.inventory.InventoryHolder) Bukkit.getEntity(entity.getUniqueId())).getInventory();
        check(fails, "carrier other handle", again.getItem(0).getAmount() == 3);
        try {
            again.setContents(new ItemStack[] { new ItemStack(Material.WHEAT, 65) });
            fails.add("carrier invalid size");
        } catch (IllegalArgumentException expected) {
            check(fails, "carrier atomic", inventory.getItem(0).getAmount() == 3);
        }
        again.clear();
        check(fails, "carrier cleared", inventory.isEmpty());
        inventory.setItem(size - 1, new ItemStack(Material.PAPER, 6));
        inventory.getItem(size - 1).setAmount(5);
        var contents = again.getContents();
        check(fails, "carrier live", contents.length == size && contents[size - 1].getType() == Material.PAPER
                && contents[size - 1].getAmount() == 5 && (size == 1 || contents[0] == null));
    }

    private static void merchant(org.bukkit.entity.AbstractVillager npc, List<String> fails) {
        carried(npc, 8, fails);
        var initial = npc.getRecipes();
        check(fails, "generated trades", !initial.isEmpty() && initial.size() == npc.getRecipeCount());
        check(fails, "idle merchant", !npc.isTrading() && npc.getTrader() == null);
        var first = new org.bukkit.inventory.MerchantRecipe(new ItemStack(Material.BOOK, 2), 4);
        first.addIngredient(new ItemStack(Material.WHEAT, 9));
        var second = new org.bukkit.inventory.MerchantRecipe(new ItemStack(Material.APPLE, 3),
                2, 11, false, 7, 0.25f, 4, -1);
        second.addIngredient(new ItemStack(Material.EMERALD, 2));
        second.addIngredient(new ItemStack(Material.PAPER, 5));
        npc.setRecipes(List.of(first, first));
        npc.setRecipe(1, second);
        var live = (org.bukkit.entity.AbstractVillager) Bukkit.getEntity(npc.getUniqueId());
        var read = live.getRecipe(1);
        check(fails, "live trades", live.getRecipeCount() == 2 && live.getRecipe(0).getIngredients().size() == 1
                && live.getRecipe(0).getResult().getType() == Material.BOOK && read.getResult().getType() == Material.APPLE
                && read.getResult().getAmount() == 3 && read.getUses() == 2 && read.getMaxUses() == 11
                && !read.hasExperienceReward() && read.getVillagerExperience() == 7 && read.getPriceMultiplier() == 0.25f
                && read.getDemand() == 4 && read.getSpecialPrice() == -1 && read.getIngredients().size() == 2
                && read.getIngredients().get(1).getType() == Material.PAPER && read.getIngredients().get(1).getAmount() == 5);
        try {
            live.setRecipe(2, second);
            fails.add("out of bounds trade");
        } catch (IndexOutOfBoundsException expected) { }
        ItemStack special = new ItemStack(Material.EMERALD);
        var meta = special.getItemMeta();
        meta.setDisplayName("Cost with a predicate");
        special.setItemMeta(meta);
        var unsupported = new org.bukkit.inventory.MerchantRecipe(new ItemStack(Material.PAPER), 1);
        unsupported.addIngredient(special);
        try {
            live.setRecipes(List.of(second, unsupported));
            fails.add("unsupported trade cost");
        } catch (IllegalArgumentException expected) {
            check(fails, "atomic trades", npc.getRecipe(0).getResult().getType() == Material.BOOK);
        }
    }

    private static void gossip(Villager villager, CommandSender sender, TestPlugin plugin, List<String> fails) {
        var target = new UUID(0, 0x5becL);
        var good = Villager.ReputationType.MAJOR_POSITIVE;
        var hurt = Villager.ReputationType.MINOR_NEGATIVE;
        var kill = Villager.ReputationType.MAJOR_NEGATIVE;
        var trade = Villager.ReputationType.TRADING;
        check(fails, "gossip default", villager.getGossipDecayTime() == 24000);
        villager.setGossipDecayTime(54321L);
        var seen = new ArrayList<org.bukkit.event.entity.VillagerReputationChangeEvent>();
        Listener listener = new Listener() {};
        Bukkit.getPluginManager().registerEvent(org.bukkit.event.entity.VillagerReputationChangeEvent.class,
                listener, org.bukkit.event.EventPriority.NORMAL, (self, raw) -> {
                    var event = (org.bukkit.event.entity.VillagerReputationChangeEvent) raw;
                    if (!villager.equals(event.getEntity()) || !target.equals(event.getTargetUUID())) return;
                    seen.add(event);
                    if (event.getReason() == Villager.ReputationEvent.VILLAGER_HURT) event.setNewValue(7);
                    if (event.getReason() == Villager.ReputationEvent.VILLAGER_KILLED) event.setCancelled(true);
                }, plugin);
        try {
            villager.setReputation(target, good, 100);
            check(fails, "reputation clamp", villager.getReputation(target, good) == 20
                    && villager.getWeightedReputation(target, good) == 100);
            villager.addReputation(target, hurt, 20, Villager.ReputationEvent.VILLAGER_HURT);
            check(fails, "edited gossip", villager.getReputation(target, hurt) == 7
                    && villager.getWeightedReputation(target, hurt) == -7 && villager.getReputation(target) == 93);
            villager.removeReputation(target, hurt, 6);
            check(fails, "discard threshold", villager.getReputation(target, hurt) == 0);
            villager.setReputation(target, kill, 80, Villager.ReputationEvent.VILLAGER_KILLED);
            check(fails, "cancelled gossip", villager.getReputation(target, kill) == 0);
            villager.setReputation(target, trade, 12);
            villager.addReputation(target, trade, Integer.MAX_VALUE);
            villager.removeReputation(target, trade, 5, Villager.ReputationEvent.TRADE);
            check(fails, "gossip notifications", seen.size() == 7
                    && seen.getFirst().getReason() == Villager.ReputationEvent.UNSPECIFIED
                    && seen.getLast().getOldValue() == 25 && seen.getLast().getNewValue() == 20);
        } finally {
            HandlerList.unregisterAll(listener);
        }
        Villager read = (Villager) Bukkit.getEntity(villager.getUniqueId());
        check(fails, "live reputation", read != null && read.getGossipDecayTime() == 54321L
                && read.getReputation(target) == 120 && read.getReputation(new UUID(1, 2)) == 0);
        sender.sendMessage("specprobe villager " + villager.getUniqueId());
    }

    @SuppressWarnings("deprecation")
    private static void cloud(Villager owner, CommandSender sender, TestPlugin plugin, List<String> fails) {
        var at = new Location(owner.getWorld(), 7.5, -59, 7.5);
        Listener listener = new Listener() {};
        var spawns = new ArrayList<UUID>();
        Bukkit.getPluginManager().registerEvent(org.bukkit.event.entity.EntitySpawnEvent.class,
                listener, org.bukkit.event.EventPriority.NORMAL, (self, raw) -> {
                    var event = (org.bukkit.event.entity.EntitySpawnEvent) raw;
                    if (!(event.getEntity() instanceof org.bukkit.entity.AreaEffectCloud cloud)) return;
                    spawns.add(cloud.getUniqueId());
                    if (spawns.size() == 1) event.setCancelled(true);
                }, plugin);
        org.bukkit.entity.AreaEffectCloud cloud;
        try {
            var cancelled = owner.getWorld().spawnEntity(at, EntityType.AREA_EFFECT_CLOUD);
            check(fails, "cancelled cloud", !cancelled.isValid() && Bukkit.getEntity(cancelled.getUniqueId()) == null);
            cloud = (org.bukkit.entity.AreaEffectCloud) owner.getWorld().spawnEntity(at, EntityType.AREA_EFFECT_CLOUD);
            check(fails, "live cloud", spawns.size() == 2 && spawns.getLast().equals(cloud.getUniqueId()));
        } finally {
            HandlerList.unregisterAll(listener);
        }
        check(fails, "cloud defaults", cloud.getDuration() == -1 && cloud.getRadius() == 3.0f
                && cloud.getWaitTime() == 20 && cloud.getReapplicationDelay() == 20);
        cloud.setWaitTime(1200);
        cloud.setDuration(500);
        cloud.setDurationOnUse(-11);
        cloud.setReapplicationDelay(37);
        cloud.setRadius(3.5f);
        cloud.setRadiusOnUse(-0.25f);
        cloud.setRadiusPerTick(0.01f);
        cloud.setBasePotionData(new org.bukkit.potion.PotionData(org.bukkit.potion.PotionType.SWIFTNESS, true, false));
        check(fails, "legacy potion data", cloud.getBasePotionType() == org.bukkit.potion.PotionType.LONG_SWIFTNESS);
        cloud.setBasePotionType(org.bukkit.potion.PotionType.POISON);
        var effect = new org.bukkit.potion.PotionEffect(org.bukkit.potion.PotionEffectType.SLOWNESS, 95, 1);
        check(fails, "cloud custom effects", cloud.addCustomEffect(effect, false)
                && cloud.hasCustomEffect(effect.getType()) && !cloud.addCustomEffect(effect, false)
                && cloud.removeCustomEffect(effect.getType()) && !cloud.hasCustomEffects());
        cloud.addCustomEffect(effect, false);
        cloud.clearCustomEffects();
        check(fails, "cleared cloud", !cloud.hasCustomEffects() && cloud.getBasePotionType() == org.bukkit.potion.PotionType.POISON);
        cloud.addCustomEffect(effect, false);
        cloud.setColor(org.bukkit.Color.fromRGB(0x102030));
        check(fails, "automatic particle", cloud.getParticle() == org.bukkit.Particle.ENTITY_EFFECT);
        cloud.setParticle(org.bukkit.Particle.FLAME);
        check(fails, "simple particle", cloud.getParticle() == org.bukkit.Particle.FLAME);
        try {
            cloud.setParticle(org.bukkit.Particle.DUST, "wrong data");
            fails.add("particle data type");
        } catch (IllegalArgumentException expected) {
            check(fails, "unchanged particle", cloud.getParticle() == org.bukkit.Particle.FLAME);
        }
        cloud.setParticle(org.bukkit.Particle.DUST,
                new org.bukkit.Particle.DustOptions(org.bukkit.Color.fromRGB(0x778899), 1.5f));
        cloud.setSource(owner);
        var fresh = (org.bukkit.entity.AreaEffectCloud) Bukkit.getEntity(cloud.getUniqueId());
        check(fails, "cloud source", owner.equals(fresh.getSource()));
        check(fails, "custom particle", fresh.getParticle() == org.bukkit.Particle.DUST);
        check(fails, "cloud reads", fresh.getCustomEffects().getFirst().getDuration() == 95
                && fresh.getColor().asRGB() == 0x102030 && fresh.getDurationOnUse() == -11
                && fresh.getReapplicationDelay() == 37 && fresh.getRadiusOnUse() == -0.25f);
        sender.sendMessage("specprobe cloud " + cloud.getUniqueId());
    }

    void run(CommandSender sender, TestPlugin plugin) {
        List<String> fails = new ArrayList<>();
        try {
            World w = Bukkit.getWorlds().get(0);
            itemComponents(w, fails);
            allay(w, sender, plugin, fails);
            Wolf wolf = (Wolf) w.spawnEntity(new Location(w, 5.5, -60, 5.5), EntityType.WOLF);
            check(fails, "adult", wolf.isAdult() && wolf.getAge() == 0);
            wolf.setBaby();
            check(fails, "baby", !wolf.isAdult() && wolf.getAge() == -24000);
            wolf.setAdult();
            wolf.setBreed(false);
            check(fails, "cooldown", wolf.getAge() == 6000 && !wolf.canBreed());
            wolf.setBreed(true);
            check(fails, "breed", wolf.canBreed());
            wolf.setAgeLock(true);
            check(fails, "lock", wolf.getAgeLock() && !wolf.canBreed());
            ((Animals) wolf).setLoveModeTicks(300);
            check(fails, "love", wolf.isLoveMode() && wolf.getLoveModeTicks() == 300);
            UUID owner = UUID.fromString("5d1f3a52-77c4-4b0e-9a1d-0c2e4f6a8b10");
            check(fails, "untamed", !wolf.isTamed() && wolf.getOwner() == null);
            wolf.setOwner(Bukkit.getOfflinePlayer(owner));
            check(fails, "owner", wolf.isTamed() && wolf.getOwner() != null && wolf.getOwner().getUniqueId().equals(owner));
            wolf.setSitting(true);
            wolf.setCollarColor(DyeColor.CYAN);
            wolf.setVariant(Wolf.Variant.SNOWY);
            check(fails, "wolf variant", Wolf.Variant.SNOWY.equals(wolf.getVariant()));
            org.bukkit.entity.Cat cat = (org.bukkit.entity.Cat) w.spawnEntity(
                    new Location(w, 6.5, -60, 5.5), EntityType.CAT);
            cat.setCatType(org.bukkit.entity.Cat.Type.ALL_BLACK);
            check(fails, "cat type", org.bukkit.entity.Cat.Type.ALL_BLACK.equals(cat.getCatType()));
            check(fails, "sit+collar", wolf.isSitting() && wolf.getCollarColor() == DyeColor.CYAN);
            wolf.setTamed(false);
            check(fails, "untame", !wolf.isTamed() && wolf.getOwner() == null);

            Creeper c = (Creeper) w.spawnEntity(new Location(w, 8.5, -60, 5.5), EntityType.CREEPER);
            check(fails, "creeper default", !c.isPowered() && c.getMaxFuseTicks() == 30 && c.getExplosionRadius() == 3);
            c.setPowered(true);
            c.setMaxFuseTicks(55);
            c.setExplosionRadius(6);
            check(fails, "creeper", c.isPowered() && c.getMaxFuseTicks() == 55 && c.getExplosionRadius() == 6);

            var goat = (org.bukkit.entity.Goat) w.spawnEntity(new Location(w, 8.5, -60, 9.5), EntityType.GOAT);
            goat.setAI(false);
            goat.setRemoveWhenFarAway(false);
            goat.setLeftHorn(false);
            goat.setRightHorn(true);
            goat.setScreaming(false);
            check(fails, "goat first flags", !goat.hasLeftHorn() && goat.hasRightHorn() && !goat.isScreaming());
            goat.setLeftHorn(true);
            goat.setRightHorn(false);
            goat.setScreaming(true);
            var again = (org.bukkit.entity.Goat) w.getEntities().stream()
                    .filter(e -> e.getUniqueId().equals(goat.getUniqueId())).findFirst().orElseThrow();
            check(fails, "goat live lookup", again.hasLeftHorn() && !again.hasRightHorn() && again.isScreaming());
            sender.sendMessage("specprobe goat " + goat.getUniqueId());

            Pig pig = (Pig) w.spawnEntity(new Location(w, 11.5, -60, 5.5), EntityType.PIG);
            check(fails, "saddle off", !pig.hasSaddle());
            pig.setSaddle(true);
            check(fails, "saddle on", pig.hasSaddle());
            pig.setSaddle(false);
            check(fails, "saddle off again", !pig.hasSaddle());

            var snapshot = Bukkit.getEntityFactory().createEntitySnapshot(pig.createSnapshot().getAsString());
            int before = w.getEntities().size();
            var pending = (Pig) snapshot.createEntity(w);
            check(fails, "detached snapshot", !pending.isInWorld() && !pending.isDead()
                    && before == w.getEntities().size() && pending.getHealth() == pig.getHealth());
            pending.setBaby();
            pending.setCustomName("pending");
            var added = w.addEntity(pending);
            check(fails, "attached snapshot", added.isInWorld() && !added.isAdult()
                    && "pending".equals(added.getCustomName()) && pig.isAdult());
            try {
                w.addEntity(pending);
                fails.add("snapshot inserted twice");
            } catch (IllegalArgumentException expected) { }
            added.remove();

            Villager v = (Villager) w.spawnEntity(new Location(w, 14.5, -60, 5.5), EntityType.VILLAGER);
            v.setProfession(Villager.Profession.FARMER);
            v.setVillagerType(Villager.Type.DESERT);
            v.setVillagerLevel(3);
            v.setVillagerExperience(90);
            gossip(v, sender, plugin, fails);
            merchant(v, fails);
            var trader = (org.bukkit.entity.WanderingTrader) w.spawnEntity(
                    new Location(w, 10.5, -60, 7.5), EntityType.WANDERING_TRADER);
            merchant(trader, fails);
            var former = trader.getInventory();
            trader.remove();
            try {
                former.clear();
                fails.add("removed carrier");
            } catch (IllegalStateException expected) { }
            cloud(v, sender, plugin, fails);
            check(fails, "villager", v.getProfession() == Villager.Profession.FARMER && v.getVillagerType() == Villager.Type.DESERT
                    && v.getVillagerLevel() == 3 && v.getVillagerExperience() == 90);
            try {
                v.setVillagerLevel(9);
                fails.add("level range");
            } catch (IllegalArgumentException expected) {
                // as CraftVillager
            }

            Slime s = (Slime) w.spawnEntity(new Location(w, 17.5, -60, 5.5), EntityType.SLIME);
            s.setSize(3);
            check(fails, "slime", s.getSize() == 3);

            org.bukkit.entity.TextDisplay display = (org.bukkit.entity.TextDisplay)
                    w.spawnEntity(new Location(w, 4.5, -58, 5.5), EntityType.TEXT_DISPLAY);
            org.joml.Matrix4f expected = new org.joml.Matrix4f().translation(1, 2, 3).rotateY(0.3f)
                    .scale(1, 2, -3).rotateZ(0.75f);
            display.setText("Matrix probe");
            display.setTransformationMatrix(expected);
            display.setTeleportDuration(23);
            org.bukkit.util.Transformation t = display.getTransformation();
            org.joml.Matrix4f result = new org.joml.Matrix4f().translation(t.getTranslation())
                    .rotate(t.getLeftRotation()).scale(t.getScale()).rotate(t.getRightRotation());
            check(fails, "display transform", expected.equals(result, 1e-5f));
            check(fails, "display state", "Matrix probe".equals(display.getText()) && display.getTeleportDuration() == 23);
            display.remove();
        } catch (Throwable t) {
            fails.add(t.toString());
        }
        sender.sendMessage(fails.isEmpty() ? "specprobe verified" : "specprobe FAILED " + fails);
    }
}
