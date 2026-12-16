package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.Map;
import java.util.concurrent.Callable;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.FutureTask;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ScheduledThreadPoolExecutor;
import java.util.concurrent.SynchronousQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.Consumer;
import java.util.logging.Level;

import org.bukkit.plugin.Plugin;
import org.bukkit.scheduler.BukkitRunnable;
import org.bukkit.scheduler.BukkitTask;
import org.bukkit.scheduler.BukkitWorker;

import dev.composter.bridge.stub.BukkitSchedulerStub;

/**
 * Bukkit scheduler. Sync tasks run from {@link #tick()} on the primary thread (one call per
 * server tick). Async tasks are timed by a single timer thread (50 ms per tick) that only hands
 * them over to an unbounded cached pool of daemon threads, like CraftBukkit's async executor: a
 * long-running async task never delays another one.
 *
 * <p>Periods follow CraftBukkit: 0 means every tick, a negative period means "run once".
 */
final class McsScheduler extends BukkitSchedulerStub {
    private static final Map<Integer, McsTask> TASKS = new ConcurrentHashMap<>();
    private final AtomicInteger ids = new AtomicInteger();
    private final List<McsTask> pendingSync = new CopyOnWriteArrayList<>();
    private final McsServer server;
    private final ScheduledThreadPoolExecutor timer;
    private final ExecutorService workers;
    /** Written by the primary thread only; read by any thread that schedules a sync task. */
    private volatile long tick;

    McsScheduler(McsServer server) {
        this.server = server;
        timer = new ScheduledThreadPoolExecutor(1, r -> {
            Thread t = new Thread(r, "Craft Scheduler Timer");
            t.setDaemon(true);
            return t;
        });
        timer.setRemoveOnCancelPolicy(true);
        AtomicInteger n = new AtomicInteger();
        // The classic cached pool: no queue, a new thread whenever none is idle.
        workers = new ThreadPoolExecutor(0, Integer.MAX_VALUE, 60L, TimeUnit.SECONDS, new SynchronousQueue<>(), r -> {
            Thread t = new Thread(r, "Craft Scheduler Thread - " + n.incrementAndGet());
            t.setDaemon(true);
            return t;
        });
    }

    static void forget(McsTask task) {
        TASKS.remove(task.id);
    }

    /** Runs everything due this tick. Primary thread only. */
    void tick() {
        long now = tick + 1;
        tick = now;
        List<McsTask> due = new ArrayList<>();
        for (McsTask t : pendingSync) {
            if (t.cancelled) pendingSync.remove(t);
            else if (t.runAt <= tick) due.add(t);
        }
        due.sort(Comparator.<McsTask>comparingLong(t -> t.runAt).thenComparingInt(t -> t.id));
        for (McsTask t : due) {
            if (t.cancelled) continue;
            pendingSync.remove(t);
            execute(t);
            if (t.period > 0 && !t.cancelled) {
                t.runAt = tick + t.period;
                pendingSync.add(t);
            } else {
                forget(t);
            }
        }
    }

    void shutdown() {
        timer.shutdownNow();
        workers.shutdownNow();
        pendingSync.clear();
        TASKS.clear();
    }

    private void execute(McsTask t) {
        t.running = true;
        try {
            t.runBody();
        } catch (HostPanic panic) {
            throw panic;
        } catch (Throwable e) {
            server.getLogger().log(Level.SEVERE, "Task #" + t.id + " for " + describe(t.plugin)
                    + " generated an exception", e);
        } finally {
            t.running = false;
        }
    }

    private void submit(Runnable body) {
        try {
            workers.execute(body);
        } catch (RejectedExecutionException shutDown) {
            // The server is stopping: nothing runs any more.
        }
    }

    private static String describe(Plugin p) {
        return p.getDescription().getFullName();
    }

    private McsTask schedule(Plugin plugin, boolean sync, Runnable r, Consumer<? super BukkitTask> c,
            long delay, long period) {
        if (plugin == null) throw new IllegalArgumentException("Plugin cannot be null");
        if (!plugin.isEnabled()) {
            throw new org.bukkit.plugin.IllegalPluginAccessException("Plugin attempted to register task while disabled");
        }
        long d = Math.max(delay, 0);
        // CraftBukkit: period 0 repeats every tick; any negative period means run once (-1).
        long p = period == 0 ? 1 : period < 0 ? -1 : period;
        McsTask t = new McsTask(ids.incrementAndGet(), plugin, sync, r, c, 0, p);
        TASKS.put(t.id, t);
        if (sync) {
            t.runAt = tick + Math.max(d, 1);
            pendingSync.add(t);
        } else {
            Runnable body = () -> {
                if (t.cancelled) return;
                execute(t);
                if (t.period <= 0) forget(t);
            };
            // The timer only hands the task to the worker pool; it never runs plugin code.
            Runnable handOver = () -> submit(body);
            long delayMs = d * 50;
            if (p > 0) t.future = timer.scheduleAtFixedRate(handOver, delayMs, p * 50, TimeUnit.MILLISECONDS);
            else if (d > 0) t.future = timer.schedule(handOver, delayMs, TimeUnit.MILLISECONDS);
            else submit(body);
        }
        return t;
    }

    // -- run* (Runnable) ----------------------------------------------------------------------

    @Override
    public BukkitTask runTask(Plugin plugin, Runnable task) {
        return schedule(plugin, true, task, null, 0, -1);
    }

    @Override
    public BukkitTask runTaskLater(Plugin plugin, Runnable task, long delay) {
        return schedule(plugin, true, task, null, delay, -1);
    }

    @Override
    public BukkitTask runTaskTimer(Plugin plugin, Runnable task, long delay, long period) {
        return schedule(plugin, true, task, null, delay, period);
    }

    @Override
    public BukkitTask runTaskAsynchronously(Plugin plugin, Runnable task) {
        return schedule(plugin, false, task, null, 0, -1);
    }

    @Override
    public BukkitTask runTaskLaterAsynchronously(Plugin plugin, Runnable task, long delay) {
        return schedule(plugin, false, task, null, delay, -1);
    }

    @Override
    public BukkitTask runTaskTimerAsynchronously(Plugin plugin, Runnable task, long delay, long period) {
        return schedule(plugin, false, task, null, delay, period);
    }

    // -- run* (Consumer) ----------------------------------------------------------------------

    @Override
    public void runTask(Plugin plugin, Consumer<? super BukkitTask> task) {
        schedule(plugin, true, null, task, 0, -1);
    }

    @Override
    public void runTaskLater(Plugin plugin, Consumer<? super BukkitTask> task, long delay) {
        schedule(plugin, true, null, task, delay, -1);
    }

    @Override
    public void runTaskTimer(Plugin plugin, Consumer<? super BukkitTask> task, long delay, long period) {
        schedule(plugin, true, null, task, delay, period);
    }

    @Override
    public void runTaskAsynchronously(Plugin plugin, Consumer<? super BukkitTask> task) {
        schedule(plugin, false, null, task, 0, -1);
    }

    @Override
    public void runTaskLaterAsynchronously(Plugin plugin, Consumer<? super BukkitTask> task, long delay) {
        schedule(plugin, false, null, task, delay, -1);
    }

    @Override
    public void runTaskTimerAsynchronously(Plugin plugin, Consumer<? super BukkitTask> task, long delay,
            long period) {
        schedule(plugin, false, null, task, delay, period);
    }

    // -- run* (BukkitRunnable) -----------------------------------------------------------------

    @Override
    public BukkitTask runTask(Plugin plugin, BukkitRunnable task) {
        return runTask(plugin, (Runnable) task);
    }

    @Override
    public BukkitTask runTaskLater(Plugin plugin, BukkitRunnable task, long delay) {
        return runTaskLater(plugin, (Runnable) task, delay);
    }

    @Override
    public BukkitTask runTaskTimer(Plugin plugin, BukkitRunnable task, long delay, long period) {
        return runTaskTimer(plugin, (Runnable) task, delay, period);
    }

    @Override
    public BukkitTask runTaskAsynchronously(Plugin plugin, BukkitRunnable task) {
        return runTaskAsynchronously(plugin, (Runnable) task);
    }

    @Override
    public BukkitTask runTaskLaterAsynchronously(Plugin plugin, BukkitRunnable task, long delay) {
        return runTaskLaterAsynchronously(plugin, (Runnable) task, delay);
    }

    @Override
    public BukkitTask runTaskTimerAsynchronously(Plugin plugin, BukkitRunnable task, long delay, long period) {
        return runTaskTimerAsynchronously(plugin, (Runnable) task, delay, period);
    }

    // -- legacy schedule* (returning ids) ------------------------------------------------------

    @Override
    public int scheduleSyncDelayedTask(Plugin plugin, Runnable task, long delay) {
        return runTaskLater(plugin, task, delay).getTaskId();
    }

    @Override
    public int scheduleSyncDelayedTask(Plugin plugin, Runnable task) {
        return runTask(plugin, task).getTaskId();
    }

    @Override
    public int scheduleSyncDelayedTask(Plugin plugin, BukkitRunnable task, long delay) {
        return runTaskLater(plugin, (Runnable) task, delay).getTaskId();
    }

    @Override
    public int scheduleSyncDelayedTask(Plugin plugin, BukkitRunnable task) {
        return runTask(plugin, (Runnable) task).getTaskId();
    }

    @Override
    public int scheduleSyncRepeatingTask(Plugin plugin, Runnable task, long delay, long period) {
        return runTaskTimer(plugin, task, delay, period).getTaskId();
    }

    @Override
    public int scheduleSyncRepeatingTask(Plugin plugin, BukkitRunnable task, long delay, long period) {
        return runTaskTimer(plugin, (Runnable) task, delay, period).getTaskId();
    }

    @Override
    public int scheduleAsyncDelayedTask(Plugin plugin, Runnable task, long delay) {
        return runTaskLaterAsynchronously(plugin, task, delay).getTaskId();
    }

    @Override
    public int scheduleAsyncDelayedTask(Plugin plugin, Runnable task) {
        return runTaskAsynchronously(plugin, task).getTaskId();
    }

    @Override
    public int scheduleAsyncRepeatingTask(Plugin plugin, Runnable task, long delay, long period) {
        return runTaskTimerAsynchronously(plugin, task, delay, period).getTaskId();
    }

    // -- management ----------------------------------------------------------------------------

    @Override
    public <T> java.util.concurrent.Future<T> callSyncMethod(Plugin plugin, Callable<T> task) {
        FutureTask<T> future = new FutureTask<>(task);
        runTask(plugin, future);
        return future;
    }

    @Override
    public void cancelTask(int taskId) {
        McsTask t = TASKS.get(taskId);
        if (t != null) t.cancel();
    }

    @Override
    public void cancelTasks(Plugin plugin) {
        for (McsTask t : List.copyOf(TASKS.values())) {
            if (t.plugin.equals(plugin)) t.cancel();
        }
    }

    @Override
    public boolean isCurrentlyRunning(int taskId) {
        McsTask t = TASKS.get(taskId);
        return t != null && t.running;
    }

    @Override
    public boolean isQueued(int taskId) {
        McsTask t = TASKS.get(taskId);
        return t != null && !t.cancelled;
    }

    @Override
    public List<BukkitWorker> getActiveWorkers() {
        return List.of();
    }

    @Override
    public List<BukkitTask> getPendingTasks() {
        List<BukkitTask> out = new ArrayList<>();
        for (McsTask t : TASKS.values()) if (!t.cancelled) out.add(t);
        out.sort(Comparator.comparingInt(BukkitTask::getTaskId));
        return out;
    }
}
