use std::cmp::min;

use super::CompactAt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    pub window: u64,
    pub compact_at: u64,
    pub summary_tokens: u64,
    pub verbatim_tokens: u64,
    pub user_tokens: u64,
    pub after_compact_tokens: u64,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct RoomSettings {
    pub compact_at: Option<u64>,
    pub summary_tokens: Option<u64>,
    pub verbatim_tokens: Option<u64>,
    pub user_tokens: Option<u64>,
    pub after_compact_tokens: Option<u64>,
    pub agent_compact_at: Option<CompactAt>,
}

impl Room {
    pub fn new(
        window: u64,
        thinking_tokens: Option<u64>,
        reply: Option<u64>,
        settings: RoomSettings,
    ) -> Self {
        let window = window.max(1);
        let reply = reply.unwrap_or_else(|| min(32_000, window / 8));
        let (summary, verbatim, user, after) = defaults(window);
        let summary_tokens = settings.summary_tokens.unwrap_or(summary).min(window / 2);
        let verbatim_tokens = settings.verbatim_tokens.unwrap_or(verbatim).min(window);
        let user_tokens = settings.user_tokens.unwrap_or(user).min(window);
        let after_compact_tokens = settings
            .after_compact_tokens
            .unwrap_or(after)
            .min(window / 2);

        let base = window
            .saturating_sub(thinking_tokens.unwrap_or(0))
            .saturating_sub(reply)
            .clamp(window / 2, window.saturating_sub(summary_tokens));
        let agent_cap = settings
            .agent_compact_at
            .map(|at| at.tokens(Some(window)))
            .filter(|cap| *cap > 0)
            .unwrap_or(u64::MAX);
        let compact_at = settings
            .compact_at
            .unwrap_or(base)
            .min(agent_cap)
            .min(window.saturating_sub(summary_tokens))
            .max(1);

        Self {
            window,
            compact_at,
            summary_tokens,
            verbatim_tokens,
            user_tokens,
            after_compact_tokens,
        }
    }

    pub fn in_estimates(self, ratio: f64) -> Self {
        let scale = |tokens: u64| (tokens as f64 / ratio) as u64;
        Self {
            window: scale(self.window),
            compact_at: scale(self.compact_at),
            summary_tokens: scale(self.summary_tokens),
            verbatim_tokens: scale(self.verbatim_tokens),
            user_tokens: scale(self.user_tokens),
            after_compact_tokens: scale(self.after_compact_tokens),
        }
    }
}

pub(crate) fn reply_default(window: u64) -> u64 {
    min(32_000, window / 8)
}

fn defaults(window: u64) -> (u64, u64, u64, u64) {
    if window <= 256_000 {
        if window < 160_000 {
            let scale = |at_160: u64| at_160 * window / 160_000;
            (scale(20_000), scale(16_000), scale(5_000), scale(45_000))
        } else {
            (20_000, 16_000, 5_000, 45_000)
        }
    } else {
        let after = ((window as u128 * 15 / 100) as u64).clamp(100_000, window / 2);
        (32_000, (after as u128 * 60 / 100) as u64, 20_000, after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_max_level_leaves_room_for_a_full_step() {
        let room = Room::new(204_800, Some(20_000), Some(16_384), RoomSettings::default());
        assert_eq!(room.compact_at, 168_416);
        assert_eq!(room.summary_tokens, 20_000);
        assert_eq!(room.verbatim_tokens, 16_000);
        assert_eq!(room.user_tokens, 5_000);
        assert_eq!(room.after_compact_tokens, 45_000);
    }

    #[test]
    fn learned_cloud_window_uses_its_own_reply_budget() {
        let room = Room::new(960_000, None, Some(65_536), RoomSettings::default());
        assert_eq!(room.compact_at, 894_464);
        assert_eq!(room.summary_tokens, 32_000);
        assert_eq!(room.after_compact_tokens, 144_000);
        assert_eq!(room.verbatim_tokens, 86_400);
        assert_eq!(room.user_tokens, 20_000);
    }

    #[test]
    fn small_windows_shrink_all_four_reserves() {
        let room = Room::new(80_000, None, None, RoomSettings::default());
        assert_eq!(room.summary_tokens, 10_000);
        assert_eq!(room.verbatim_tokens, 8_000);
        assert_eq!(room.user_tokens, 2_500);
        assert_eq!(room.after_compact_tokens, 22_500);
        assert_eq!(room.compact_at, 70_000);
    }

    #[test]
    fn a_room_in_estimates_holds_the_same_real_tokens() {
        let room = Room::new(204_800, Some(20_000), Some(16_384), RoomSettings::default());
        let plan = room.in_estimates(0.5);
        assert_eq!(plan.window, 409_600);
        assert_eq!(plan.verbatim_tokens, 32_000);
        assert_eq!(room.in_estimates(1.0), room);
    }

    #[test]
    fn settings_are_clamped_and_agent_compact_at_is_an_upper_bound() {
        let room = Room::new(
            204_800,
            Some(20_000),
            Some(16_384),
            RoomSettings {
                summary_tokens: Some(999_999),
                after_compact_tokens: Some(999_999),
                agent_compact_at: Some(super::CompactAt::Tokens(100_000)),
                ..RoomSettings::default()
            },
        );
        assert_eq!(room.summary_tokens, 102_400);
        assert_eq!(room.after_compact_tokens, 102_400);
        assert_eq!(room.compact_at, 100_000);
    }
}
