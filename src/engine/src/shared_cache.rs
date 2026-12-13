//! Bounded concurrent load-cache shared by the streaming worker pool.
//!
//! One structure replaces the four near-identical worker-local LRU caches
//! (mesh / collider sidecar / DDS / rapier shape bake): a weight-bounded map
//! with tick-LRU eviction, safe to call from any number of worker threads.
//! The loader runs OUTSIDE the lock (it's the expensive part — GLB parse,
//! DDS read, trimesh bake), and an in-flight table dedups concurrent misses:
//! when two callers want the same uncached key, one loads it and the other
//! waits on the same `OnceLock` instead of loading it twice.
//!
//! Invariant: a thread of the pool that runs a cache's batches never blocks
//! on that cache's in-flight cell. If the value is not set yet it loads the
//! key itself and returns that value without publishing it (the owner still
//! does). Threads outside that pool wait as usual. Without this a loader on
//! a pool thread could nest a `resolve` for a key whose owning batch is
//! queued in the same pool, and with every pool thread doing so nothing
//! would run the owner.
//!
//! The protection relies on every production cache sharing the one
//! `loader_pool`: `new()` always uses it, and `with_loader_pool` is test-only.
//! A cache on a dedicated pool would reopen the cross-pool self-block: a
//! loader on pool P1 waits on a batch queued on P2 while P2's thread waits
//! on a batch queued behind it on P1.
//!
//! Preconditions: loaders are idempotent and safe to run concurrently for one
//! key; key dependencies across caches are acyclic, a key never depending on
//! itself either (on a pool thread a cycle now overflows the stack and
//! aborts instead of hanging); no caller holds a lock that a loader takes
//! across `resolve`. Loaders must be infallible by
//! construction — failures are encoded in the value type (`None` / empty
//! vec), exactly like the caches this replaces — so an owner always sets its
//! cells.

use std::collections::HashMap;
use std::collections::hash_map::Entry as MapEntry;
use std::hash::Hash;
use std::sync::{Arc, Mutex, OnceLock};

use rayon::prelude::*;

struct CacheEntry<V> {
    value: V,
    weight: u64,
    last_use: u64,
}

struct State<K, V> {
    map: HashMap<K, CacheEntry<V>>,
    /// Keys some thread is currently loading. The owner (the thread that
    /// inserted the cell) sets it, publishes the value and removes the key.
    /// Waiters outside the loader pool block on `OnceLock::wait`; loader-pool
    /// threads load the key themselves instead (see the module docs).
    inflight: HashMap<K, Arc<OnceLock<V>>>,
    total_weight: u64,
    tick: u64,
}

/// Miss-batches at least this big are loaded via the dedicated loader pool;
/// smaller ones load inline on the calling thread (see the call site).
/// Inline-everything was measured twice (2026-06-12) and rejected twice:
/// 16-31 threads decoding concurrently tax the main thread through SMT and
/// memory bandwidth — below-normal thread priority does not help with
/// either — and integration throughput is what the spawn actually waits on.
const PAR_LOAD_THRESHOLD: usize = 8;

/// Dedicated pool for big miss-batches, NOT the global rayon pool. During a
/// loading-mode spawn nearly every batch is big (everything is fresh), and
/// many workers fanning batches into the 32-thread global pool kept it
/// constantly waking/spinning — 105+ CPU-seconds of overhead and slower
/// wall time (measured 2026-06-12, see `logs/bench_cpf`). The pool runs at
/// below-normal thread priority: that is what lets it be wide — without the
/// priority drop, any loader configuration wide enough to keep up with the
/// workers halved the main thread's frame rate and integration throughput
/// collapsed ~5x; with it, the main thread always wins the scheduler.
/// `OPENFO4_LOADER_THREADS` overrides the width for benchmarking.
fn loader_pool() -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = crate::utils::env_or_valid("OPENFO4_LOADER_THREADS", 4, |&n: &usize| n >= 1);
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("cache_loader_{i}"))
            .start_handler(|_| crate::utils::lower_thread_priority())
            .build()
            .expect("loader thread pool")
    })
}

pub struct SharedCache<K, V> {
    state: Mutex<State<K, V>>,
    /// Maximum total weight before LRU eviction. With a weigher of `|_| 1`
    /// this is an entry cap; with a byte weigher it's a byte cap.
    max_weight: u64,
    /// Pool that runs this cache's big batches; `None` means [`loader_pool`].
    /// Only tests set it, to get a pool small enough to exhaust.
    pool: Option<&'static rayon::ThreadPool>,
}

impl<K, V> SharedCache<K, V>
where
    K: Eq + Hash + Clone + Send + Sync,
    V: Clone + Send + Sync,
{
    pub fn new(max_weight: u64) -> Self {
        Self {
            state: Mutex::new(State {
                map: HashMap::new(),
                inflight: HashMap::new(),
                total_weight: 0,
                tick: 0,
            }),
            max_weight,
            pool: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_loader_pool(max_weight: u64, pool: &'static rayon::ThreadPool) -> Self {
        Self {
            pool: Some(pool),
            ..Self::new(max_weight)
        }
    }

    fn pool(&self) -> &'static rayon::ThreadPool {
        self.pool.unwrap_or_else(loader_pool)
    }

    /// Resolve every key to its value, loading uncached ones in parallel
    /// (rayon) outside the lock. Clones keep results alive past any eviction.
    /// Zero-weight values are pinned: they never count against the cap and
    /// never evict (used for negative entries — missing files cost nothing
    /// to keep and everything to re-probe).
    pub fn resolve(
        &self,
        keys: &[K],
        loader: impl Fn(&K) -> V + Sync,
        weigher: impl Fn(&V) -> u64,
    ) -> HashMap<K, V> {
        self.resolve_keeping(keys, loader, weigher, |_| true)
    }

    /// [`resolve`](Self::resolve), caching a loaded value only when `keep` accepts it; a
    /// rejected one, such as a failure that may not recur, is returned but loaded again next
    /// time.
    pub fn resolve_keeping(
        &self,
        keys: &[K],
        loader: impl Fn(&K) -> V + Sync,
        weigher: impl Fn(&V) -> u64,
        keep: impl Fn(&V) -> bool,
    ) -> HashMap<K, V> {
        let mut out: HashMap<K, V> = HashMap::with_capacity(keys.len());
        // Misses this call claimed (it must load them and set their cells)
        // vs. misses another thread is already loading (wait on its cell, or load
        // locally on a loader-pool thread; see the end of this function).
        let mut owned: Vec<(K, Arc<OnceLock<V>>)> = Vec::new();
        let mut waiting: Vec<(K, Arc<OnceLock<V>>)> = Vec::new();

        let tick = {
            let mut state = self.state.lock().unwrap();
            state.tick += 1;
            let tick = state.tick;
            for key in keys {
                if let Some(entry) = state.map.get_mut(key) {
                    entry.last_use = tick;
                    out.insert(key.clone(), entry.value.clone());
                } else {
                    match state.inflight.entry(key.clone()) {
                        MapEntry::Occupied(e) => waiting.push((key.clone(), e.get().clone())),
                        MapEntry::Vacant(e) => {
                            let cell = Arc::new(OnceLock::new());
                            e.insert(cell.clone());
                            owned.push((key.clone(), cell));
                        }
                    }
                }
            }
            tick
        };

        if !owned.is_empty() {
            // Small miss-batches load inline on the calling thread —
            // cross-key parallelism comes from the worker pool itself. Big
            // batches (initial loads, ring shifts) fan out on the dedicated
            // loader pool (see loader_pool for why not the global one).
            if owned.len() >= PAR_LOAD_THRESHOLD {
                self.pool().install(|| {
                    owned.par_iter().for_each(|(key, cell)| {
                        // set() can't fail: inflight claiming makes this
                        // thread the only writer (a duplicate key in one
                        // call lands in `waiting`, not here).
                        let _ = cell.set(loader(key));
                    });
                });
            } else {
                for (key, cell) in &owned {
                    let _ = cell.set(loader(key));
                }
            }

            let mut state = self.state.lock().unwrap();
            for (key, cell) in &owned {
                let value = cell.get().expect("owner just set this cell").clone();
                if keep(&value) {
                    let weight = weigher(&value);
                    state.total_weight += weight;
                    state.map.insert(
                        key.clone(),
                        CacheEntry {
                            value: value.clone(),
                            weight,
                            last_use: tick,
                        },
                    );
                }
                state.inflight.remove(key);
                out.insert(key.clone(), value);
            }
            while state.total_weight > self.max_weight {
                // O(n) min-scan eviction: fine at these sizes (same policy as
                // the per-worker caches this replaces).
                let oldest = state
                    .map
                    .iter()
                    .filter(|(_, e)| e.weight > 0)
                    .min_by_key(|(_, e)| e.last_use)
                    .map(|(k, _)| k.clone());
                match oldest {
                    Some(key) => {
                        if let Some(entry) = state.map.remove(&key) {
                            state.total_weight -= entry.weight;
                        }
                    }
                    None => break,
                }
            }
        }

        // A thread of the pool that runs this cache's batches must never park
        // on a cell: the owning batch may be queued behind it in that same
        // pool, or paused beneath it on its own stack, and when every pool
        // thread parks like this nothing ever runs the owner. Such a thread
        // loads the key itself instead and leaves publishing to the owner.
        // `get()` comes first: it covers a duplicate key within `keys`,
        // whose cell this call already set above. A duplicate whose first
        // occurrence is in flight elsewhere is not covered and can load
        // twice on a pool thread; callers deduplicate their keys today.
        //
        // This holds only while every cache shares `loader_pool` (see the
        // module docs). The first half of the check keeps plain threads from
        // initialising the pool just to ask whether they belong to it.
        let on_pool =
            rayon::current_thread_index().is_some() && self.pool().current_thread_index().is_some();
        for (key, cell) in waiting {
            let value = match cell.get() {
                Some(value) => value.clone(),
                None if on_pool => loader(&key),
                None => cell.wait().clone(),
            };
            out.insert(key, value);
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::RecvTimeoutError;

    fn counting_loader(calls: &AtomicUsize) -> impl Fn(&&str) -> String + Sync + '_ {
        move |key| {
            calls.fetch_add(1, Ordering::SeqCst);
            key.to_uppercase()
        }
    }

    #[test]
    fn resolve_returns_a_value_for_every_key() {
        let cache = SharedCache::new(10);
        let calls = AtomicUsize::new(0);
        let out = cache.resolve(&["a", "b"], counting_loader(&calls), |_| 1);
        assert_eq!(out["a"], "A");
        assert_eq!(out["b"], "B");
    }

    #[test]
    fn a_value_not_kept_is_loaded_again() {
        let cache = SharedCache::new(10);
        let calls = AtomicUsize::new(0);
        let keep_none = |_: &String| false;
        let first = cache.resolve_keeping(&["a"], counting_loader(&calls), |_| 1, keep_none);
        cache.resolve_keeping(&["a"], counting_loader(&calls), |_| 1, keep_none);
        assert_eq!(first["a"], "A");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn cached_key_is_not_loaded_again() {
        let cache = SharedCache::new(10);
        let calls = AtomicUsize::new(0);
        cache.resolve(&["a"], counting_loader(&calls), |_| 1);
        cache.resolve(&["a"], counting_loader(&calls), |_| 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn duplicate_keys_in_one_call_load_once() {
        let cache = SharedCache::new(10);
        let calls = AtomicUsize::new(0);
        let out = cache.resolve(&["a", "a", "a"], counting_loader(&calls), |_| 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn least_recently_used_entry_is_evicted_when_over_weight() {
        let cache = SharedCache::new(2);
        let calls = AtomicUsize::new(0);
        cache.resolve(&["a"], counting_loader(&calls), |_| 1);
        cache.resolve(&["b"], counting_loader(&calls), |_| 1);
        cache.resolve(&["a"], counting_loader(&calls), |_| 1); // touch a; b is now oldest
        cache.resolve(&["c"], counting_loader(&calls), |_| 1);
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        cache.resolve(&["a"], counting_loader(&calls), |_| 1);
        assert_eq!(calls.load(Ordering::SeqCst), 3, "a must have survived");
        cache.resolve(&["b"], counting_loader(&calls), |_| 1);
        assert_eq!(calls.load(Ordering::SeqCst), 4, "b must have been evicted");
    }

    #[test]
    fn eviction_is_by_weight_not_entry_count() {
        let cache = SharedCache::new(10);
        let calls = AtomicUsize::new(0);
        let weigher = |value: &String| if value == "BIG" { 10 } else { 1 };
        cache.resolve(&["small"], counting_loader(&calls), weigher);
        cache.resolve(&["big"], |_| "BIG".to_string(), weigher);
        cache.resolve(&["small"], counting_loader(&calls), weigher);
        assert_eq!(calls.load(Ordering::SeqCst), 2, "small was evicted by big");
    }

    #[test]
    fn zero_weight_entries_are_pinned_and_never_evicted() {
        let cache = SharedCache::new(1);
        let calls = AtomicUsize::new(0);
        cache.resolve(&["missing"], counting_loader(&calls), |_| 0);
        cache.resolve(&["x"], counting_loader(&calls), |_| 1);
        cache.resolve(&["y"], counting_loader(&calls), |_| 1);
        cache.resolve(&["missing"], counting_loader(&calls), |_| 0);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn evicted_values_returned_by_the_same_call_stay_valid() {
        let cache = SharedCache::new(1);
        let calls = AtomicUsize::new(0);
        let out = cache.resolve(&["a", "b", "c"], counting_loader(&calls), |_| 1);
        assert_eq!(out.len(), 3);
        assert_eq!(out["a"], "A");
    }

    #[test]
    fn concurrent_callers_asking_for_the_same_keys_load_each_key_once() {
        const THREADS: usize = 8;
        let keys: Vec<u32> = (0..16).collect();
        let cache = SharedCache::new(1000);
        let calls = AtomicUsize::new(0);
        let start = std::sync::Barrier::new(THREADS);
        let loader = |key: &u32| {
            calls.fetch_add(1, Ordering::SeqCst);
            std::thread::yield_now();
            key * 2
        };
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..THREADS)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        cache.resolve(&keys, loader, |_| 1)
                    })
                })
                .collect();
            for handle in handles {
                let out = handle.join().unwrap();
                assert!(keys.iter().all(|k| out[k] == k * 2));
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 16);
    }

    #[test]
    fn large_batches_load_every_key_exactly_once() {
        let keys: Vec<u32> = (0..64).collect();
        let cache = SharedCache::new(1000);
        let calls = AtomicUsize::new(0);
        let out = cache.resolve(
            &keys,
            |key| {
                calls.fetch_add(1, Ordering::SeqCst);
                key * 2
            },
            |_| 1,
        );
        assert_eq!(calls.load(Ordering::SeqCst), 64);
        assert!(keys.iter().all(|k| out[k] == k * 2));
    }

    fn one_thread_pool() -> &'static rayon::ThreadPool {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .expect("test pool");
        Box::leak(Box::new(pool))
    }

    /// Runs `f` on its own thread so a deadlock fails the test instead of hanging it.
    fn finishes_within<T: Send + 'static>(
        limit: std::time::Duration,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        match rx.recv_timeout(limit) {
            Ok(value) => value,
            Err(RecvTimeoutError::Timeout) => panic!("resolve deadlocked"),
            Err(RecvTimeoutError::Disconnected) => match worker.join() {
                Err(payload) => std::panic::resume_unwind(payload),
                Ok(()) => panic!("worker panicked"),
            },
        }
    }

    const DEADLOCK_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

    #[test]
    fn a_pool_thread_needing_a_key_owned_by_a_queued_batch_does_not_hang() {
        use std::sync::Barrier;
        use std::sync::atomic::AtomicBool;

        let pool = one_thread_pool();
        let meshes = Arc::new(SharedCache::<u32, u32>::with_loader_pool(1000, pool));
        let bakes = Arc::new(SharedCache::<u32, u32>::with_loader_pool(1000, pool));
        let started = Arc::new(Barrier::new(2));
        let claimed = Arc::new(Barrier::new(2));

        let bake_thread = {
            let (meshes, bakes) = (meshes.clone(), bakes.clone());
            let (started, claimed) = (started.clone(), claimed.clone());
            let first_call = AtomicBool::new(true);
            std::thread::spawn(move || {
                let keys: Vec<u32> = (0..8).collect();
                bakes.resolve(
                    &keys,
                    |key| {
                        if first_call.swap(false, Ordering::SeqCst) {
                            started.wait();
                            claimed.wait();
                        }
                        // Distinct from the owner's `k + 1`: tells whose value was cached.
                        meshes.resolve(&[100], |k| k + 1000, |_| 1)[&100] + key
                    },
                    |_| 1,
                )
            })
        };
        // The only pool thread is now busy inside the bake batch.
        started.wait();
        let mesh_thread = {
            let meshes = meshes.clone();
            std::thread::spawn(move || {
                let keys: Vec<u32> = (100..108).collect();
                meshes.resolve(&keys, |k| k + 1, |_| 1)
            })
        };
        let deadline = std::time::Instant::now() + DEADLOCK_LIMIT;
        while !meshes.state.lock().unwrap().inflight.contains_key(&100) {
            assert!(
                std::time::Instant::now() < deadline,
                "mesh batch never claimed its keys"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        claimed.wait();

        let bake_out = finishes_within(DEADLOCK_LIMIT, move || bake_thread.join().unwrap());
        let mesh_out = finishes_within(DEADLOCK_LIMIT, move || mesh_thread.join().unwrap());
        // The pool thread was busy, so every bake loaded key 100 locally.
        assert!((0..8).all(|k| bake_out[&k] == 1100 + k));
        assert_eq!(mesh_out[&100], 101);

        // The local loads must not have been published: the cache holds the
        // owner's value, counted once.
        let reload_calls = AtomicUsize::new(0);
        let cached = meshes.resolve(
            &[100],
            |_| {
                reload_calls.fetch_add(1, Ordering::SeqCst);
                0
            },
            |_| 1,
        );
        assert_eq!(reload_calls.load(Ordering::SeqCst), 0);
        assert_eq!(cached[&100], 101);
        let state = meshes.state.lock().unwrap();
        assert_eq!(state.map.len(), 8);
        assert_eq!(state.total_weight, 8);
    }

    #[test]
    fn a_loader_needing_a_later_key_of_its_own_batch_does_not_hang() {
        let cache = Arc::new(SharedCache::<u32, u32>::with_loader_pool(
            1000,
            one_thread_pool(),
        ));
        let out = finishes_within(DEADLOCK_LIMIT, {
            let cache = cache.clone();
            move || {
                let keys: Vec<u32> = (0..8).collect();
                cache.resolve(
                    &keys,
                    |key| {
                        if *key != 0 {
                            return key * 2;
                        }
                        assert!(
                            cache.state.lock().unwrap().inflight.contains_key(&7),
                            "key 7 must still be claimed, not yet loaded"
                        );
                        cache.resolve(&[7], |k| k * 2, |_| 1)[&7]
                    },
                    |_| 1,
                )
            }
        });
        assert_eq!(out[&0], 14);
        assert!((1..8).all(|k| out[&k] == k * 2));
    }

    #[test]
    fn duplicate_keys_on_a_pool_thread_load_once() {
        let pool = one_thread_pool();
        let cache = SharedCache::<u32, u32>::with_loader_pool(10, pool);
        let calls = AtomicUsize::new(0);
        let out = pool.install(|| {
            cache.resolve(
                &[1, 1, 1],
                |key| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    key * 2
                },
                |_| 1,
            )
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(out[&1], 2);
    }
}
