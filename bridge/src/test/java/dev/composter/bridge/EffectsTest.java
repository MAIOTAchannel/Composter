package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;
import org.junit.jupiter.api.Test;

/** The effect protocol ids and DTO round trip used by the entity and player effect methods. */
class EffectsTest extends Env {
    @Test
    void speedRoundTrips() {
        PotionEffect e = new PotionEffect(PotionEffectType.SPEED, 200, 2, false, false, true);
        PotionEffect back = Effects.fromDto(Effects.toDto(e));
        assertEquals(PotionEffectType.SPEED, back.getType());
        assertEquals(200, back.getDuration());
        assertEquals(2, back.getAmplifier());
    }

    @Test
    void idsAreSymmetric() {
        assertEquals(0, Effects.id(PotionEffectType.SPEED));
        assertEquals(PotionEffectType.SPEED, Effects.type(0));
    }
}

