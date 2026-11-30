//! [`BoundedCounter`]: a per-key counter whose memory stays bounded no matter
//! how many distinct keys the log has.
//!
//! A batched variant of the Space-Saving algorithm. While the number of
//! distinct keys stays below `2 × limit`, counts are exact. When the map
//! reaches `2 × limit` keys, it is pruned back to the keys with the highest
//! counts (at most `limit`), and the largest count thrown away becomes the
//! floor `max_error`. A key seen for the first time (or again after being
//! pruned) starts at `max_error`, because it may have had up to that many
//! occurrences before.
//!
//! Guarantee, for every key held: `true ≤ reported ≤ true + max_error`.
//! (A pruned key had `true ≤ reported ≤ cut ≤ max_error`, so restarting at
//! `max_error` never undercounts; after a restart both counts grow together.)
//! `max_error` only grows when pruning has to drop keys that reached it: with a
//! long tail of one-off keys it rises by about 1 per `limit` new keys, so it
//! stays far below the counts of keys that matter in a top-N list, and it is
//! reported alongside the results. Pruning costs O(n) and happens at most
//! once every `limit` new keys, so feeding stays amortized O(1).

use std::collections::HashMap;
use std::hash::Hash;

/// Default distinct-key limit per counter (exact below this).
pub const DEFAULT_KEY_LIMIT: usize = 100_000;

/// Counts occurrences per key with at most `2 × limit` keys held in memory.
#[derive(Debug, Clone)]
pub struct BoundedCounter<K> {
    counts: HashMap<K, u64>,
    limit: usize,
    max_error: u64,
}

impl<K: Hash + Eq + Clone> BoundedCounter<K> {
    /// New counter keeping exact counts for up to `limit` distinct keys
    /// (`limit` is raised to at least 1).
    pub fn new(limit: usize) -> Self {
        Self {
            counts: HashMap::new(),
            limit: limit.max(1),
            max_error: 0,
        }
    }

    /// Count one occurrence of `key`.
    pub fn add(&mut self, key: K) {
        *self.counts.entry(key).or_insert(self.max_error) += 1;
        if self.counts.len() >= self.limit.saturating_mul(2) {
            self.prune();
        }
    }

    /// Keep only the keys whose count is above the `limit`-th largest count.
    fn prune(&mut self) {
        let mut values: Vec<u64> = self.counts.values().copied().collect();
        // values[limit] (descending) is the largest count that must go: keeping
        // only counts strictly above it leaves at most `limit` keys.
        let (_, cut, _) = values.select_nth_unstable_by(self.limit, |a, b| b.cmp(a));
        let cut = *cut;
        self.counts.retain(|_, c| *c > cut);
        self.max_error = self.max_error.max(cut);
    }

    /// Upper bound on how far any reported count is above the true count
    /// (0 = every count is exact).
    pub fn max_error(&self) -> u64 {
        self.max_error
    }

    /// Current `(key, count)` pairs.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &u64)> {
        self.counts.iter()
    }

    /// Number of keys currently held.
    pub fn len(&self) -> usize {
        self.counts.len()
    }

    /// True when no key has been counted (or all were pruned).
    pub fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }
}

impl<K: Hash + Eq + Clone> Default for BoundedCounter<K> {
    fn default() -> Self {
        Self::new(DEFAULT_KEY_LIMIT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_below_the_limit() {
        let mut c = BoundedCounter::new(10);
        for k in ["a", "b", "a", "c", "a"] {
            c.add(k);
        }
        let map: HashMap<_, _> = c.iter().map(|(k, v)| (*k, *v)).collect();
        assert_eq!(map["a"], 3);
        assert_eq!(map["b"], 1);
        assert_eq!(c.max_error(), 0);
    }

    #[test]
    fn memory_stays_bounded_and_heavy_hitters_survive() {
        let limit = 100;
        let mut c = BoundedCounter::new(limit);
        let mut true_hot = 0u64;
        // 200k distinct one-off keys interleaved with a hot key every 10th line.
        for i in 0..200_000u64 {
            if i % 10 == 0 {
                c.add(u64::MAX);
                true_hot += 1;
            }
            c.add(i);
            assert!(c.len() < 2 * limit, "len {} at i={i}", c.len());
        }
        let hot = c.iter().find(|(k, _)| **k == u64::MAX).map(|(_, v)| *v);
        let hot = hot.expect("the hot key must survive pruning");
        assert!(true_hot <= hot && hot <= true_hot + c.max_error());
        // A one-off tail raises the error by about 1 per `limit` new keys.
        let lines = 200_000 + true_hot;
        assert!(c.max_error() <= lines / limit as u64, "{}", c.max_error());
    }

    #[test]
    fn error_bound_holds_for_every_kept_key() {
        // Skewed counts: key k appears (k % 50) + 1 times, interleaved, and
        // keys get pruned and re-added repeatedly.
        let limit = 30;
        let mut c = BoundedCounter::new(limit);
        let mut truth: HashMap<u32, u64> = HashMap::new();
        for round in 0..50u32 {
            for k in 0..500u32 {
                if k % 50 >= round {
                    c.add(k);
                    *truth.entry(k).or_insert(0) += 1;
                }
            }
        }
        assert!(c.max_error() > 0, "this input must trigger pruning");
        for (k, reported) in c.iter() {
            let t = truth[k];
            assert!(t <= *reported && *reported <= t + c.max_error(), "key {k}");
        }
    }
}
