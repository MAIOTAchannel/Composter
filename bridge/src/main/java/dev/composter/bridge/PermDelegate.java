package dev.composter.bridge;

import java.util.Set;

import org.bukkit.permissions.Permission;
import org.bukkit.permissions.PermissibleBase;
import org.bukkit.permissions.PermissionAttachment;
import org.bukkit.permissions.PermissionAttachmentInfo;
import org.bukkit.permissions.ServerOperator;
import org.bukkit.plugin.Plugin;

/** Thin holder for the API's own permission implementation, shared by player and console. */
final class PermDelegate {
    final PermissibleBase base;

    PermDelegate(ServerOperator op) {
        this.base = new PermissibleBase(op);
    }

    PermDelegate(ServerOperator op, Runnable changed) {
        this.base = new TrackedPermissions(op, changed);
    }

    private static final class TrackedPermissions extends PermissibleBase {
        private final Runnable changed;

        TrackedPermissions(ServerOperator op, Runnable changed) {
            super(op);
            this.changed = changed;
        }

        @Override
        public void recalculatePermissions() {
            super.recalculatePermissions();
            // The superclass also invokes this from its constructor.
            if (changed != null) changed.run();
        }
    }

    boolean isPermissionSet(String name) {
        return base.isPermissionSet(name);
    }

    boolean isPermissionSet(Permission perm) {
        return base.isPermissionSet(perm);
    }

    boolean hasPermission(String name) {
        return base.hasPermission(name);
    }

    boolean hasPermission(Permission perm) {
        return base.hasPermission(perm);
    }

    PermissionAttachment addAttachment(Plugin plugin, String name, boolean value) {
        return base.addAttachment(plugin, name, value);
    }

    PermissionAttachment addAttachment(Plugin plugin) {
        return base.addAttachment(plugin);
    }

    PermissionAttachment addAttachment(Plugin plugin, String name, boolean value, int ticks) {
        return base.addAttachment(plugin, name, value, ticks);
    }

    PermissionAttachment addAttachment(Plugin plugin, int ticks) {
        return base.addAttachment(plugin, ticks);
    }

    void removeAttachment(PermissionAttachment attachment) {
        base.removeAttachment(attachment);
    }

    void recalculatePermissions() {
        base.recalculatePermissions();
    }

    Set<PermissionAttachmentInfo> getEffectivePermissions() {
        return base.getEffectivePermissions();
    }
}
