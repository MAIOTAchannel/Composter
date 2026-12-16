package dev.composter.bridge;

import java.util.concurrent.Future;
import java.util.function.Consumer;

import org.bukkit.plugin.Plugin;
import org.bukkit.scheduler.BukkitTask;

import dev.composter.bridge.stub.BukkitTaskStub;

/** One scheduled task. */
final class McsTask extends BukkitTaskStub {
    final int id;
    final Plugin plugin;
    final boolean sync;
    final Runnable runnable;
    final Consumer<? super BukkitTask> consumer;
    final long period; // ticks; <= 0 for one-shot
    volatile long runAt; // sync tasks: tick number (written by whichever thread schedules)
    volatile boolean cancelled;
    volatile boolean running;
    volatile Future<?> future; // async tasks

    McsTask(int id, Plugin plugin, boolean sync, Runnable runnable, Consumer<? super BukkitTask> consumer,
            long runAt, long period) {
        this.id = id;
        this.plugin = plugin;
        this.sync = sync;
        this.runnable = runnable;
        this.consumer = consumer;
        this.runAt = runAt;
        this.period = period;
    }

    void runBody() {
        if (runnable != null) runnable.run();
        else consumer.accept(this);
    }

    @Override
    public int getTaskId() {
        return id;
    }

    @Override
    public Plugin getOwner() {
        return plugin;
    }

    @Override
    public boolean isSync() {
        return sync;
    }

    @Override
    public boolean isCancelled() {
        return cancelled;
    }

    @Override
    public void cancel() {
        cancelled = true;
        Future<?> f = future;
        if (f != null) f.cancel(false);
        McsScheduler.forget(this);
    }
}
