//! Ranking rules for the highscore lists.
//!
//! The store loads the candidate games of a scope (all time, today, an
//! event window) and this module ranks them. A station collects a few
//! thousand games per event at most, so ranking in memory is cheap and keeps
//! the rules in one tested place instead of in SQL.
//!
//! Rules:
//! - Higher score first; on equal score the earlier game wins (it was there
//!   first, as on an arcade high-score table).
//! - Ranks are "competition" ranks: equal scores share a rank (1, 2, 2, 4).
//! - `best_per_player`: a player appears once, with their best game.
//!   Unassigned games are each their own entry (shown as `------`).
//! - Invalid games (station validation failed) and cheated games are left
//!   out unless the options say otherwise.

use crate::{GameId, Millis, PlayerId};

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub game_id: GameId,
    pub player_id: Option<PlayerId>,
    pub score: i64,
    pub lines: i64,
    pub end_level: i64,
    pub ended_at: Millis,
    pub valid: bool,
    pub cheated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub best_per_player: bool,
    pub include_unassigned: bool,
    pub include_invalid: bool,
    pub limit: usize,
}

impl Default for Options {
    /// The default list: one line per player, unassigned games included
    /// (they can still be claimed), invalid and cheated games hidden, top 10.
    fn default() -> Self {
        Self { best_per_player: true, include_unassigned: true, include_invalid: false, limit: 10 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ranked<'a> {
    /// 1-based competition rank.
    pub rank: usize,
    pub entry: &'a Entry,
}

fn better(a: &Entry, b: &Entry) -> std::cmp::Ordering {
    b.score.cmp(&a.score).then(a.ended_at.cmp(&b.ended_at)).then(a.game_id.cmp(&b.game_id))
}

/// Rank all entries (no limit applied).
fn rank_all<'a>(entries: &'a [Entry], opts: &Options) -> Vec<Ranked<'a>> {
    let mut list: Vec<&Entry> = entries
        .iter()
        .filter(|e| opts.include_invalid || (e.valid && !e.cheated))
        .filter(|e| opts.include_unassigned || e.player_id.is_some())
        .collect();
    list.sort_by(|a, b| better(a, b));

    if opts.best_per_player {
        let mut seen = std::collections::HashSet::new();
        list.retain(|e| match &e.player_id {
            Some(p) => seen.insert(p.as_str()),
            None => true,
        });
    }

    let mut out = Vec::with_capacity(list.len());
    let mut prev_score = None;
    let mut rank = 0;
    for (i, e) in list.into_iter().enumerate() {
        if prev_score != Some(e.score) {
            rank = i + 1;
            prev_score = Some(e.score);
        }
        out.push(Ranked { rank, entry: e });
    }
    out
}

/// The list to show: ranked and cut to `opts.limit`.
pub fn rank<'a>(entries: &'a [Entry], opts: &Options) -> Vec<Ranked<'a>> {
    let mut all = rank_all(entries, opts);
    all.truncate(opts.limit);
    all
}

/// Rank of one game in the full list (no limit), for "NEW HIGHSCORE! RANK 3".
/// `None` when the game is filtered out (invalid) or superseded by a better
/// game of the same player.
pub fn placement(entries: &[Entry], game_id: &str, opts: &Options) -> Option<usize> {
    rank_all(entries, opts).into_iter().find(|r| r.entry.game_id == game_id).map(|r| r.rank)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(id: &str, player: Option<&str>, score: i64, at: Millis) -> Entry {
        Entry {
            game_id: id.into(),
            player_id: player.map(Into::into),
            score,
            lines: 0,
            end_level: 0,
            ended_at: at,
            valid: true,
            cheated: false,
        }
    }

    fn ids(r: &[Ranked]) -> Vec<(usize, String)> {
        r.iter().map(|r| (r.rank, r.entry.game_id.clone())).collect()
    }

    #[test]
    fn best_per_player_with_competition_ranks() {
        let games = vec![
            e("a1", Some("ann"), 500, 1),
            e("a2", Some("ann"), 900, 2),
            e("b1", Some("bob"), 700, 3),
            e("c1", Some("cat"), 700, 4),
            e("x1", None, 600, 5),
            e("x2", None, 100, 6),
        ];
        let r = rank(&games, &Options::default());
        assert_eq!(
            ids(&r),
            vec![(1, "a2".into()), (2, "b1".into()), (2, "c1".into()), (4, "x1".into()), (5, "x2".into())]
        );
    }

    #[test]
    fn earlier_game_wins_a_tie_and_limit_cuts() {
        let games = vec![e("late", Some("b"), 100, 9), e("early", Some("a"), 100, 1)];
        let opts = Options { limit: 1, ..Options::default() };
        assert_eq!(ids(&rank(&games, &opts)), vec![(1, "early".into())]);
    }

    #[test]
    fn invalid_and_cheated_are_hidden_by_default() {
        let mut bad = e("bad", Some("a"), 999, 1);
        bad.valid = false;
        let mut cheat = e("cheat", Some("b"), 998, 1);
        cheat.cheated = true;
        let games = vec![bad, cheat, e("ok", Some("c"), 1, 1)];
        assert_eq!(ids(&rank(&games, &Options::default())), vec![(1, "ok".into())]);
        let all = Options { include_invalid: true, ..Options::default() };
        assert_eq!(rank(&games, &all).len(), 3);
    }

    #[test]
    fn unassigned_can_be_excluded() {
        let games = vec![e("x", None, 999, 1), e("a", Some("a"), 1, 1)];
        let opts = Options { include_unassigned: false, ..Options::default() };
        assert_eq!(ids(&rank(&games, &opts)), vec![(1, "a".into())]);
    }

    #[test]
    fn placement_ignores_limit_and_superseded_games() {
        let games: Vec<Entry> =
            (0..30).map(|i| e(&format!("g{i}"), Some(&format!("p{i}")), 1000 - i, i)).collect();
        let opts = Options::default();
        assert_eq!(placement(&games, "g0", &opts), Some(1));
        assert_eq!(placement(&games, "g25", &opts), Some(26));

        let two = vec![e("best", Some("a"), 900, 1), e("worse", Some("a"), 500, 2)];
        assert_eq!(placement(&two, "worse", &opts), None);
        let per_game = Options { best_per_player: false, ..Options::default() };
        assert_eq!(placement(&two, "worse", &per_game), Some(2));
    }
}
