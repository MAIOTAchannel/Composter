import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashMap;
import net.minecraft.SharedConstants;
import net.minecraft.core.component.DataComponentInitializers;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.LivingEntity;
import net.minecraft.world.entity.ai.attributes.Attributes;
import net.minecraft.world.entity.ai.attributes.DefaultAttributes;
import net.minecraft.world.item.ItemStack;
import net.minecraft.world.item.SpawnEggItem;

/** Extract living type attributes and default spawn egg types from Java 26.3. */
class MobFacts {
    @SuppressWarnings("unchecked")
    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        if (!SharedConstants.getCurrentVersion().name().equals("26.3")) {
            throw new IllegalStateException("Expected Java 26.3");
        }
        BuiltInRegistries.DATA_COMPONENT_INITIALIZERS.build(VanillaRegistries.createWorldLookup())
            .forEach(DataComponentInitializers.PendingComponents::apply);
        var eggs = new HashMap<EntityType<?>, String>();
        for (var item : BuiltInRegistries.ITEM) {
            if (item instanceof SpawnEggItem) {
                var type = SpawnEggItem.getType(new ItemStack(item));
                var egg = BuiltInRegistries.ITEM.getKey(item).toString();
                if (type == null || eggs.put(type, egg) != null) {
                    throw new IllegalStateException("Missing or duplicate type for " + egg);
                }
            }
        }
        var facts = new ArrayList<String>();
        for (var type : BuiltInRegistries.ENTITY_TYPE) {
            var key = BuiltInRegistries.ENTITY_TYPE.getKey(type);
            if (!DefaultAttributes.hasSupplier(type) || key.getPath().equals("player") || key.getPath().equals("armor_stand")) {
                continue;
            }
            var attributes = DefaultAttributes.getSupplier((EntityType<? extends LivingEntity>) type);
            var attack = attributes.hasAttribute(Attributes.ATTACK_DAMAGE)
                ? attributes.getValue(Attributes.ATTACK_DAMAGE) : 0;
            var egg = eggs.remove(type);
            facts.add(key + "\t" + (egg == null ? "-" : egg) + "\t" + attributes.getValue(Attributes.MAX_HEALTH)
                + "\t" + attributes.getValue(Attributes.MOVEMENT_SPEED) + "\t" + attack
                + "\t" + attributes.getValue(Attributes.ARMOR));
        }
        if (!eggs.isEmpty()) {
            throw new IllegalStateException("Spawn eggs without a living type: " + eggs);
        }
        facts.sort(String::compareTo);
        Files.write(Path.of(args[0]), facts);
    }
}
