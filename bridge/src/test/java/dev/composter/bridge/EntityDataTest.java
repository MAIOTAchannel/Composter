package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;
import java.util.Map;

import org.bukkit.Color;
import org.bukkit.entity.AbstractArrow;
import org.bukkit.entity.AreaEffectCloud;
import org.bukkit.entity.ArmorStand;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Fox;
import org.bukkit.entity.Panda;
import org.bukkit.entity.Raider;
import org.bukkit.entity.TextDisplay;
import org.bukkit.util.EulerAngle;
import org.bukkit.util.Transformation;
import org.joml.AxisAngle4f;
import org.joml.Vector3f;
import org.junit.jupiter.api.Test;

/** The typed entity accessors write through to the core's entity data and read it back from there, not from bridge memory. */
class EntityDataTest extends Env {
    private Entity entity(String type, boolean living) {
        int id = fake.addWorldEntity(type, living);
        return server.getWorlds().get(0).getEntities().stream().filter(e -> e.getEntityId() == id).findFirst().orElseThrow();
    }

    /** What the core holds for {@code key}. */
    private Object core(Entity e, String key) {
        String hex = fake.entityData.get(e.getEntityId() + " " + key);
        return hex == null ? null : Nbt.read(Nbt.fromHex(hex)).get("v");
    }

    /** Forgets everything the bridge cached for the entity, as a restart or another view of the entity would. */
    private void dropBridgeMemory(Entity e) {
        server.localOf(e.getUniqueId()).beans.clear();
    }

    @Test
    @SuppressWarnings("deprecation")
    void armorStandEquipmentUsesOneSnapshotPerArrayAndNoStaleLocalFallback() {
        ArmorStand stand = (ArmorStand) entity("minecraft:armor_stand", false);
        var equipment = stand.getEquipment();
        assertSame(stand, equipment.getHolder());
        var helmet = new org.bukkit.inventory.ItemStack(org.bukkit.Material.IRON_HELMET);
        String key = stand.getEntityId() + " " + stand.getUniqueId();
        equipment.setHelmet(helmet, true);
        assertTrue(fake.extCalls.contains("stand_set_equipment " + key + " 5 1 stacks=1"));
        assertTrue(stand.getHelmet().getType().isAir());
        fake.stackAnswers.put("stand_equipment", new CoreBackend.StackAnswer(
                java.util.Arrays.asList(null, null, null, null, null, Items.toDto(helmet)), new String[0]));
        assertEquals(helmet.getType(), stand.getHelmet().getType());
        fake.extCalls.clear();
        assertEquals(helmet.getType(), equipment.getArmorContents()[3].getType());
        assertEquals(1, fake.extCalls.stream().filter(c -> c.startsWith("stand_equipment ")).count());
        equipment.setArmorContents(new org.bukkit.inventory.ItemStack[2]);
        assertTrue(fake.extCalls.contains("stand_set_equipment " + key + " 2 0 stacks=4"));
        equipment.clear();
        assertTrue(fake.extCalls.contains("stand_set_equipment " + key + " 0 1 stacks=6"));
        assertThrows(IllegalArgumentException.class, () -> equipment.setArmorContents(new org.bukkit.inventory.ItemStack[5]));
    }

    @Test
    void armorStandSettingsReachTheCore() {
        ArmorStand s = (ArmorStand) entity("minecraft:armor_stand", true);
        s.setSmall(true);
        s.setArms(true);
        s.setBasePlate(false);
        s.setVisible(false);
        s.setMarker(true);
        s.setHeadPose(new EulerAngle(Math.toRadians(10), Math.toRadians(20), Math.toRadians(30)));
        assertEquals((byte) 1, core(s, "Small"));
        assertEquals((byte) 1, core(s, "ShowArms"));
        assertEquals((byte) 1, core(s, "NoBasePlate"));
        assertEquals((byte) 1, core(s, "Invisible"));
        assertEquals((byte) 1, core(s, "Marker"));
        Map<?, ?> pose = (Map<?, ?>) core(s, "Pose");
        assertEquals(List.of(10f, 20f, 30f).get(1).floatValue(), ((Number) ((List<?>) pose.get("Head")).get(1)).floatValue(), 1e-3);
        assertEquals(List.of(-10f, 0f, -10f), ((List<?>) pose.get("LeftArm")), "the other poses keep their defaults");
        dropBridgeMemory(s);
        assertTrue(s.isSmall());
        assertTrue(s.hasArms());
        assertFalse(s.hasBasePlate());
        assertFalse(s.isVisible());
        assertTrue(s.isMarker());
        EulerAngle head = s.getHeadPose();
        assertEquals(Math.toRadians(20), head.getY(), 1e-4);
        // The core changes it (a command, another plugin): the plugin sees it.
        fake.entityData.put(s.getEntityId() + " Small", Nbt.toHex(Nbt.write(new java.util.LinkedHashMap<>(Map.of("v", (byte) 0)))));
        assertFalse(s.isSmall());
    }

    @Test
    void armorStandEquipmentLocksAreTheCoresDisabledSlotsBits() {
        ArmorStand s = (ArmorStand) entity("minecraft:armor_stand", true);
        assertFalse(s.hasEquipmentLock(org.bukkit.inventory.EquipmentSlot.HEAD, ArmorStand.LockType.ADDING));
        s.addEquipmentLock(org.bukkit.inventory.EquipmentSlot.HEAD, ArmorStand.LockType.ADDING);
        s.addEquipmentLock(org.bukkit.inventory.EquipmentSlot.OFF_HAND, ArmorStand.LockType.ADDING_OR_CHANGING);
        s.addEquipmentLock(org.bukkit.inventory.EquipmentSlot.FEET, ArmorStand.LockType.REMOVING_OR_CHANGING);
        // head: flag 4 + 16, off hand: flag 5, feet: flag 1 + 8
        assertEquals((1 << 20) | (1 << 5) | (1 << 9), core(s, "DisabledSlots"));
        assertTrue(s.hasEquipmentLock(org.bukkit.inventory.EquipmentSlot.HEAD, ArmorStand.LockType.ADDING));
        assertFalse(s.hasEquipmentLock(org.bukkit.inventory.EquipmentSlot.HEAD, ArmorStand.LockType.REMOVING_OR_CHANGING));
        s.removeEquipmentLock(org.bukkit.inventory.EquipmentSlot.HEAD, ArmorStand.LockType.ADDING);
        assertEquals((1 << 5) | (1 << 9), core(s, "DisabledSlots"));
        dropBridgeMemory(s);
        assertTrue(s.hasEquipmentLock(org.bukkit.inventory.EquipmentSlot.OFF_HAND, ArmorStand.LockType.ADDING_OR_CHANGING));
    }

    @Test
    void arrowCloudRaiderAndAnimalStateReachTheCore() {
        AbstractArrow a = (AbstractArrow) entity("minecraft:arrow", false);
        a.setDamage(6.5);
        a.setCritical(true);
        a.setPierceLevel(2);
        a.setPickupStatus(AbstractArrow.PickupStatus.CREATIVE_ONLY);
        assertEquals(6.5, core(a, "damage"));
        assertEquals((byte) 1, core(a, "crit"));
        assertEquals(2, ((Number) core(a, "PierceLevel")).intValue());
        assertEquals((byte) 2, core(a, "pickup"));
        dropBridgeMemory(a);
        assertEquals(6.5, a.getDamage());
        assertTrue(a.isCritical());
        assertEquals(AbstractArrow.PickupStatus.CREATIVE_ONLY, a.getPickupStatus());

        AreaEffectCloud c = (AreaEffectCloud) entity("minecraft:area_effect_cloud", false);
        c.setRadius(4.5f);
        c.setDuration(123);
        c.setWaitTime(9);
        c.setColor(Color.fromRGB(0x112233));
        c.setReapplicationDelay(37);
        c.setDurationOnUse(-4);
        c.setRadiusOnUse(-0.25f);
        assertThrows(IllegalArgumentException.class, () -> c.setRadiusOnUse(Float.NaN));
        fake.callAnswers.put("cloud_particle", new String[]{"entity_effect"});
        assertSame(org.bukkit.Particle.ENTITY_EFFECT, c.getParticle());
        fake.callAnswers.put("cloud_particle", new String[0]);
        c.setParticle(org.bukkit.Particle.DUST, new org.bukkit.Particle.DustOptions(Color.RED, 1.5f));
        assertTrue(fake.extCalls.contains("cloud_particle " + c.getEntityId() + " " + c.getUniqueId()
                + " dust {color:16711680,scale:1.5f}"));
        assertThrows(IllegalArgumentException.class, () -> c.setParticle(org.bukkit.Particle.DUST, Color.BLUE));
        assertEquals(4.5f, core(c, "Radius"));
        assertEquals(123, core(c, "Duration"));
        assertEquals(9, core(c, "WaitTime"));
        assertEquals(0x112233, core(c, "Color"));
        dropBridgeMemory(c);
        assertEquals(4.5f, c.getRadius());
        assertEquals(Color.fromRGB(0x112233), c.getColor());
        assertEquals(37, c.getReapplicationDelay());
        assertEquals(-4, c.getDurationOnUse());
        assertEquals(-0.25f, c.getRadiusOnUse());
        c.setBasePotionType(org.bukkit.potion.PotionType.SWIFTNESS);
        var effect = new org.bukkit.potion.PotionEffect(org.bukkit.potion.PotionEffectType.SPEED, 111, 3);
        assertTrue(c.addCustomEffect(effect, false));
        assertFalse(c.addCustomEffect(effect, false));
        assertThrows(UnsupportedOperationException.class, () -> c.getCustomEffects().clear());
        dropBridgeMemory(c);
        assertSame(org.bukkit.potion.PotionType.SWIFTNESS, c.getBasePotionType());
        assertEquals(111, c.getCustomEffects().getFirst().getDuration());
        c.clearCustomEffects();
        assertFalse(c.hasCustomEffects());
        assertSame(org.bukkit.potion.PotionType.SWIFTNESS, c.getBasePotionType());

        Raider r = (Raider) entity("minecraft:pillager", true);
        r.setWave(3);
        r.setPatrolLeader(true);
        r.setCanJoinRaid(true);
        assertEquals(3, core(r, "Wave"));
        assertEquals((byte) 1, core(r, "PatrolLeader"));
        dropBridgeMemory(r);
        assertEquals(3, r.getWave());
        assertTrue(r.isPatrolLeader());

        Fox f = (Fox) entity("minecraft:fox", true);
        f.setFoxType(Fox.Type.SNOW);
        f.setCrouching(true);
        assertEquals("snow", core(f, "Type"));
        assertEquals((byte) 1, core(f, "Crouching"));
        dropBridgeMemory(f);
        assertEquals(Fox.Type.SNOW, f.getFoxType());
        assertTrue(f.isCrouching());

        Panda p = (Panda) entity("minecraft:panda", true);
        p.setMainGene(Panda.Gene.LAZY);
        p.setHiddenGene(Panda.Gene.WEAK);
        assertEquals("lazy", core(p, "MainGene"));
        dropBridgeMemory(p);
        assertEquals(Panda.Gene.LAZY, p.getMainGene());
        assertEquals(Panda.Gene.WEAK, p.getHiddenGene());
    }

    @Test
    void pandaActionsUseTheLiveTickStateEvenAfterBridgeCacheEviction() {
        Panda panda = (Panda) entity("minecraft:panda", true);
        panda.setRolling(true);
        panda.setSneezing(true);
        panda.setOnBack(true);
        panda.setEating(true);
        assertEquals((byte) 1, core(panda, "mcs:panda_rolling"));
        assertEquals((byte) 1, core(panda, "mcs:panda_sneezing"));
        assertEquals((byte) 1, core(panda, "mcs:panda_on_back"));
        assertEquals((byte) 1, core(panda, "mcs:panda_eating"));
        dropBridgeMemory(panda);
        assertTrue(panda.isRolling());
        assertTrue(panda.isSneezing());
        assertTrue(panda.isOnBack());
        assertTrue(panda.isEating());
        assertTrue(CoreBeans.store(panda, "mcs:panda_scared", (byte) 1));
        assertTrue(CoreBeans.store(panda, "mcs:panda_unhappy_ticks", 25));
        assertTrue(panda.isScared());
        assertEquals(25, panda.getUnhappyTicks());
        assertTrue(CoreBeans.store(panda, "mcs:panda_rolling", (byte) 0));
        assertFalse(panda.isRolling());
    }

    @Test
    void textDisplayPropertiesAreTheVanillaKeysOfTheCoreEntity() {
        TextDisplay d = (TextDisplay) entity("minecraft:text_display", false);
        d.setText("hello");
        d.setSeeThrough(true);
        d.setShadowed(true);
        d.setLineWidth(77);
        d.setBackgroundColor(org.bukkit.Color.fromARGB(0x40, 0x10, 0x20, 0x30));
        d.setAlignment(TextDisplay.TextAlignment.LEFT);
        d.setBillboard(org.bukkit.entity.Display.Billboard.CENTER);
        d.setViewRange(2.5f);
        d.setBrightness(new org.bukkit.entity.Display.Brightness(3, 12));
        d.setTransformation(new Transformation(new Vector3f(1, 2, 3), new AxisAngle4f(), new Vector3f(2, 2, 2), new AxisAngle4f()));
        assertEquals("hello", core(d, "text"));
        assertEquals((byte) 1, ((Number) core(d, "see_through")).byteValue());
        assertEquals(77, core(d, "line_width"));
        assertEquals(0x40102030, core(d, "background"));
        assertEquals("left", core(d, "alignment"));
        assertEquals("center", core(d, "billboard"));
        assertEquals(2.5f, core(d, "view_range"));
        assertEquals(java.util.Map.of("block", 3, "sky", 12), core(d, "brightness"));
        assertEquals(java.util.List.of(1f, 2f, 3f), ((java.util.Map<?, ?>) core(d, "transformation")).get("translation"));
        assertEquals(java.util.List.of(2f, 2f, 2f), ((java.util.Map<?, ?>) core(d, "transformation")).get("scale"));
        assertNull(core(d, "bukkit:Text"), "no longer a bridge-only key");
        dropBridgeMemory(d);
        assertEquals("hello", d.getText());
        assertTrue(d.isSeeThrough());
        assertTrue(d.isShadowed());
        assertEquals(77, d.getLineWidth());
        assertEquals(org.bukkit.Color.fromARGB(0x40, 0x10, 0x20, 0x30), d.getBackgroundColor());
        assertEquals(TextDisplay.TextAlignment.LEFT, d.getAlignment());
        assertEquals(org.bukkit.entity.Display.Billboard.CENTER, d.getBillboard());
        assertEquals(2.5f, d.getViewRange());
        assertEquals(12, d.getBrightness().getSkyLight());
        assertEquals(new Vector3f(1, 2, 3), d.getTransformation().getTranslation());
        assertEquals(new Vector3f(2, 2, 2), d.getTransformation().getScale());
        assertEquals(1f, d.getShadowStrength(), "a property nothing stored keeps its default");
    }

    @Test
    void matrixWritesUseTheNativeTransformationEvenWithShearAndZeroScale() {
        TextDisplay d = (TextDisplay) entity("minecraft:text_display", false);
        for (org.joml.Matrix4f m : List.of(
                new org.joml.Matrix4f().translation(2, 3, 4).rotateY(0.75f).scale(2, -3, 4).rotateZ(-0.42f),
                new org.joml.Matrix4f().m10(0.73f).m21(-0.31f),
                new org.joml.Matrix4f().scale(1, 0, 3), new org.joml.Matrix4f().scale(0, 0, 4),
                new org.joml.Matrix4f().scale(0))) {
            org.joml.Matrix4f expected = new org.joml.Matrix4f(m);
            d.setTransformationMatrix(m);
            assertEquals(expected, m);
            assertNotNull(core(d, "transformation"));
            assertNull(core(d, "bukkit:TransformationMatrix"));
            dropBridgeMemory(d);
            Transformation t = d.getTransformation();
            org.joml.Matrix4f actual = new org.joml.Matrix4f().translation(t.getTranslation())
                    .rotate(t.getLeftRotation()).scale(t.getScale()).rotate(t.getRightRotation());
            assertTrue(expected.equals(actual, 1e-5f), () -> expected + " vs " + actual);
        }
        assertThrows(IllegalArgumentException.class, () -> d.setTransformationMatrix(new org.joml.Matrix4f().m33(0)));
        d.setTeleportDuration(59);
        assertThrows(IllegalArgumentException.class, () -> d.setTeleportDuration(60));
        assertThrows(IllegalArgumentException.class, () -> d.setTeleportDuration(-1));
        assertEquals(59, d.getTeleportDuration());
    }

    @Test
    void blockAndItemDisplaysHoldTheirContentInTheCoreEntity() {
        org.bukkit.entity.BlockDisplay b = (org.bukkit.entity.BlockDisplay) entity("minecraft:block_display", false);
        b.setBlock(org.bukkit.Bukkit.createBlockData("minecraft:oak_stairs[facing=east]"));
        java.util.Map<?, ?> state = (java.util.Map<?, ?>) core(b, "block_state");
        assertEquals("minecraft:oak_stairs", state.get("Name"));
        assertEquals("east", ((java.util.Map<?, ?>) state.get("Properties")).get("facing"));
        dropBridgeMemory(b);
        assertEquals("east", ((org.bukkit.block.data.type.Stairs) b.getBlock()).getFacing().name().toLowerCase());

        org.bukkit.entity.ItemDisplay i = (org.bukkit.entity.ItemDisplay) entity("minecraft:item_display", false);
        i.setItemStack(new org.bukkit.inventory.ItemStack(org.bukkit.Material.DIAMOND, 3));
        i.setItemDisplayTransform(org.bukkit.entity.ItemDisplay.ItemDisplayTransform.GUI);
        java.util.Map<?, ?> item = (java.util.Map<?, ?>) core(i, "item");
        assertEquals("minecraft:diamond", item.get("id"));
        assertEquals(3, item.get("count"));
        assertEquals("gui", core(i, "item_display"));
        dropBridgeMemory(i);
        assertEquals(org.bukkit.Material.DIAMOND, i.getItemStack().getType());
        assertEquals(3, i.getItemStack().getAmount());
        assertEquals(org.bukkit.entity.ItemDisplay.ItemDisplayTransform.GUI, i.getItemDisplayTransform());
    }

    @Test
    void anInteractionKeepsItsBoxAndResponseInTheCoreEntity() {
        org.bukkit.entity.Interaction n = (org.bukkit.entity.Interaction) entity("minecraft:interaction", false);
        n.setInteractionWidth(2.5f);
        n.setInteractionHeight(0.5f);
        n.setResponsive(true);
        assertEquals(2.5f, core(n, "width"));
        assertEquals(0.5f, core(n, "height"));
        assertEquals((byte) 1, ((Number) core(n, "response")).byteValue());
        dropBridgeMemory(n);
        assertEquals(2.5f, n.getInteractionWidth());
        assertEquals(0.5f, n.getInteractionHeight());
        assertTrue(n.isResponsive());
    }

    @Test
    void anEntityWithoutACoreKeepsItsStateInMemory() {
        ArmorStand s = (ArmorStand) Entities.detached(server, "minecraft:armor_stand", new Dto.Pos(1, 64, 1), true);
        s.setSmall(true);
        assertTrue(s.isSmall());
        assertTrue(fake.entityData.isEmpty());
    }
}
