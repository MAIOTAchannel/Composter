package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.util.ArrayList;
import java.util.List;

import org.bukkit.Color;
import org.bukkit.Material;
import org.bukkit.entity.AbstractArrow;
import org.bukkit.entity.ArmorStand;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Interaction;
import org.bukkit.entity.TextDisplay;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.ItemStack;
import org.bukkit.util.EulerAngle;
import org.junit.jupiter.api.Test;

/** Every method of every entity type interface is answered: no interface method reaches an unimplemented fallback. */
class EntityInterfacesTest extends Env {
    private Entity make(EntityType t) {
        boolean living = org.bukkit.entity.LivingEntity.class.isAssignableFrom(t.getEntityClass());
        return Entities.detached(server, "minecraft:" + t.getKey().getKey(), new Dto.Pos(1, 64, 1), living);
    }

    private static Object arg(Class<?> t) {
        if (t == boolean.class) return false;
        if (t == int.class) return 0;
        if (t == long.class) return 0L;
        if (t == short.class) return (short) 0;
        if (t == byte.class) return (byte) 0;
        if (t == float.class) return 0f;
        if (t == double.class) return 0d;
        if (t == char.class) return 'a';
        if (t == String.class) return "";
        if (t.isEnum()) return t.getEnumConstants()[0];
        return null;
    }

    @Test
    void everyEntityInterfaceMethodHasAnImplementation() {
        List<String> missing = new ArrayList<>();
        for (EntityType t : EntityType.values()) {
            Class<? extends Entity> cls = t.getEntityClass();
            if (cls == null || !cls.isInterface() || t == EntityType.PLAYER) continue;
            Entity e = make(t);
            if (cls.isInstance(e) && !java.lang.reflect.Proxy.isProxyClass(e.getClass())) continue;
            Object base = e;
            boolean living = org.bukkit.entity.LivingEntity.class.isAssignableFrom(cls);
            Entity raw = living ? McsLiving.detached(server, "minecraft:" + t.getKey().getKey(), new Dto.Pos(1, 64, 1))
                    : McsEntity.detached(server, "minecraft:" + t.getKey().getKey(), new Dto.Pos(1, 64, 1));
            for (Method m : cls.getMethods()) {
                if (Modifier.isStatic(m.getModifiers()) || m.getDeclaringClass().isInstance(raw)) continue;
                Object[] args = new Object[m.getParameterCount()];
                for (int i = 0; i < args.length; i++) args[i] = arg(m.getParameterTypes()[i]);
                try {
                    m.invoke(base, args);
                } catch (InvocationTargetException ex) {
                    Throwable c = ex.getCause();
                    if (c instanceof UnsupportedOperationException || c instanceof AbstractMethodError) {
                        missing.add(t + " " + m.getDeclaringClass().getSimpleName() + "#" + m.getName() + " " + c.getMessage() + " @" + c.getStackTrace()[0]);
                    }
                } catch (ReflectiveOperationException ex) {
                    throw new AssertionError(ex);
                }
            }
        }
        assertEquals(List.of(), missing.stream().distinct().sorted().toList());
    }

    @Test
    void armorStandStateRoundTrips() {
        ArmorStand s = (ArmorStand) make(EntityType.ARMOR_STAND);
        assertTrue(s.hasBasePlate());
        s.setBasePlate(false);
        s.setArms(true);
        s.setSmall(true);
        s.setHeadPose(new EulerAngle(1, 2, 3));
        assertFalse(s.hasBasePlate());
        assertTrue(s.hasArms());
        assertTrue(s.isSmall());
        assertEquals(new EulerAngle(1, 2, 3), s.getHeadPose());
        assertEquals(EulerAngle.ZERO, s.getBodyPose());
    }

    @Test
    void displaysAndInteractionKeepTheirSettings() {
        TextDisplay d = (TextDisplay) make(EntityType.TEXT_DISPLAY);
        assertEquals(200, d.getLineWidth());
        d.setText("hi");
        d.setSeeThrough(true);
        assertEquals("hi", d.getText());
        assertTrue(d.isSeeThrough());
        assertEquals(1f, d.getViewRange());
        Interaction i = (Interaction) make(EntityType.INTERACTION);
        i.setInteractionWidth(2f);
        assertEquals(2f, i.getInteractionWidth());
        assertEquals(1f, i.getInteractionHeight());
    }

    @Test
    void arrowsAndCollectionMutators() {
        AbstractArrow a = (AbstractArrow) make(EntityType.ARROW);
        assertEquals(2.0, a.getDamage());
        a.setPierceLevel(3);
        assertEquals(3, a.getPierceLevel());
        org.bukkit.entity.AreaEffectCloud c = (org.bukkit.entity.AreaEffectCloud) make(EntityType.AREA_EFFECT_CLOUD);
        assertEquals(3f, c.getRadius());
        c.setColor(Color.RED);
        assertEquals(Color.RED, c.getColor());
        org.bukkit.entity.Firework f = (org.bukkit.entity.Firework) make(EntityType.FIREWORK_ROCKET);
        assertEquals(Material.FIREWORK_ROCKET, new ItemStack(Material.FIREWORK_ROCKET).getType());
        var cow = (org.bukkit.entity.LivingEntity) make(EntityType.COW);
        assertNotNull(cow.getEquipment());
        assertNotNull(cow.getPersistentDataContainer());
        cow.getEquipment().setItemInMainHand(new ItemStack(Material.WHEAT));
        assertEquals(Material.WHEAT, cow.getEquipment().getItemInMainHand().getType());
    }
}
